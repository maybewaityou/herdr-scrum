//! The Machine of an item that nobody has given to one, and on which the work begins here: the
//! Main Machine puts down its own name, so that every board shows who has done the item.
//!
//! Such an item is not assigned. Wherever the name would not stand for this computer any more, it
//! is an item without a Machine again, which starts here as before. Once a human has assigned it to
//! that same name, it is an assigned item like any other.

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use super::error::StoreError;
use super::hub::hub_link;
use super::machines::{record_assignment, record_machine};
use super::shared_boards::shared_board;
use super::{Store, now_rfc3339};
use crate::domain::{Item, Message, event_note};

/// SQL condition: `item` only has its Machine because the work on it has begun on the Main Machine
/// of its board, by itself or because the Start Queue has chosen that. An item that the queue has
/// chosen another one for was dispatched right after that.
fn started_here() -> String {
    let notes = [event_note::STARTED_HERE, event_note::CHOSEN];
    let [started, chosen] = notes.map(|note| format!("replace('{note}', '{{}}', item.machine)"));
    format!(
        "EXISTS (SELECT 1 FROM item_event e
                 WHERE e.id = (SELECT MAX(id) FROM item_event
                               WHERE item_id = item.id AND kind = 'machine_changed')
                   AND e.note IN ({started}, {chosen})
                   AND NOT EXISTS (SELECT 1 FROM item_event d
                                   WHERE d.item_id = item.id AND d.kind = 'dispatched'
                                     AND d.id > e.id))"
    )
}

/// Put down this computer as the Machine of `item`, which goes to In Progress in this
/// transaction. Whatever takes an item there has to call this, a start from the queue with its
/// `turn`.
///
/// It does nothing for an item that has a Machine, as every one that was dispatched, nor on a
/// board that is not shared: nobody asks there which computer it was.
pub(super) fn record_start_here(
    tx: &Transaction<'_>,
    item: &Item,
    turn: Option<i64>,
    now: &str,
) -> Result<(), StoreError> {
    if item.machine.is_some() || shared_board(tx, item.board_id)?.is_none() {
        return Ok(());
    }
    let Some(here) = hub_link(tx)?.map(|link| link.name) else {
        return Ok(());
    };
    let set = "UPDATE item SET machine = ?2 WHERE id = ?1";
    tx.execute(set, params![item.id, here])?;
    if !has_chosen(tx, item.id, turn, &here)? {
        let note = Message::new(event_note::STARTED_HERE, [here]).to_string();
        record_machine(tx, item.id, &note, now)?;
    }
    Ok(())
}

/// Whether the Start Queue has chosen `here` for this very `turn`, and the history says so. What it
/// says about an earlier one, whose agent did not start, is not about this start.
fn has_chosen(
    tx: &Transaction<'_>,
    item: i64,
    turn: Option<i64>,
    here: &str,
) -> Result<bool, StoreError> {
    let Some(turn) = turn else {
        return Ok(false);
    };
    let chosen = Message::new(event_note::CHOSEN, [here.to_string()]).to_string();
    let last = "SELECT e.note IS ?3 FROM item_event e JOIN queued_start q ON q.item_id = e.item_id
                WHERE e.item_id = ?1 AND e.kind = 'machine_changed' AND q.id = ?2 AND q.anywhere
                ORDER BY e.id DESC LIMIT 1";
    let last = tx.query_row(last, params![item, turn, chosen], |row| row.get(0));
    Ok(last.optional()?.unwrap_or(false))
}

/// Once this computer has another name or none, have the items that are not finished go on here
/// which only have the old one because of [`record_start_here`]: those of one board, or of all.
/// Otherwise they would count as assigned to another Machine.
pub(super) fn forget_old_name(
    tx: &Transaction<'_>,
    board_id: Option<i64>,
) -> Result<(), StoreError> {
    let named = tx
        .prepare(&format!(
            "SELECT id, machine FROM item
             WHERE machine IS NOT NULL AND machine IS NOT (SELECT name FROM hub)
               AND status NOT IN ('done', 'cancelled') AND (?1 IS NULL OR board_id = ?1)
               AND {}",
            started_here()
        ))?
        .query_map([board_id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(i64, String)>>>()?;
    let now = now_rfc3339();
    for (id, machine) in named {
        tx.execute("UPDATE item SET machine = NULL WHERE id = ?1", [id])?;
        record_assignment(tx, id, Some(&machine), None, &now)?;
    }
    Ok(())
}

/// See [`Store::is_started_here`].
pub(super) fn is_started_here(conn: &Connection, item: &Item) -> Result<bool, StoreError> {
    let query = format!("SELECT 1 FROM item WHERE id = ?1 AND {}", started_here());
    Ok(conn.prepare_cached(&query)?.exists([item.id])?)
}

impl Store {
    /// Whether nobody has given the item to the Machine that it has: the work on it has begun on
    /// the Main Machine of its board, which has put down its name.
    pub fn is_started_here(&self, item: &Item) -> Result<bool, StoreError> {
        is_started_here(&self.conn, item)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::BTreeMap;
    use std::slice;

    use crate::domain::{
        AgentStatus, Board, EventKind, MachineRule, MachineRules, ReworkBy, ReworkKind, Status,
    };
    use crate::store::sqlite::test_support::*;
    use crate::store::{
        AgentStateUpdate, ItemEdit, NewAgentLink, NewQueuedStart, NewRework, RestorePayload,
        ReusedItem, StartAt,
    };
    use crate::test_dispatch;

    const DEV: NewAgentLink<'static> = NewAgentLink {
        workspace_id: "w1",
        tab_id: None,
        pane_id: "w1:p1",
        agent_name: "dev",
        kind: "claude",
    };

    const CLAUDE: NewQueuedStart<'static> = NewQueuedStart {
        agent: "claude",
        agent_args: None,
        limit: None,
    };

    /// This computer is `mini` from now on, and the board is a Shared Board.
    fn share(store: &mut Store, board: &Board) {
        connect_to_sample_hub(store);
        store.share_board(board.id, "b_1").expect("share");
    }

    fn main_machine() -> (Store, Board) {
        let mut store = store();
        let board = board(&mut store);
        share(&mut store, &board);
        (store, board)
    }

    fn item(store: &Store, board: &Board, key: &str) -> Item {
        store.get_item(board.id, key).unwrap().expect("an item")
    }

    /// The Machine of an item, and what its history says about that.
    fn machine(store: &Store, board: &Board, key: &str) -> (Option<String>, Vec<String>) {
        let item = item(store, board, key);
        let events = store.events_for_item(item.id).expect("history").into_iter();
        let events = events.filter(|event| event.is(EventKind::MachineChanged));
        let notes = events.filter_map(|event| event.note).collect();
        (item.machine, notes)
    }

    fn known(name: &str, notes: &[&str]) -> (Option<String>, Vec<String>) {
        let notes = notes.iter().map(|note| (*note).to_string());
        (Some(name.to_string()), notes.collect())
    }

    fn none(notes: &[&str]) -> (Option<String>, Vec<String>) {
        (None, known("", notes).1)
    }

    fn move_to(store: &mut Store, board: &Board, key: &str, status: Status) {
        store.move_item(board.id, key, status).expect("move");
    }

    fn start(store: &mut Store, board: &Board, key: &str) {
        store.start_item(board.id, key, DEV).expect("start");
    }

    /// Put an item into the queue and start it. `by_queue` if that is to choose its Machine, which
    /// can only be this computer.
    fn start_queued(store: &mut Store, board: &Board, key: &str, by_queue: bool) {
        let turn = queue(store, board, key, by_queue);
        store
            .start_queued_item(board.id, key, DEV, turn)
            .expect("start");
    }

    fn queue(store: &mut Store, board: &Board, key: &str, by_queue: bool) -> i64 {
        let here = MachineRule {
            name: "mini".to_string(),
            rank: 1,
            limit: None,
            max_difficulty: None,
        };
        let rules = MachineRules {
            machines: vec![here],
            ..MachineRules::default()
        };
        let at = if by_queue {
            StartAt::Chosen
        } else {
            StartAt::Assigned
        };
        let keys = [key.to_string()];
        let queued = store
            .queue_starts_at(board.id, &keys, at, &rules, CLAUDE)
            .expect("queue");
        assert!(queued[0].1.is_starting());
        queued[0].1.id
    }

    type Step = fn(&mut Store, &Board, &str);

    /// Each has the item as it was before the board was shared, and takes it to In Progress.
    #[test]
    fn however_an_item_gets_to_in_progress_it_has_this_computer() {
        let to_review: Step = |store, board, key| {
            start(store, board, key);
            move_to(store, board, key, Status::Review);
        };
        let ways: [(&str, Step, Step); 9] = [
            ("a start", |_, _, _| {}, start),
            (
                "a queued start",
                |_, _, _| {},
                |store, board, key| start_queued(store, board, key, false),
            ),
            (
                "a move",
                |_, _, _| {},
                |store, board, key| move_to(store, board, key, Status::InProgress),
            ),
            (
                "a linked agent that works",
                |_, _, _| {},
                |store, board, key| {
                    store
                        .link_item(board.id, key, None, Some("w1:p1"), None, Some("dev"))
                        .expect("link");
                    let (status, notes) = (item(store, board, key).status, none(&[]));
                    assert_eq!(status, Status::Ready);
                    assert_eq!(machine(store, board, key), notes);
                    let update = AgentStateUpdate {
                        pane_id: Some("w1:p1".to_string()),
                        agent_name: Some("dev".to_string()),
                        status: AgentStatus::Working,
                    };
                    store.apply_agent_states(board.id, &[update]).expect("sync");
                },
            ),
            (
                "the end of a block",
                |store, board, key| {
                    start(store, board, key);
                    store.block_item(board.id, key, None, None).expect("block");
                },
                |store, board, key| {
                    let unblocked = store.unblock_item(board.id, key, None, None);
                    unblocked.expect("unblock");
                },
            ),
            ("a move out of Review", to_review, |store, board, key| {
                move_to(store, board, key, Status::InProgress)
            }),
            ("a Rework", to_review, |store, board, key| {
                let rework = NewRework {
                    by: ReworkBy::Human,
                    kind: Some(ReworkKind::Human),
                    agent_kind: None,
                    reason: "no tests",
                    commit: None,
                    unmerged_base: None,
                };
                let reworked = store.rework_item(board.id, key, rework, Some(DEV));
                reworked.expect("rework");
            }),
            (
                "opening it again",
                |store, board, key| {
                    start(store, board, key);
                    move_to(store, board, key, Status::Review);
                    move_to(store, board, key, Status::Done);
                },
                |store, board, key| move_to(store, board, key, Status::InProgress),
            ),
            (
                "a second start",
                |store, board, key| {
                    start(store, board, key);
                    move_to(store, board, key, Status::Ready);
                },
                start,
            ),
        ];
        for (way, before, goes_on) in ways {
            let mut store = store();
            let board = board(&mut store);
            let key = ready_item(&mut store, board.id);
            before(&mut store, &board, &key);
            assert_eq!(
                machine(&store, &board, &key),
                none(&[]),
                "{way}: not shared"
            );
            share(&mut store, &board);
            goes_on(&mut store, &board, &key);
            assert_eq!(
                item(&store, &board, &key).status,
                Status::InProgress,
                "{way}"
            );

            // It keeps it, and nothing says it a second time.
            let here = known("mini", &["started on mini"]);
            assert_eq!(machine(&store, &board, &key), here, "{way}");
            for status in [
                Status::Review,
                Status::Done,
                Status::InProgress,
                Status::Ready,
            ] {
                move_to(&mut store, &board, &key, status);
                assert_eq!(machine(&store, &board, &key), here, "{way}: {status}");
            }
            start(&mut store, &board, &key);
            move_to(&mut store, &board, &key, Status::Ready);
            move_to(&mut store, &board, &key, Status::Backlog);
            assert_eq!(machine(&store, &board, &key), here, "{way}");
        }
    }

    #[test]
    fn the_history_says_it_once_if_the_queue_has_chosen_this_computer() {
        let (mut store, board) = main_machine();
        let key = ready_item(&mut store, board.id);
        let turn = queue(&mut store, &board, &key, true);
        let chosen = ["the start queue chose mini"];
        store.fail_queued_start(turn, "no disk").expect("fail");
        assert_eq!(machine(&store, &board, &key), none(&chosen), "no agent");

        start_queued(&mut store, &board, &key, true);
        let both = [chosen[0]; 2];
        assert_eq!(machine(&store, &board, &key), known("mini", &both));
        assert!(store.is_started_here(&item(&store, &board, &key)).unwrap());
    }

    /// What it says about an agent that did not start is not about the next one.
    #[test]
    fn the_history_says_it_after_a_choice_whose_agent_did_not_start() {
        let ways: [(&str, Step); 3] = [
            ("a start", start),
            ("a move", |store, board, key| {
                move_to(store, board, key, Status::InProgress)
            }),
            ("a queued start", |store, board, key| {
                start_queued(store, board, key, false)
            }),
        ];
        for (way, goes_on) in ways {
            let (mut store, board) = main_machine();
            let key = ready_item(&mut store, board.id);
            let turn = queue(&mut store, &board, &key, true);
            store.fail_queued_start(turn, "no disk").expect("fail");
            goes_on(&mut store, &board, &key);
            let notes = ["the start queue chose mini", "started on mini"];
            assert_eq!(
                machine(&store, &board, &key),
                known("mini", &notes),
                "{way}"
            );
            assert!(store.is_started_here(&item(&store, &board, &key)).unwrap());
        }
    }

    #[test]
    fn an_item_whose_agent_does_not_start_has_no_machine() {
        let (mut store, board) = main_machine();
        let key = ready_item(&mut store, board.id);
        let turn = queue(&mut store, &board, &key, false);
        assert_eq!(machine(&store, &board, &key), none(&[]), "it is starting");
        store.fail_queued_start(turn, "no disk").expect("fail");
        let late = store.start_queued_item(board.id, &key, DEV, turn);
        assert!(matches!(late, Err(StoreError::LeftStartQueue(_))));
        assert_eq!(machine(&store, &board, &key), none(&[]));
    }

    #[test]
    fn nothing_is_put_down_where_there_is_one_computer_only() {
        let mut store = store();
        let board = board(&mut store);
        let [without_hub, not_shared, later] = [(); 3].map(|()| ready_item(&mut store, board.id));
        start(&mut store, &board, &without_hub);
        connect_to_sample_hub(&mut store);
        start(&mut store, &board, &not_shared);
        store.share_board(board.id, "b_1").expect("share");
        store.unshare_board(board.id).expect("unshare");
        start(&mut store, &board, &later);
        for key in [without_hub, not_shared, later] {
            assert_eq!(machine(&store, &board, &key), none(&[]), "{key}");
        }
    }

    #[test]
    fn an_item_with_a_machine_stays_as_it_is() {
        let (mut store, board) = main_machine();
        for name in ["air", "mini"] {
            let key = ready_item(&mut store, board.id);
            store
                .assign_items(board.id, slice::from_ref(&key), Some(name))
                .expect("assign");
            move_to(&mut store, &board, &key, Status::InProgress);
            let assigned = known(name, &[&format!("assigned to {name}")]);
            assert_eq!(machine(&store, &board, &key), assigned);
            assert!(!store.is_started_here(&item(&store, &board, &key)).unwrap());
        }
    }

    #[test]
    fn an_item_of_another_main_machine_has_none_here() {
        let mut store = store();
        let board = board(&mut store);
        let received = received_from_mac(&mut store, &board).key;
        for status in [Status::Review, Status::InProgress] {
            move_to(&mut store, &board, &received, status);
        }
        assert_eq!(machine(&store, &board, &received), none(&[]));
    }

    /// S-1 is In Progress and S-2 Done, both only started here. A human has assigned S-3.
    fn three_items() -> (Store, Board) {
        let (mut store, board) = main_machine();
        for key in ["S-1", "S-2", "S-3"] {
            assert_eq!(ready_item(&mut store, board.id), key);
        }
        let last = ["S-3".to_string()];
        store
            .assign_items(board.id, &last, Some("mini"))
            .expect("assign");
        for key in ["S-1", "S-2", "S-3"] {
            move_to(&mut store, &board, key, Status::InProgress);
        }
        move_to(&mut store, &board, "S-2", Status::Review);
        move_to(&mut store, &board, "S-2", Status::Done);
        (store, board)
    }

    fn has_forgotten(store: &Store, board: &Board) {
        let forgotten = none(&["started on mini", "no longer assigned to mini"]);
        assert_eq!(machine(store, board, "S-1"), forgotten);
        let done = known("mini", &["started on mini"]);
        assert_eq!(machine(store, board, "S-2"), done);
        let assigned = known("mini", &["assigned to mini"]);
        assert_eq!(machine(store, board, "S-3"), assigned);
    }

    /// Without a connection, nobody knows that `mini` was this computer.
    #[test]
    fn what_was_started_here_goes_on_here_once_this_computer_has_lost_its_name() {
        let (mut store, board) = three_items();
        store.forget_hub().expect("disconnect");
        has_forgotten(&store, &board);

        let (mut store, board) = three_items();
        let link = store.hub().expect("read").expect("a connection");
        let connect = |store: &mut Store, id: &str, name: &str| {
            let connected = store.connect_hub(id, name, true, &link.machines);
            connected.expect("connect");
        };
        connect(&mut store, "m_2", "mini");
        let same = known("mini", &["started on mini"]);
        assert_eq!(machine(&store, &board, "S-1"), same);
        connect(&mut store, "m_air", "air");
        has_forgotten(&store, &board);
        move_to(&mut store, &board, "S-1", Status::Ready);
        start(&mut store, &board, "S-1");
        let (now, notes) = machine(&store, &board, "S-1");
        assert_eq!(now.as_deref(), Some("air"));
        assert_eq!(notes.last().map(String::as_str), Some("started on air"));
    }

    /// A backup of the three items, restored into `store`.
    fn restore_three_items(store: &mut Store) -> Board {
        let payload = backup(&three_items());
        store.restore_board(&payload).expect("restore")
    }

    fn backup((store, board): &(Store, Board)) -> RestorePayload {
        let items = ["S-1", "S-2", "S-3"].map(|key| item(store, board, key));
        let events = items.iter().map(|item| {
            let events = store.events_for_item(item.id).expect("history");
            (item.key.clone(), events)
        });
        RestorePayload {
            board_slug: "demo".to_string(),
            board_name: "Demo".to_string(),
            board_repo_root: None,
            sprints: Vec::new(),
            sprint_snapshots: Vec::new(),
            events: events.collect::<BTreeMap<_, _>>(),
            items: items.to_vec(),
            events_by_human: None,
            event_sprints: BTreeMap::new(),
            dependencies: Vec::new(),
            product_goals: Vec::new(),
            follow_ups: Vec::new(),
        }
    }

    #[test]
    fn a_backup_of_another_computer_goes_on_where_it_is_restored() {
        let mut other = store();
        let board = restore_three_items(&mut other);
        has_forgotten(&other, &board);

        let mut same = store();
        connect_to_sample_hub(&mut same);
        let board = restore_three_items(&mut same);
        let started = known("mini", &["started on mini"]);
        assert_eq!(machine(&same, &board, "S-1"), started);
        assert_eq!(machine(&same, &board, "S-2"), started);
    }

    #[test]
    fn only_a_machine_that_was_chosen_for_an_item_goes_along_to_another_board() {
        let (mut store, board) = three_items();
        let other = store.get_or_create_board("other", "Other", None).unwrap();
        let chosen = ready_item(&mut store, board.id);
        test_dispatch::dispatched(&store.conn, &chosen, "air");
        let id = item(&store, &board, &chosen).id;
        for (kind, note) in [
            ("machine_changed", "the start queue chose air"),
            ("dispatched", "to air from main at 0"),
        ] {
            let add = "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, '', ?2, ?3)";
            store.conn.execute(add, params![id, kind, note]).unwrap();
        }
        for (key, expected) in [("S-1", None), ("S-3", Some("mini")), (&chosen, Some("air"))] {
            let copy = store.transfer_item(board.id, other.id, key, true);
            assert_eq!(copy.expect("copy").machine.as_deref(), expected, "{key}");
        }
        let moved = store.transfer_item(board.id, other.id, "S-1", false);
        assert_eq!(moved.expect("move").machine, None);
    }

    #[test]
    fn a_human_can_cancel_it() {
        let (mut store, board) = main_machine();
        let key = ready_item(&mut store, board.id);
        start(&mut store, &board, &key);
        move_to(&mut store, &board, &key, Status::Ready);
        store
            .assign_items(board.id, slice::from_ref(&key), None)
            .expect("cancel");
        let notes = ["started on mini", "no longer assigned to mini"];
        assert_eq!(machine(&store, &board, &key), none(&notes));
        start(&mut store, &board, &key);
        let again = [&notes[..], &notes[..1]].concat();
        assert_eq!(machine(&store, &board, &key), known("mini", &again));
    }

    fn edit_machine(store: &mut Store, board: &Board, key: &str, machine: Option<Option<String>>) {
        let item = item(store, board, key);
        let edit = ItemEdit {
            title: "another title".to_string(),
            kind: item.kind,
            priority: item.priority,
            points: item.points,
            difficulty: item.difficulty,
            description: item.description,
            acceptance: item.acceptance,
            labels: item.labels,
            external_ref: item.external_ref,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            machine,
        };
        store.update_item(board.id, key, &edit).expect("edit");
    }

    fn queue_at(store: &mut Store, board: &Board, key: &str, at: StartAt<'_>) {
        let (keys, rules) = ([key.to_string()], MachineRules::default());
        let queued = store.queue_starts_at(board.id, &keys, at, &rules, CLAUDE);
        let turn = queued.expect("queue")[0].1.id;
        store.fail_queued_start(turn, "no disk").expect("fail");
    }

    /// The name stays, and from then on the item is one that a human has assigned.
    #[test]
    fn a_human_can_assign_it_to_the_machine_that_it_has() {
        let ways: [(&str, Step); 4] = [
            ("an assignment", |store, board, key| {
                let keys = [key.to_string()];
                let assigned = store.assign_items(board.id, &keys, Some("mini"));
                assigned.expect("assign");
            }),
            ("an edit", |store, board, key| {
                edit_machine(store, board, key, Some(Some("mini".to_string())));
            }),
            ("a plan", |store, board, key| {
                let reused = ReusedItem {
                    key: key.to_string(),
                    machine: Some("mini".to_string()),
                    difficulty: None,
                };
                let plan = store.start_sprint_with_plan(board.id, "S", 14, None, &[], &[reused]);
                plan.expect("plan");
            }),
            ("a queued start there", |store, board, key| {
                queue_at(store, board, key, StartAt::Machine("mini"));
            }),
        ];
        for (way, assign) in ways {
            for by_queue in [false, true] {
                let (mut store, board) = main_machine();
                let other = store.get_or_create_board("other", "Other", None).unwrap();
                let key = ready_item(&mut store, board.id);
                start_queued(&mut store, &board, &key, by_queue);
                move_to(&mut store, &board, &key, Status::Ready);
                assign(&mut store, &board, &key);
                let first =
                    ["started on mini", "the start queue chose mini"][usize::from(by_queue)];
                let assigned = known("mini", &[first, "assigned to mini"]);
                assert_eq!(machine(&store, &board, &key), assigned, "{way}");
                assert!(!store.is_started_here(&item(&store, &board, &key)).unwrap());

                // It is the same as for an item that was assigned first.
                let again = store.assign_items(board.id, slice::from_ref(&key), Some("mini"));
                again.expect("again");
                let copy = store.transfer_item(board.id, other.id, &key, true);
                assert_eq!(
                    copy.expect("copy").machine.as_deref(),
                    Some("mini"),
                    "{way}"
                );
                store.forget_hub().expect("disconnect");
                assert_eq!(machine(&store, &board, &key), assigned, "{way}");
                let moved = store.transfer_item(board.id, other.id, &key, false);
                assert_eq!(
                    moved.expect("move").machine.as_deref(),
                    Some("mini"),
                    "{way}"
                );
            }
        }
    }

    #[test]
    fn nobody_assigns_it_by_something_else() {
        let (mut store, board) = main_machine();
        let key = ready_item(&mut store, board.id);
        start(&mut store, &board, &key);
        move_to(&mut store, &board, &key, Status::Ready);
        for at in [StartAt::Assigned, StartAt::AssignedOrChosen] {
            queue_at(&mut store, &board, &key, at);
        }
        edit_machine(&mut store, &board, &key, None);
        let started = known("mini", &["started on mini"]);
        assert_eq!(machine(&store, &board, &key), started);
        assert!(store.is_started_here(&item(&store, &board, &key)).unwrap());
    }
}
