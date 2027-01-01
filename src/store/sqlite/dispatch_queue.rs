//! The items of the Start Queue that are for other Machines, see [`Destination`].
//!
//! No process claims them as it does an item for this computer. The Dispatch takes the place
//! of the entry in the transaction that writes its message, so at any moment an item either
//! waits, or is on its way and takes up room at its Machine.
//!
//! [`Destination`]: crate::domain::Destination

use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, params};

use super::Store;
use super::error::StoreError;
use super::hub::hub_link;
use super::machine_choice::chosen_queue;
use super::machines::at_work_by_machine;
use super::messages::Handling;
use crate::domain::MachineRules;

/// How many items of a board are at work on the other Machine called `machine`: In Progress
/// there, or dispatched there and about to start. The latter are still Ready.
pub(super) fn at_work_on(
    conn: &Connection,
    board_id: i64,
    machine: &str,
) -> Result<u32, StoreError> {
    let hub = hub_link(conn)?;
    let machine = match hub.as_ref().is_some_and(|hub| hub.is_this(machine)) {
        true => None,
        false => Some(machine.to_string()),
    };
    let work = at_work_by_machine(conn, board_id)?;
    Ok(work.get(&machine).copied().unwrap_or_default().count())
}

/// See [`Store::is_turn_to_dispatch`].
fn is_turn(
    conn: &Connection,
    board_id: i64,
    id: i64,
    limit: Option<u32>,
    rules: &MachineRules,
) -> Result<bool, StoreError> {
    let queue = chosen_queue(conn, board_id, rules, false)?;
    let Some(at) = queue.iter().position(|(_, queued)| queued.id == id) else {
        return Ok(false);
    };
    let queued = &queue[at].1;
    let Some(machine) = queued.machine().filter(|_| queued.waits_for_room()) else {
        return Ok(false);
    };
    let Some(limit) = limit else {
        return Ok(true);
    };
    // One ahead that waits for its last work keeps the next place at this Machine.
    let kept = queue[..at]
        .iter()
        .filter(|(_, ahead)| ahead.keeps_place_at(machine))
        .count() as u32;
    Ok(at_work_on(conn, board_id, machine)? + kept < limit)
}

impl Handling<'_> {
    /// [`Store::is_turn_to_dispatch`], for whoever dispatches the item in this transaction. Until
    /// that is over, nobody else can take the room.
    pub fn is_turn_to_dispatch(
        &self,
        board_id: i64,
        id: i64,
        limit: Option<u32>,
        rules: &MachineRules,
    ) -> Result<bool, StoreError> {
        is_turn(&self.0, board_id, id, limit, rules)
    }
}

impl Store {
    /// Whether the item with the entry `id` can be dispatched now: it is still in the queue, what
    /// it depends on is Done, its Machine is Online, and fewer than `limit` items are at work
    /// there or on their way, or keep the next place while they wait for their last work.
    pub fn is_turn_to_dispatch(
        &self,
        board_id: i64,
        id: i64,
        limit: Option<u32>,
        rules: &MachineRules,
    ) -> Result<bool, StoreError> {
        is_turn(&self.conn, board_id, id, limit, rules)
    }

    /// How many more items the other Machine called `machine` has room for, given the `limit`.
    /// `None` for any number.
    pub fn room_on(
        &self,
        board_id: i64,
        machine: &str,
        limit: Option<u32>,
    ) -> Result<Option<u32>, StoreError> {
        let Some(limit) = limit else {
            return Ok(None);
        };
        let at_work = at_work_on(&self.conn, board_id, machine)?;
        Ok(Some(limit.saturating_sub(at_work)))
    }

    /// The keys of the items in the queue that wait for nothing but their Machine, by its name.
    pub fn queued_by_machine(
        &self,
        board_id: i64,
    ) -> Result<BTreeMap<String, Vec<String>>, StoreError> {
        let mut machines: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (key, queued) in self.start_queue(board_id)? {
            if let Some(machine) = queued.machine()
                && !queued.has_open_dependencies()
            {
                machines.entry(machine.to_string()).or_default().push(key);
            }
        }
        Ok(machines)
    }

    /// Record which other Machines have joined the board, as the Hub has just said.
    pub(super) fn record_joined(
        &mut self,
        hub_board_id: &str,
        machine_ids: &[String],
    ) -> Result<(), StoreError> {
        let machine_ids = serde_json::to_string(machine_ids)?;
        // Every step says so, and all open boards load everything again after a change.
        let known = "SELECT 1 FROM shared_board WHERE hub_board_id = ?1 AND machine_ids IS ?2";
        let mut known = self.conn.prepare_cached(known)?;
        if !known.exists([hub_board_id, &machine_ids])? {
            self.conn.execute(
                "UPDATE shared_board SET machine_ids = ?2 WHERE hub_board_id = ?1",
                [hub_board_id, &machine_ids],
            )?;
        }
        Ok(())
    }

    /// Whether the other Machine called `machine` had joined the Shared Board when the Hub last
    /// said who has. `true` as long as it has not said anything, and `false` for a Machine that
    /// the Hub does not know.
    pub fn has_joined(&self, board_id: i64, machine: &str) -> Result<bool, StoreError> {
        let joined = "SELECT machine_ids IS NULL OR EXISTS (
                        SELECT 1 FROM machine m
                        WHERE m.name = ?2 AND m.id IN (SELECT value FROM json_each(machine_ids)))
                      FROM shared_board WHERE board_id = ?1";
        let mut stmt = self.conn.prepare_cached(joined)?;
        let joined = stmt.query_row(params![board_id, machine], |row| row.get(0));
        Ok(joined.optional()?.unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Barrier;
    use std::thread;

    use jiff::{SignedDuration, Timestamp};

    use crate::domain::dispatch::{DispatchEnd, NewDispatch, StartPayload};
    use crate::domain::{Board, HubLink, Item, MachineRules, Status};
    use crate::store::sqlite::test_support::*;
    use crate::store::{NewQueuedStart, StartAt};
    use crate::test_dispatch::TestDispatch;

    const CLAUDE: NewQueuedStart<'static> = NewQueuedStart {
        agent: "claude",
        agent_args: None,
        limit: None,
    };

    /// This computer is `mini`, `air` is Online, and `studio` is Offline. Both have joined the
    /// Shared Board. An item is Ready for each of the `machines`: S-1 for the first, and so on.
    fn main_machine(store: &mut Store, machines: &[Option<&str>]) -> (Board, Vec<String>) {
        connect_to_sample_hub(store);
        let board = board(store);
        store.share_board(board.id, "b_1").expect("share");
        let joined = ["m_air", "m_studio"].map(str::to_string);
        store.keep_machines("b_1", &joined).expect("joined");
        let keys = machines.iter().map(|machine| {
            let key = ready_item(store, board.id);
            let one = std::slice::from_ref(&key);
            store.assign_items(board.id, one, *machine).expect("assign");
            key
        });
        let keys = keys.collect();
        (board, keys)
    }

    fn item(store: &Store, board: &Board, key: &str) -> Item {
        store.get_item(board.id, key).unwrap().expect("an item")
    }

    /// The queue in short: the keys, and what they wait for.
    fn queue(store: &Store, board: &Board) -> Vec<String> {
        let queue = store.start_queue(board.id).expect("queue").into_iter();
        queue
            .map(|(key, queued)| format!("{key} {}", queued.standing()))
            .collect()
    }

    fn turn(store: &Store, board: &Board, key: &str) -> i64 {
        let queued = store.queued_start(&item(store, board, key)).expect("read");
        queued.expect("it is in the queue").id
    }

    fn is_turn(store: &Store, board: &Board, key: &str, limit: Option<u32>) -> bool {
        let id = turn(store, board, key);
        store
            .is_turn_to_dispatch(board.id, id, limit, &MachineRules::default())
            .expect("look up")
    }

    /// Dispatch an item for its entry `turn`, if there is room. Returns the number of the Dispatch.
    fn dispatch(
        store: &mut Store,
        board: &Board,
        key: &str,
        turn: i64,
        limit: Option<u32>,
    ) -> Result<Option<String>, StoreError> {
        let start = TestDispatch {
            key: key.to_string(),
            ..TestDispatch::default()
        };
        let start: StartPayload = serde_json::from_value(start.start()).expect("a start");
        let rules = MachineRules::default();
        store.in_one_transaction(|handling| {
            if !handling.is_turn_to_dispatch(board.id, turn, limit, &rules)? {
                return Ok(None);
            }
            let dispatched = handling.dispatch(NewDispatch {
                board_id: board.id,
                machine: "air",
                start: &start,
                file: None,
                replaces: None,
                turn: Some(turn),
            })?;
            Ok(Some(dispatched.id))
        })
    }

    fn kinds(store: &Store, board: &Board, key: &str) -> Vec<(String, Option<String>)> {
        let events = store
            .events_for_item(item(store, board, key).id)
            .expect("history");
        let events = events.into_iter().rev();
        let mut events: Vec<_> = events.map(|event| (event.kind, event.note)).collect();
        events.truncate(1);
        events
    }

    #[test]
    fn every_machine_has_room_and_a_queue_of_its_own() {
        let mut store = store();
        let (air, studio) = (Some("air"), Some("studio"));
        let machines = [None, air, None, air, studio, air];
        let (board, keys) = main_machine(&mut store, &machines);
        store
            .add_dependency(board.id, "S-4", "S-1")
            .expect("depend");
        let one = NewQueuedStart {
            limit: Some(1),
            ..CLAUDE
        };
        store.queue_starts(board.id, &keys, one).expect("queue");
        assert_eq!(
            queue(&store, &board),
            [
                "S-1 starting its agent",
                "S-2 queued to start on air · next once it has room",
                "S-3 queued to start · next once In Progress has room",
                "S-4 queued to start on air · waits for S-1",
                "S-5 queued to start on studio · waits until it is online",
                "S-6 queued to start on air · waits for room there, 1 ahead",
            ]
        );
        let queued = |note: &str| [("start_queued".to_string(), Some(note.to_string()))];
        assert_eq!(kinds(&store, &board, "S-2"), queued("for air"));
        assert_eq!(kinds(&store, &board, "S-4"), queued("waits for S-1"));
        let absent = queued("waits until studio is online");
        assert_eq!(kinds(&store, &board, "S-5"), absent);
        let waiting = store.queued_by_machine(board.id).expect("look up");
        let expected = [("air", vec!["S-2", "S-6"]), ("studio", vec!["S-5"])];
        assert_eq!(
            waiting.into_iter().collect::<Vec<_>>(),
            expected.map(|(name, keys)| (
                name.to_string(),
                Vec::from(keys.as_slice())
                    .iter()
                    .map(|key| key.to_string())
                    .collect()
            ))
        );

        // The one place here is taken, which is nothing to `air`.
        assert!(is_turn(&store, &board, "S-2", Some(1)));
        assert!(!is_turn(&store, &board, "S-2", Some(0)));
        assert!(!is_turn(&store, &board, "S-4", None), "S-1 is not Done");
        assert!(!is_turn(&store, &board, "S-5", None), "it is Offline");
        // And what is for `air` takes up no room here.
        let here = turn(&store, &board, "S-3");
        assert!(!store.claim_start(board.id, here, Some(1), 0).unwrap());
        store.move_item(board.id, "S-1", Status::Backlog).unwrap();
        assert!(store.claim_start(board.id, here, Some(1), 0).unwrap());
    }

    #[test]
    fn what_is_on_its_way_takes_up_room_there_until_it_is_over() {
        let mut store = store();
        let (board, keys) = main_machine(&mut store, &[Some("air"); 3]);
        store.queue_starts(board.id, &keys, CLAUDE).expect("queue");
        let id = turn(&store, &board, "S-1");
        let sent = dispatch(&mut store, &board, "S-1", id, Some(1)).expect("dispatch");
        let sent = sent.expect("there is room");
        assert_eq!(queue(&store, &board).len(), 2, "it has left the queue");
        assert_eq!(store.room_on(board.id, "air", Some(2)).unwrap(), Some(1));
        assert_eq!(store.room_on(board.id, "studio", Some(2)).unwrap(), Some(2));

        // Its agent has not started yet, and then it has.
        let next = turn(&store, &board, "S-2");
        let refused = dispatch(&mut store, &board, "S-2", next, Some(1));
        assert_eq!(refused.expect("no error"), None);
        store
            .in_one_transaction(|handling| handling.dispatch_started(&sent))
            .expect("started");
        store
            .move_item(board.id, "S-1", Status::InProgress)
            .expect("move");
        assert!(!is_turn(&store, &board, "S-2", Some(1)));
        assert!(is_turn(&store, &board, "S-2", Some(2)));
        store.move_item(board.id, "S-1", Status::Review).unwrap();
        let second = dispatch(&mut store, &board, "S-2", next, Some(1));
        let second = second.expect("dispatch").expect("the place is free");

        // One that could not be started leaves its place to the next.
        assert!(!is_turn(&store, &board, "S-3", Some(1)));
        store
            .in_one_transaction(|handling| handling.end_dispatch(&second, &DispatchEnd::Withdrawn))
            .expect("end");
        assert!(is_turn(&store, &board, "S-3", Some(1)));
    }

    /// Both have found out before that it is the turn of the item.
    #[test]
    fn two_processes_never_dispatch_the_same_item_or_take_the_same_place() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("scrum.db");
        let mut store = Store::open(&path).expect("open");
        let (board, keys) = main_machine(&mut store, &[Some("air"); 2]);
        store.queue_starts(board.id, &keys, CLAUDE).expect("queue");
        let turns = ["S-1", "S-2"].map(|key| turn(&store, &board, key));
        // Two for the same item, and one for another one.
        let wants = [("S-1", turns[0]), ("S-1", turns[0]), ("S-2", turns[1])];
        let ready = Barrier::new(wants.len());
        let sent = thread::scope(|scope| {
            let processes = wants.map(|(key, id)| {
                let (path, ready, board) = (&path, &ready, &board);
                scope.spawn(move || {
                    let mut store = Store::open(path).expect("open");
                    assert!(
                        store
                            .is_turn_to_dispatch(board.id, id, Some(1), &MachineRules::default())
                            .unwrap()
                    );
                    ready.wait();
                    dispatch(&mut store, board, key, id, Some(1)).expect("no error")
                })
            });
            processes.map(|process| process.join().expect("a process"))
        });
        assert_eq!(sent.iter().flatten().count(), 1, "{sent:?}");
        let messages = store.outgoing_messages().expect("messages");
        assert_eq!(messages.len(), 1);
        assert_eq!(queue(&store, &board).len(), 1);
    }

    #[test]
    fn an_item_that_is_called_off_stays_assigned() {
        let mut store = store();
        let (board, keys) = main_machine(&mut store, &[Some("air")]);
        store.queue_starts(board.id, &keys, CLAUDE).expect("queue");
        // It cannot change its Machine while it is in the queue.
        for machine in [None, Some("mini"), Some("studio")] {
            let error = store.assign_items(board.id, &keys, machine);
            assert!(matches!(error, Err(StoreError::WaitsToBeStarted { .. })));
        }
        let ready = item(&store, &board, "S-1");
        assert!(store.cancel_dispatch(&ready).unwrap().is_none(), "not yet");
        let id = turn(&store, &board, "S-1");
        let sent = dispatch(&mut store, &board, "S-1", id, None).expect("dispatch");
        let sent = sent.expect("it is its turn");
        // Nobody can queue it a second time.
        let twice = store.queue_starts(board.id, &keys, CLAUDE);
        assert!(matches!(twice, Err(StoreError::Dispatched { .. })));

        let called_off = store.cancel_dispatch(&ready).expect("cancel");
        assert_eq!(called_off.expect("its Dispatch").id, sent);
        let after = item(&store, &board, "S-1");
        assert_eq!(after.status, Status::Ready);
        assert_eq!(after.machine.as_deref(), Some("air"));
        assert!(!after.always_worktree);
        assert_eq!(store.open_dispatch(after.id).unwrap(), None);
        let messages = store.outgoing_messages().expect("messages").into_iter();
        let messages: Vec<_> = messages.map(|message| message.kind).collect();
        assert_eq!(messages, ["stop"], "the start was not sent yet");
        assert_eq!(kinds(&store, &board, "S-1")[0].0, "taken_back");
        store.queue_starts(board.id, &keys, CLAUDE).expect("again");

        // Once its agent works, it has to be taken back.
        let id = turn(&store, &board, "S-1");
        let sent = dispatch(&mut store, &board, "S-1", id, None).expect("dispatch");
        store
            .in_one_transaction(|handling| handling.dispatch_started(&sent.expect("its turn")))
            .expect("started");
        assert!(store.cancel_dispatch(&after).unwrap().is_none());
    }

    #[test]
    fn items_get_a_machine_and_a_place_together_or_neither() {
        let mut store = store();
        let (board, keys) = main_machine(&mut store, &[None, Some("studio"), None]);
        store.move_item(board.id, "S-3", Status::Backlog).unwrap();
        let refused = store.queue_starts_on(board.id, &keys, "air", CLAUDE);
        assert!(matches!(refused, Err(StoreError::ItemNotReady(_))));
        let machines = |store: &Store| ["S-1", "S-2"].map(|key| item(store, &board, key).machine);
        assert_eq!(machines(&store), [None, Some("studio".to_string())]);

        let both = &keys[..2];
        let rules = MachineRules::default();
        let preview =
            store.preview_starts_at(board.id, both, StartAt::Machine("air"), &rules, CLAUDE);
        let says = |queued: Vec<(Item, crate::domain::QueuedStart)>| {
            let queued = queued.into_iter();
            queued
                .map(|(item, queued)| (item.machine, queued.standing().to_string()))
                .collect::<Vec<_>>()
        };
        let preview = says(preview.expect("preview"));
        assert_eq!(machines(&store), [None, Some("studio".to_string())]);
        assert_eq!(queue(&store, &board), [""; 0]);
        let queued = store.queue_starts_on(board.id, both, "air", CLAUDE);
        assert_eq!(says(queued.expect("queue")), preview);
        assert_eq!(machines(&store), [(); 2].map(|()| Some("air".to_string())));
        assert_eq!(
            preview[1].1,
            "queued to start on air · waits for room there, 1 ahead"
        );
    }

    #[test]
    fn a_machine_has_joined_until_the_hub_says_otherwise() {
        let mut store = store();
        connect_to_sample_hub(&mut store);
        let board = board(&mut store);
        let joined = |store: &Store, name: &str| store.has_joined(board.id, name).expect("look up");
        assert!(!joined(&store, "air"), "the board is not shared");
        store.share_board(board.id, "b_1").expect("share");
        assert!(joined(&store, "air"), "nobody has said anything yet");
        store
            .keep_machines("b_1", &["m_air".to_string()])
            .expect("joined");
        assert!(joined(&store, "air") && !joined(&store, "studio"));
        // Another Machine of the same name has not joined.
        let link = HubLink::sample(Timestamp::now() + SignedDuration::from_secs(1));
        let mut machines = link.machines.clone();
        machines[0].id = "m_other".to_string();
        store
            .record_hub_contact(&link.machine_id, &link.name, true, &machines)
            .expect("record");
        assert!(!joined(&store, "air"));

        let before = store.own_writes();
        store
            .keep_machines("b_1", &["m_air".to_string()])
            .expect("the same");
        assert_eq!(store.own_writes(), before, "no board has to be read again");
        store.share_board(board.id, "b_2").expect("share anew");
        assert!(joined(&store, "studio"), "that is not known any more");
    }
}
