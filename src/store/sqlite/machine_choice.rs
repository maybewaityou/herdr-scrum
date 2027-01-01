//! The items of the Start Queue that this chooses a Machine for.
//!
//! It chooses anew whenever somebody asks, and once more in the transaction that dispatches the
//! item or claims it for this computer. Only what is still true then counts, so neither can two
//! processes give an item to different Machines, nor does one get more items than it has room for.

use std::collections::HashSet;

use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use super::agents::this_server;
use super::dispatch_queue::at_work_on;
use super::error::StoreError;
use super::hub::hub_link;
use super::machines::record_choice;
use super::messages::Handling;
use super::start_queue::{at_work_here, start_queue_within};
use super::{Store, now_rfc3339};
use crate::domain::machine_choice::{Candidate, choose, count_ahead};
use crate::domain::{HubLink, MachineRules, Presence, QueuedStart};

/// Those of the Machines that have joined the board, as they are now, without those that are away.
/// The Hub has to have said so: nothing goes to a Machine on a guess. `None` if the board is not shared from this computer, as
/// a copy of it: the `rules` say nothing about that.
fn candidates(
    conn: &Connection,
    board_id: i64,
    link: &HubLink,
    rules: &MachineRules,
) -> Result<Option<Vec<Candidate>>, StoreError> {
    let joined = "SELECT machine_ids FROM shared_board WHERE board_id = ?1";
    let joined = conn
        .prepare_cached(joined)?
        .query_row([board_id], |row| row.get::<_, Option<String>>(0))
        .optional()?;
    let Some(joined) = joined else {
        return Ok(None);
    };
    let joined: HashSet<String> = match joined {
        Some(ids) => serde_json::from_str(&ids)?,
        None => HashSet::new(),
    };
    let now = Timestamp::now();
    let mut machines = Vec::with_capacity(rules.machines.len());
    for rule in &rules.machines {
        let presence = link.presence(&rule.name, now);
        let is_here = presence == Presence::Here;
        let has_joined = || {
            let machine = link.machine(&rule.name);
            machine.is_some_and(|machine| joined.contains(&machine.id))
        };
        if !is_here && (!has_joined() || link.away(&rule.name).is_some()) {
            continue;
        }
        machines.push(Candidate {
            rule: rule.clone(),
            is_here,
            is_online: is_here
                || presence == Presence::Online && !rules.unsettled.contains(&rule.name),
            at_work: if is_here {
                at_work_here(conn, board_id)?
            } else {
                at_work_on(conn, board_id, &rule.name)?
            },
        });
    }
    Ok(Some(machines))
}

/// See [`Store::chosen_queue`].
pub(super) fn chosen_queue(
    conn: &Connection,
    board_id: i64,
    rules: &MachineRules,
    shown: bool,
) -> Result<Vec<(String, QueuedStart)>, StoreError> {
    let mut queue = start_queue_within(conn, board_id, rules.max_difficulty_here, shown)?;
    if queue.iter().all(|(_, queued)| queued.choice.is_none()) {
        return Ok(queue);
    }
    if let Some(link) = hub_link(conn)? {
        if let Some(mut machines) = candidates(conn, board_id, &link, rules)? {
            choose(&mut queue, &mut machines, rules);
            count_ahead(&mut queue, Some(&link.name));
        } else if shown {
            // The copy has the choice that the Main Machine has written down; only the number
            // ahead depends on which of the Machines is the Main Machine.
            count_ahead(&mut queue, Some(&link.name));
        }
    }
    Ok(queue)
}

/// The Machine that the queue chooses for its entry `id` now, if it is the turn of that.
fn chosen_now(
    conn: &Connection,
    board_id: i64,
    id: i64,
    rules: &MachineRules,
) -> Result<Option<String>, StoreError> {
    let queue = chosen_queue(conn, board_id, rules, false)?.into_iter();
    let mut queue = queue.map(|(_, queued)| queued);
    let queued = queue.find(|queued| queued.id == id);
    Ok(queued.and_then(|queued| queued.next_machine().map(str::to_string)))
}

/// Have the items start on this computer that the queue was to choose a Machine for: those of one
/// board, or of all. There is no other any more that it could choose.
pub(super) fn stay_here(tx: &Transaction<'_>, board_id: Option<i64>) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE queued_start SET anywhere = 0
         WHERE state = 'queued' AND anywhere
           AND item_id IN (SELECT id FROM item WHERE ?1 IS NULL OR board_id = ?1)",
        [board_id],
    )?;
    Ok(())
}

impl Handling<'_> {
    /// Whether the queue still chooses the other Machine called `machine` for its entry `id`, for
    /// whoever dispatches the item in this transaction. Until that is over, nobody else can take
    /// the room.
    pub fn is_chosen(
        &self,
        board_id: i64,
        id: i64,
        machine: &str,
        rules: &MachineRules,
    ) -> Result<bool, StoreError> {
        let chosen = chosen_now(&self.0, board_id, id, rules)?;
        Ok(chosen.as_deref() == Some(machine))
    }
}

impl Store {
    /// [`Self::start_queue`] with what the queue would choose now for the items without a Machine.
    pub fn chosen_queue(
        &self,
        board_id: i64,
        rules: &MachineRules,
    ) -> Result<Vec<(String, QueuedStart)>, StoreError> {
        chosen_queue(&self.conn, board_id, rules, self.is_copy)
    }

    /// [`Self::claim_start`] for an item that the queue chooses a Machine for. `false` as well if
    /// that is not this computer any more.
    pub fn claim_chosen(
        &mut self,
        board_id: i64,
        id: i64,
        rules: &MachineRules,
    ) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let chosen = chosen_now(&tx, board_id, id, rules)?;
        let link = hub_link(&tx)?;
        let Some(here) = chosen.filter(|name| link.is_some_and(|link| link.is_this(name))) else {
            return Ok(false);
        };
        claim_chosen(&tx, id, &here, &now_rfc3339())?;
        tx.commit()?;
        Ok(true)
    }
}

/// Take an entry that the queue has chosen this computer for, which is called `here`. Its agent
/// will be in this Herdr session.
pub(super) fn claim_chosen(
    tx: &Transaction<'_>,
    id: i64,
    here: &str,
    now: &str,
) -> Result<(), StoreError> {
    let item = tx.query_row(
        "UPDATE queued_start SET opened_at = ?2, herdr_socket = ?3 WHERE id = ?1
         RETURNING item_id",
        params![id, now, this_server()],
        |row| row.get(0),
    )?;
    record_choice(tx, item, here, now)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::slice;
    use std::sync::Barrier;
    use std::thread;

    use crate::domain::dispatch::{NewDispatch, StartPayload};
    use crate::domain::{Board, Difficulty, EventKind, Item, MachineRule, NewItem, Status};
    use crate::store::sqlite::test_support::*;
    use crate::store::{NewQueuedStart, StartAt};
    use crate::test_dispatch::TestDispatch;

    fn claude(limit: Option<u32>) -> NewQueuedStart<'static> {
        NewQueuedStart {
            agent: "claude",
            agent_args: None,
            limit,
        }
    }

    /// Those of the Machines that get new items: the name, the rank and the limit of each.
    fn rules<const N: usize>(machines: [(&str, i64, u32); N]) -> MachineRules {
        let machines = machines.map(|(name, rank, limit)| MachineRule {
            name: name.to_string(),
            rank,
            limit: Some(limit),
            max_difficulty: None,
        });
        MachineRules {
            machines: machines.into(),
            ..MachineRules::default()
        }
    }

    /// This computer is `mini`, `air` is Online, and `studio` is Offline. Both have joined the
    /// Shared Board, which has as many Ready items without a Machine.
    fn main_machine(store: &mut Store, items: usize) -> (Board, Vec<String>) {
        connect_to_sample_hub(store);
        let board = board(store);
        store.share_board(board.id, "b_1").expect("share");
        let joined = ["m_air", "m_studio"].map(str::to_string);
        store.keep_machines("b_1", &joined).expect("joined");
        let keys = (0..items).map(|_| ready_item(store, board.id)).collect();
        (board, keys)
    }

    /// Put the items into the queue, which chooses for those without a Machine.
    fn queue_all(store: &mut Store, board: &Board, keys: &[String], rules: &MachineRules) {
        let limit = rules.machines.iter().find(|rule| rule.name == "mini");
        let request = claude(limit.and_then(|rule| rule.limit));
        store
            .queue_starts_at(board.id, keys, StartAt::AssignedOrChosen, rules, request)
            .expect("queue");
    }

    /// The queue in short: what it chooses for each item, and what that waits for.
    fn says(store: &Store, board: &Board, rules: &MachineRules) -> Vec<String> {
        let queue = store.chosen_queue(board.id, rules).expect("the queue");
        let queue = queue.into_iter().map(|(key, queued)| {
            let chosen = queued.chosen().map(|chosen| format!(" ({chosen})"));
            format!("{key} {}{}", queued.standing(), chosen.unwrap_or_default())
        });
        queue.collect()
    }

    fn item(store: &Store, board: &Board, key: &str) -> Item {
        store.get_item(board.id, key).unwrap().expect("an item")
    }

    fn turn(store: &Store, board: &Board, key: &str) -> i64 {
        let queued = store.queued_start(&item(store, board, key)).expect("read");
        queued.expect("it is in the queue").id
    }

    /// What the history says about the Machine of an item.
    fn machine_notes(store: &Store, board: &Board, key: &str) -> Vec<String> {
        let item = item(store, board, key);
        let events = store.events_for_item(item.id).expect("history").into_iter();
        let events = events.filter(|event| event.is(EventKind::MachineChanged));
        events.filter_map(|event| event.note).collect()
    }

    fn set_online(store: &mut Store, name: &str) {
        let mut link = store.hub().expect("read").expect("a connection");
        let machine = link.machines.iter_mut().find(|it| it.name == name);
        let machine = machine.expect("the machine");
        machine.online = true;
        machine.last_seen_at = Some(Timestamp::now());
        store.replace_hub(&link).expect("write");
    }

    /// Dispatch the item `key` for its entry `turn` to `machine`, if the queue still chooses that.
    fn dispatch(
        store: &mut Store,
        board: &Board,
        (key, turn): (&str, i64),
        machine: &str,
        rules: &MachineRules,
    ) -> bool {
        let start = TestDispatch {
            key: key.to_string(),
            ..TestDispatch::default()
        };
        let start: StartPayload = serde_json::from_value(start.start()).expect("a start");
        let dispatched = store.in_one_transaction(|handling| {
            if !handling.is_chosen(board.id, turn, machine, rules)? {
                return Ok(false);
            }
            handling.dispatch(NewDispatch {
                board_id: board.id,
                machine,
                start: &start,
                file: None,
                replaces: None,
                turn: Some(turn),
            })?;
            Ok(true)
        });
        dispatched.expect("no error")
    }

    /// S-1 is hard, S-2 easy, and nobody has said it of S-3.
    #[test]
    fn an_item_goes_to_a_machine_that_takes_its_difficulty() {
        let mut store = store();
        let (board, mut keys) = main_machine(&mut store, 0);
        for difficulty in [Some(Difficulty::Hard), Some(Difficulty::Easy), None] {
            let new = NewItem {
                difficulty,
                ..new_item("work", None)
            };
            let item = store.create_item(board.id, &new, None).expect("item");
            store
                .move_item(board.id, &item.key, Status::Ready)
                .expect("ready");
            keys.push(item.key);
        }
        let mut rules = rules([("air", 1, 3), ("mini", 2, 0)]);
        rules.machines[0].max_difficulty = Some(Difficulty::Easy);
        queue_all(&mut store, &board, &keys, &rules);
        assert_eq!(
            says(&store, &board, &rules),
            [
                "S-1 queued to start · next once a machine has room (chosen by the queue)",
                "S-2 queued to start · goes to air next (chosen by the queue, now air)",
                "S-3 queued to start · waits until a machine has room, 1 ahead (chosen by the queue)",
            ]
        );
        // The Dispatch asks once more.
        let [first, second] = ["S-1", "S-2"].map(|key| turn(&store, &board, key));
        assert!(!dispatch(&mut store, &board, ("S-1", first), "air", &rules));
        assert!(dispatch(&mut store, &board, ("S-2", second), "air", &rules));
        rules.machines.truncate(1);
        let nobody = "queued to start · no machine takes it (chosen by the queue)";
        let expected = ["S-1", "S-3"].map(|key| format!("{key} {nobody}"));
        assert_eq!(says(&store, &board, &rules), expected);
    }

    #[test]
    fn items_go_by_the_priority_of_the_machines_and_this_computer_is_one_of_them() {
        let mut store = store();
        let (board, keys) = main_machine(&mut store, 4);
        let rules = rules([("air", 1, 1), ("mini", 3, 1), ("studio", 2, 1)]);
        queue_all(&mut store, &board, &keys, &rules);
        // `studio` would be the second one, and is Offline.
        assert_eq!(
            says(&store, &board, &rules),
            [
                "S-1 queued to start · goes to air next (chosen by the queue, now air)",
                "S-2 starting its agent (mini, chosen by the queue)",
                "S-3 queued to start · next once a machine has room (chosen by the queue)",
                "S-4 queued to start · waits until a machine has room, 1 ahead (chosen by the queue)",
            ]
        );
        assert_eq!(
            machine_notes(&store, &board, "S-2"),
            ["the start queue chose mini"]
        );
        assert_eq!(item(&store, &board, "S-2").machine, None, "no agent yet");

        let first = turn(&store, &board, "S-1");
        assert!(!dispatch(
            &mut store,
            &board,
            ("S-1", first),
            "studio",
            &rules
        ));
        assert!(dispatch(&mut store, &board, ("S-1", first), "air", &rules));
        assert_eq!(item(&store, &board, "S-1").machine.as_deref(), Some("air"));
        assert_eq!(
            machine_notes(&store, &board, "S-1"),
            ["the start queue chose air"]
        );
        // What is on its way takes up the place.
        let third = turn(&store, &board, "S-3");
        assert!(!dispatch(&mut store, &board, ("S-3", third), "air", &rules));

        // Whoever comes back gets the first one that waits.
        set_online(&mut store, "studio");
        assert_eq!(
            says(&store, &board, &rules)[1..],
            [
                "S-3 queued to start · goes to studio next (chosen by the queue, now studio)",
                "S-4 queued to start · next once a machine has room (chosen by the queue)",
            ]
        );
        // And so does this computer once it has room.
        store.move_item(board.id, "S-2", Status::Backlog).unwrap();
        assert!(dispatch(
            &mut store,
            &board,
            ("S-3", third),
            "studio",
            &rules
        ));
        let last = turn(&store, &board, "S-4");
        assert!(store.claim_chosen(board.id, last, &rules).expect("claim"));
        assert!(!store.claim_chosen(board.id, last, &rules).expect("claim"));
    }

    /// This computer, `mini`, takes items up to medium, and nobody has asked the queue to choose.
    /// S-3 is assigned to it.
    #[test]
    fn the_queue_chooses_for_what_is_too_hard_for_this_computer_at_the_moment() {
        let mut store = store();
        let (board, keys) = main_machine(&mut store, 3);
        let set = |store: &Store, key: &str, difficulty: &str| {
            let update = "UPDATE item SET difficulty = ?1 WHERE key = ?2";
            store.conn.execute(update, [difficulty, key]).unwrap();
        };
        for key in ["S-1", "S-3"] {
            set(&store, key, "hard");
        }
        store
            .assign_items(board.id, &keys[2..], Some("mini"))
            .expect("assign");
        let mut full = rules([("air", 3, 1), ("mini", 3, 0)]);
        full.max_difficulty_here = Some(Difficulty::Medium);
        full.machines[1].max_difficulty = full.max_difficulty_here;
        let request = claude(Some(0));
        store
            .queue_starts_at(board.id, &keys, StartAt::Assigned, &full, request)
            .expect("queue");
        let to_air = "queued to start · goes to air next (chosen by the queue, now air)";
        let here = "queued to start · next once In Progress has room";
        let behind = "S-3 queued to start · waits for room, 1 ahead".to_string();
        let expected = |first: &str, second: &str| {
            [
                format!("S-1 {first}"),
                format!("S-2 {second}"),
                behind.clone(),
            ]
        };
        assert_eq!(says(&store, &board, &full), expected(to_air, here));

        // The human changes their mind about both.
        set(&store, "S-1", "medium");
        set(&store, "S-2", "hard");
        assert_eq!(says(&store, &board, &full), expected(here, to_air));
        let [first, second] = ["S-1", "S-2"].map(|key| turn(&store, &board, key));
        assert!(!dispatch(&mut store, &board, ("S-1", first), "air", &full));
        assert!(dispatch(&mut store, &board, ("S-2", second), "air", &full));
        let chosen = machine_notes(&store, &board, "S-2");
        assert_eq!(chosen, ["the start queue chose air"]);

        // Once its agent is being started here, it stays.
        let claimed = store.claim_start(board.id, first, Some(1), 0);
        assert!(claimed.expect("claim"));
        set(&store, "S-1", "hard");
        assert_eq!(says(&store, &board, &full)[0], "S-1 starting its agent");
    }

    #[test]
    fn only_a_machine_that_gets_new_items_and_has_joined_is_chosen() {
        let mut store = store();
        let (board, keys) = main_machine(&mut store, 1);
        // Neither this computer nor `air` get any. Nobody has connected `vps` yet.
        let others = rules([("studio", 1, 9), ("vps", 1, 9)]);
        queue_all(&mut store, &board, &keys, &others);
        let absent = "S-1 queued to start · waits until a machine is online (chosen by the queue)";
        assert_eq!(says(&store, &board, &others), [absent]);

        let air = rules([("air", 1, 9)]);
        let goes = "S-1 queued to start · goes to air next (chosen by the queue, now air)";
        assert_eq!(says(&store, &board, &air), [goes]);
        let studio = "m_studio".to_string();
        store
            .keep_machines("b_1", slice::from_ref(&studio))
            .unwrap();
        let nobody = "S-1 queued to start · no machine takes it (chosen by the queue)";
        assert_eq!(
            says(&store, &board, &air),
            [nobody],
            "it has left the board"
        );
        // It may have joined, but the Hub has not said so.
        store.unshare_board(board.id).unwrap();
        store.share_board(board.id, "b_1").unwrap();
        let queued = &store.start_queue(board.id).unwrap()[0].1;
        assert_eq!(queued.choice, None, "there was no other machine any more");
        store.unqueue_start(queued.id, None).unwrap();
        queue_all(&mut store, &board, &keys, &air);
        assert_eq!(says(&store, &board, &air), [nobody]);
    }

    #[test]
    fn an_item_with_a_machine_only_waits_for_that() {
        let mut store = store();
        let (board, keys) = main_machine(&mut store, 4);
        for (key, machine) in [("S-1", "studio"), ("S-2", "mini"), ("S-3", "air")] {
            let key = key.to_string();
            store
                .assign_items(board.id, slice::from_ref(&key), Some(machine))
                .expect("assign");
        }
        let rules = rules([("air", 1, 1), ("mini", 2, 1), ("studio", 3, 1)]);
        store
            .move_item(board.id, "S-3", Status::InProgress)
            .unwrap();
        store.move_item(board.id, "S-3", Status::Ready).unwrap();
        queue_all(&mut store, &board, &keys, &rules);
        assert_eq!(
            says(&store, &board, &rules),
            [
                "S-1 queued to start on studio · waits until it is online",
                "S-2 starting its agent",
                "S-3 queued to start on air · next once it has room",
                // It is behind them, and `studio` is all that is left.
                "S-4 queued to start · next once a machine has room (chosen by the queue)",
            ]
        );
        assert!(machine_notes(&store, &board, "S-2") == ["assigned to mini"]);

        // A human can still say that it is to be done here.
        let last = turn(&store, &board, "S-4");
        store
            .assign_items(board.id, &keys[3..], Some("mini"))
            .expect("assign");
        assert!(!store.claim_chosen(board.id, last, &rules).expect("claim"));
        assert_eq!(
            says(&store, &board, &rules)[3],
            "S-4 queued to start · next once In Progress has room"
        );
    }

    #[test]
    fn the_queue_can_choose_for_items_that_were_assigned() {
        let mut store = store();
        let (board, keys) = main_machine(&mut store, 2);
        store
            .assign_items(board.id, &keys[..1], Some("studio"))
            .expect("assign");
        let rules = rules([("air", 3, 9), ("mini", 3, 9)]);
        let at = StartAt::Chosen;
        let preview = store
            .preview_starts_at(board.id, &keys, at, &rules, claude(Some(9)))
            .expect("preview");
        let chosen: Vec<_> = preview
            .iter()
            .map(|(item, queued)| (item.machine.clone(), queued.chosen().unwrap().to_string()))
            .collect();
        let expected = ["mini, chosen by the queue", "chosen by the queue, now air"];
        assert_eq!(chosen, expected.map(|says| (None, says.to_string())));
        let studio = item(&store, &board, "S-1").machine;
        assert_eq!(studio.as_deref(), Some("studio"), "a preview");

        store
            .queue_starts_at(board.id, &keys, at, &rules, claude(Some(9)))
            .expect("queue");
        assert_eq!(item(&store, &board, "S-1").machine, None);
        assert_eq!(
            machine_notes(&store, &board, "S-1"),
            [
                "assigned to studio",
                "no longer assigned to studio",
                "the start queue chose mini"
            ]
        );
    }

    /// An agent that could not be started is not a new decision.
    #[test]
    fn the_history_says_once_that_this_computer_was_chosen() {
        let mut store = store();
        let (board, keys) = main_machine(&mut store, 1);
        let rules = rules([("mini", 1, 1)]);
        queue_all(&mut store, &board, &keys, &rules);
        let id = turn(&store, &board, "S-1");
        store.release_start(id).expect("release");
        assert!(store.claim_chosen(board.id, id, &rules).expect("claim"));
        assert_eq!(
            machine_notes(&store, &board, "S-1"),
            ["the start queue chose mini"]
        );
    }

    /// Each has found out before what the queue chooses: `air` for S-1 and this computer for S-2,
    /// with one place each. S-3 has none.
    #[test]
    fn two_processes_never_start_an_item_twice_or_more_than_a_machine_has_room_for() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("scrum.db");
        let mut store = Store::open(&path).expect("open");
        let (board, keys) = main_machine(&mut store, 3);
        let rules = rules([("air", 1, 1), ("mini", 2, 1)]);
        // Without room here at first, so that nothing is claimed yet.
        let at = StartAt::AssignedOrChosen;
        store
            .queue_starts_at(board.id, &keys, at, &rules, claude(Some(0)))
            .expect("queue");
        let turns = ["S-1", "S-2", "S-3"].map(|key| (key, turn(&store, &board, key)));

        let wants = turns.into_iter().flat_map(|(key, id)| {
            let machines = ["air", "mini"].into_iter();
            machines.flat_map(move |machine| [(key, id, machine); 2])
        });
        let wants: Vec<_> = wants.collect();
        let ready = Barrier::new(wants.len());
        let started: Vec<_> = thread::scope(|scope| {
            let processes: Vec<_> = wants
                .into_iter()
                .map(|(key, id, machine)| {
                    let (path, ready, board, rules) = (&path, &ready, &board, &rules);
                    scope.spawn(move || {
                        let mut store = Store::open(path).expect("open");
                        ready.wait();
                        let is_mine = if machine == "mini" {
                            store.claim_chosen(board.id, id, rules).expect("claim")
                        } else {
                            dispatch(&mut store, board, (key, id), machine, rules)
                        };
                        is_mine.then_some((key, machine))
                    })
                })
                .collect();
            let results = processes
                .into_iter()
                .map(|it| it.join().expect("a process"));
            results.flatten().collect()
        });
        let count = |machine| started.iter().filter(|(_, it)| *it == machine).count();
        assert!(count("air") <= 1 && count("mini") <= 1, "{started:?}");
        assert!(started.contains(&("S-1", "air")), "{started:?}");
        let mut keys: Vec<_> = started.iter().map(|(key, _)| *key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), started.len(), "{started:?}");
        assert_eq!(store.outgoing_messages().expect("messages").len(), 1);
        assert_eq!(at_work_on(&store.conn, board.id, "air").unwrap(), 1);
        assert!(at_work_here(&store.conn, board.id).unwrap() <= 1);
    }

    #[test]
    fn a_machine_that_is_away_is_not_chosen_and_one_that_is_just_back_not_yet() {
        let mut store = store();
        let (board, keys) = main_machine(&mut store, 1);
        let mut rules = rules([("air", 1, 1)]);
        queue_all(&mut store, &board, &keys, &rules);
        let goes = "S-1 queued to start · goes to air next (chosen by the queue, now air)";
        assert_eq!(says(&store, &board, &rules), [goes]);
        // Whether it finishes what it has makes no difference.
        for keep in [false, true] {
            store.send_away("m_air", keep, &[], "claude").expect("away");
            let nobody = "S-1 queued to start · no machine takes it (chosen by the queue)";
            assert_eq!(says(&store, &board, &rules), [nobody]);
            let turn = turn(&store, &board, "S-1");
            assert!(!dispatch(&mut store, &board, ("S-1", turn), "air", &rules));
        }
        assert!(store.is_back("m_air").expect("back"));
        assert_eq!(says(&store, &board, &rules), [goes]);

        rules.unsettled = ["air".to_string()].into();
        let waits = "S-1 queued to start · waits until a machine is online (chosen by the queue)";
        assert_eq!(says(&store, &board, &rules), [waits]);
    }

    /// An item that waits for its Machine to come back is no reason to give it up.
    #[test]
    fn an_item_for_a_machine_that_is_away_waits_until_it_is_back() {
        let mut store = store();
        let (board, keys) = main_machine(&mut store, 1);
        store
            .assign_items(board.id, &keys, Some("air"))
            .expect("assign");
        let rules = rules([("air", 1, 1), ("mini", 2, 1)]);
        store
            .send_away("m_air", false, &[], "claude")
            .expect("away");
        queue_all(&mut store, &board, &keys, &rules);
        let waits = "S-1 queued to start on air · waits until it is back";
        assert_eq!(says(&store, &board, &rules), [waits]);
        store.is_back("m_air").expect("back");
        let next = "S-1 queued to start on air · next once it has room";
        assert_eq!(says(&store, &board, &rules), [next]);
    }

    /// Another computer that shows the board does not know the settings of this one.
    #[test]
    fn a_copy_only_says_that_the_queue_chooses() {
        let mut store = store();
        let (board, keys) = main_machine(&mut store, 1);
        let rules = rules([("studio", 1, 1)]);
        queue_all(&mut store, &board, &keys, &rules);
        let copy = store.copy_of_board(board.id).expect("copy");
        let mut copy = Store::open_copy(&copy.database).expect("open");
        let link = store.hub().expect("read").expect("a connection");
        copy.show_machines(&link).expect("machines");
        let board = copy
            .board_by_id(board.id)
            .expect("read")
            .expect("the board");
        assert_eq!(
            says(&copy, &board, &MachineRules::default()),
            ["S-1 queued to start · waits for a machine (chosen by the queue)"]
        );
    }
}
