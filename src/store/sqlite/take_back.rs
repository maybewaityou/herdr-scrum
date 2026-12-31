//! Taking items back from the Machines that they were dispatched to, as the Main Machine and
//! the other one record it.
//!
//! The Main Machine does not wait for the other one, which may be offline for days: from now on
//! the Dispatch is over, and nothing that is said about it counts any more. The other Machine
//! gets a `stop` message. It records at once that the Dispatch is over, and lets go of the item
//! once its agent is gone, which other processes see to.

use jiff::Timestamp;
use rusqlite::{Transaction, params};

use super::agents::clear_link;
use super::dispatches::{OPEN, map_dispatch, map_received, open_dispatch, stop_dispatch};
use super::error::StoreError;
use super::hub::hub_link;
use super::items::{ITEM_COLUMNS_QUALIFIED, map_item, query_item};
use super::messages::Handling;
use super::reviews::guard_unattended;
use super::sent_progress::LAST_IS_WANTED;
use super::transitions::apply_transition;
use super::{Store, now_rfc3339};
use crate::domain::dispatch::{Dispatch, ReceivedDispatch, ReceivedStep, StopReason};
use crate::domain::{EventKind, Incoming, Item, Message, Presence, Status, event_note};

/// An item that is at another Machine now, or on its way there.
#[derive(Debug, Clone)]
pub struct ItemElsewhere {
    /// The slug of its board.
    pub board: String,
    pub item: Item,
    pub dispatch: Dispatch,
}

/// SQL condition: the Dispatch `r` of `item` has ended, and that has yet to take effect here.
/// Its agent may still be there, or the item is not yet where the Main Machine has it.
pub(super) const UNSETTLED: &str = "(r.superseded_at IS NULL AND r.step = 'ended'
      AND (COALESCE(item.workspace_id, item.pane_id, item.tab_id, item.agent_name) IS NOT NULL
           OR CASE r.stop_reason
                WHEN 'taken_back' THEN item.status IN ('in_progress', 'blocked', 'review')
                ELSE item.status <> r.stop_reason
              END))";

/// End the Dispatch of an item that is to go on here or at another Machine, and have the
/// Machine stop its agent. The item is not assigned any more. Its status is up to the caller.
///
/// If the Machine has given back commits, the item stays in worktrees, because the branch that
/// they are on is the one of its worktree. Without any, the settings of the board count again.
///
/// One that is online also tells how far the work has come by then. Nobody waits for one that is
/// not: it may take days, and what it has told before is here.
pub(super) fn take_back_in_tx(
    tx: &Transaction<'_>,
    item: &Item,
    open: &Dispatch,
) -> Result<(), StoreError> {
    call_off(tx, item, open, is_online(tx, &open.machine)?)?;
    let unassign = "UPDATE item SET machine = NULL WHERE id = ?1";
    tx.execute(unassign, [item.id])?;
    Ok(())
}

pub(super) fn is_online(tx: &Transaction<'_>, machine: &str) -> Result<bool, StoreError> {
    let presence = hub_link(tx)?.map(|hub| hub.presence(machine, Timestamp::now()));
    Ok(presence == Some(Presence::Online))
}

/// The same without a change to where the item is assigned.
pub(super) fn call_off(
    tx: &Transaction<'_>,
    item: &Item,
    open: &Dispatch,
    save: bool,
) -> Result<(), StoreError> {
    stop_dispatch(tx, item, open, StopReason::TakenBack, save)?;
    tx.execute(
        "UPDATE item SET updated_at = ?2,
                always_worktree = always_worktree AND EXISTS (
                  SELECT 1 FROM dispatch d
                  WHERE d.item_id = item.id AND d.reported_at IS NOT NULL)
         WHERE id = ?1",
        params![item.id, now_rfc3339()],
    )?;
    Ok(())
}

/// The same for an item that leaves its place on the board for another reason, if it is at
/// another Machine at all.
pub(super) fn take_back_if_dispatched(tx: &Transaction<'_>, item: &Item) -> Result<(), StoreError> {
    let Some(open) = open_dispatch(tx, item.id)? else {
        return Ok(());
    };
    take_back_in_tx(tx, item, &open)?;
    record(tx, item, &taken_back_from(&open))
}

fn taken_back_from(open: &Dispatch) -> String {
    Message::new(event_note::TAKEN_BACK, [open.machine.clone()]).to_string()
}

/// Add it to the history of an item whose status has another reason.
fn record(tx: &Transaction<'_>, item: &Item, note: &str) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, ?3, ?4)",
        params![item.id, now_rfc3339(), EventKind::TakenBack.as_str(), note],
    )?;
    Ok(())
}

/// Put an item that nobody works on any more back into Ready.
pub(super) fn let_go(tx: &Transaction<'_>, item: &Item, note: &str) -> Result<(), StoreError> {
    if item.status == Status::Ready {
        // Its agent had not started yet.
        record(tx, item, note)?;
    } else {
        apply_transition(
            tx,
            item,
            Status::Ready,
            None,
            EventKind::TakenBack,
            Some(note),
        )?;
    }
    clear_link(tx, item.id)
}

/// On the Main Machine.
impl Store {
    /// Take items back from the Machines that they were dispatched to, all of them or none. They
    /// are Ready and not assigned then, whatever has become of their agents. Refused while a
    /// Reviewer or a Finalizer is at work on one of them.
    ///
    /// Whoever calls this has to call `live_connection::wake` afterwards.
    pub fn take_back(&mut self, board_id: i64, keys: &[String]) -> Result<Vec<Item>, StoreError> {
        let tx = self.write_tx()?;
        let mut items: Vec<Item> = Vec::new();
        for key in keys {
            let item = query_item(&tx, board_id, key)?
                .ok_or_else(|| StoreError::ItemNotFound(key.clone()))?;
            if items.iter().any(|taken| taken.id == item.id) {
                continue;
            }
            let open = open_dispatch(&tx, item.id)?
                .ok_or_else(|| StoreError::NotDispatched(item.key.clone()))?;
            guard_unattended(&tx, &item)?;
            take_back_in_tx(&tx, &item, &open)?;
            let_go(&tx, &item, &taken_back_from(&open))?;
            items.push(item);
        }
        for item in &mut items {
            *item = query_item(&tx, board_id, &item.key)?
                .ok_or_else(|| StoreError::ItemNotFound(item.key.clone()))?;
        }
        tx.commit()?;
        Ok(items)
    }

    /// Take an item back whose agent has not started yet at the Machine that it was dispatched
    /// to. Unlike [`Self::take_back`] this leaves it assigned: only the start is called off.
    /// `None` if the item is at no other Machine, or if its agent is at work there.
    ///
    /// Whoever calls this has to call `live_connection::wake` afterwards.
    pub fn cancel_dispatch(&mut self, item: &Item) -> Result<Option<Dispatch>, StoreError> {
        let tx = self.write_tx()?;
        let Some(open) = open_dispatch(&tx, item.id)?.filter(Dispatch::is_starting) else {
            return Ok(None);
        };
        // There is no work yet.
        call_off(&tx, item, &open, false)?;
        record(&tx, item, &taken_back_from(&open))?;
        tx.commit()?;
        Ok(Some(open))
    }

    /// The items of all boards that are at another Machine, board by board.
    pub fn items_elsewhere(&self) -> Result<Vec<ItemElsewhere>, StoreError> {
        let conn = &self.conn;
        let mut open = conn.prepare_cached(&format!("{OPEN} ORDER BY i.board_id, i.id"))?;
        let mut item = conn.prepare_cached(&format!(
            "SELECT {ITEM_COLUMNS_QUALIFIED}, b.slug AS board_slug
             FROM item JOIN board b ON b.id = item.board_id WHERE item.id = ?1"
        ))?;
        let mut elsewhere = Vec::new();
        for dispatch in open.query_map([], map_dispatch)? {
            let dispatch = dispatch?;
            let (board, item) = item.query_row([dispatch.item_id], |row| {
                Ok((row.get("board_slug")?, map_item(row)?))
            })?;
            elsewhere.push(ItemElsewhere {
                board,
                item,
                dispatch,
            });
        }
        Ok(elsewhere)
    }
}

/// On the Machine that has had the items.
impl Handling<'_> {
    /// Whether what the message begins has to wait, because the agent that has worked on the
    /// item for the last Dispatch is still to be stopped here, or what it has left is still to
    /// be sent to the Main Machine or to be removed.
    pub fn is_being_stopped(&self, message: &Incoming) -> Result<bool, StoreError> {
        let unsettled = format!(
            "SELECT 1 FROM received_dispatch r LEFT JOIN item ON item.id = r.item_id
             WHERE r.hub_board_id = ?1 AND r.key = ?2 AND r.superseded_at IS NULL
               AND ({UNSETTLED} OR {LAST_IS_WANTED})"
        );
        let mut stmt = self.0.prepare_cached(&unsettled)?;
        Ok(stmt.exists(params![message.board, message.key()])?)
    }
}

impl Store {
    /// Those that are not over, in the order in which they came.
    pub fn open_received(&self) -> Result<Vec<ReceivedDispatch>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT * FROM received_dispatch
             WHERE superseded_at IS NULL AND step NOT IN ('not_started', 'ended') ORDER BY seq",
        )?;
        let mut rows = stmt.query([])?;
        let mut open = Vec::new();
        while let Some(row) = rows.next()? {
            open.push(map_received(row)?);
        }
        Ok(open)
    }

    /// Record that a Dispatch is over although nobody has said so: the board is not shared with
    /// this computer any more, so its Main Machine does not wait for the item.
    pub fn end_received(&mut self, id: &str) -> Result<(), StoreError> {
        let ended = self.in_one_transaction(|handling| {
            handling.set_received_step(id, ReceivedStep::Ended(StopReason::TakenBack))
        });
        match ended {
            // Its Main Machine has ended it at the same moment.
            Err(StoreError::DispatchOver(_)) => Ok(()),
            ended => ended,
        }
    }

    /// The items that their Main Machine has taken back, but which this computer has not let go
    /// of yet: their agents may still be at work.
    pub fn items_to_let_go(&self) -> Result<Vec<Item>, StoreError> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {ITEM_COLUMNS_QUALIFIED}
             FROM received_dispatch r JOIN item ON item.id = r.item_id
             WHERE r.stop_reason = 'taken_back' AND {UNSETTLED}
             ORDER BY r.seq"
        ))?;
        let items = stmt.query_map([], map_item)?;
        Ok(items.collect::<rusqlite::Result<_>>()?)
    }

    /// Record that nobody works on these items here any more that their Main Machines have taken
    /// back, on all of them or on none. It leaves out those for which another process has done so,
    /// or which were dispatched again.
    pub fn let_go_of_taken_back(&mut self, item_ids: &[i64]) -> Result<(), StoreError> {
        if item_ids.is_empty() {
            return Ok(());
        }
        let tx = self.write_tx()?;
        for item_id in item_ids {
            let item = tx
                .prepare_cached(&format!(
                    "SELECT {ITEM_COLUMNS_QUALIFIED}
                     FROM received_dispatch r JOIN item ON item.id = r.item_id
                     WHERE r.stop_reason = 'taken_back' AND item.id = ?1 AND {UNSETTLED}"
                ))?
                .query_map([item_id], map_item)?
                .next()
                .transpose()?;
            if let Some(item) = item {
                let_go(&tx, &item, event_note::TAKEN_BACK_BY)?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    use crate::domain::dispatch::{NewDispatch, STOP, StartPayload};
    use crate::domain::{BlockedBy, Board};
    use crate::store::sqlite::test_support::*;
    use crate::test_dispatch::{self, TestDispatch};

    fn item(store: &Store, board: &Board, key: &str) -> Item {
        let item = store.get_item(board.id, key).expect("look up");
        item.expect("the item")
    }

    /// The Main Machine with an item at `mini`, whose agent is at work.
    fn mac() -> (Store, Board, TestDispatch) {
        let mut store = store();
        let board = board(&mut store);
        let dispatch = dispatched_to_mini(&mut store, &board);
        (store, board, dispatch)
    }

    /// `mini` with that item.
    fn mini() -> (Store, Board, TestDispatch) {
        let mut store = store();
        let board = board(&mut store);
        let dispatch = received_from_mac(&mut store, &board);
        (store, board, dispatch)
    }

    fn take_back(store: &mut Store, board: &Board, key: &str) -> Result<Item, StoreError> {
        let mut items = store.take_back(board.id, &[key.to_string()])?;
        Ok(items.remove(0))
    }

    /// What the last event says: its kind, both statuses and its note.
    fn last_event(store: &Store, item: &Item) -> (String, Option<Status>, Option<Status>, String) {
        let event = store.events_for_item(item.id).expect("events").pop();
        let event = event.expect("an event");
        (
            event.kind,
            event.from_status,
            event.to_status,
            event.note.unwrap_or_default(),
        )
    }

    #[test]
    fn an_item_that_is_taken_back_is_ready_and_nobody_waits_for_the_other_machine() {
        for from in [Status::InProgress, Status::Blocked, Status::Review] {
            let (mut store, board, dispatch) = mac();
            let key = dispatch.key.as_str();
            if from != Status::InProgress {
                store.move_item(board.id, key, from).expect("move");
            }

            let taken = take_back(&mut store, &board, key).expect("take back");

            assert_eq!(taken.status, Status::Ready);
            assert_eq!(item(&store, &board, key).status, Status::Ready);
            assert_eq!((&taken.machine, &taken.agent_name), (&None, &None));
            assert_eq!(taken.blocked_by, None::<BlockedBy>);
            assert!(!taken.always_worktree, "no commits have come back");
            assert!(store.open_dispatch(taken.id).expect("look up").is_none());
            let note = "taken back from mini".to_string();
            assert_eq!(
                last_event(&store, &taken),
                (
                    "taken_back".to_string(),
                    Some(from),
                    Some(Status::Ready),
                    note
                )
            );
            let messages = store.outgoing_messages().expect("messages");
            let [stop] = &messages[..] else {
                panic!("one message: {messages:?}");
            };
            assert_eq!(
                (&*stop.kind, &*stop.to, &*stop.board),
                (STOP, "m_mini", "b_1")
            );
            let payload: serde_json::Value = serde_json::from_str(&stop.payload).expect("json");
            // As in the protocol.
            assert_eq!(
                payload,
                json!({ "format": 1, "key": key, "dispatch": dispatch.id, "reason": "taken_back" })
            );

            let again = take_back(&mut store, &board, key).expect_err("it is here");
            assert!(matches!(again, StoreError::NotDispatched(_)), "{again}");
        }
    }

    /// The Machine may have the message already, although the Hub has not confirmed that.
    #[test]
    fn an_item_that_is_only_on_its_way_can_be_dispatched_again_at_once() {
        let (mut store, board, dispatch) = mac();
        let key = dispatch.key.as_str();
        take_back(&mut store, &board, key).expect("take back");
        let start: StartPayload = serde_json::from_value(dispatch.start()).expect("a start");
        let new = NewDispatch {
            board_id: board.id,
            machine: "mini",
            start: &start,
            file: None,
            replaces: None,
            turn: None,
        };
        let on_its_way = store
            .in_one_transaction(|handling| handling.dispatch(new))
            .expect("dispatch");
        assert_eq!(item(&store, &board, key).status, Status::Ready);

        let taken = take_back(&mut store, &board, key).expect("take back");

        let note = "taken back from mini".to_string();
        assert_eq!(
            last_event(&store, &taken),
            ("taken_back".to_string(), None, None, note)
        );
        assert_eq!((taken.status, taken.machine), (Status::Ready, None));
        let messages = store.outgoing_messages().expect("messages").into_iter();
        let sent: Vec<_> = messages.map(|it| (it.kind, it.payload)).collect();
        assert_eq!(sent.len(), 2, "{sent:?}");
        assert!(
            sent[1].0 == STOP && sent[1].1.contains(&on_its_way.id),
            "{sent:?}"
        );
        store
            .in_one_transaction(|handling| handling.dispatch(new))
            .expect("dispatch it a third time");
    }

    #[test]
    fn commits_that_have_come_back_keep_the_item_in_worktrees() {
        let (mut store, board, dispatch) = mac();
        let key = dispatch.key.as_str();
        store
            .in_one_transaction(|handling| handling.dispatch_reported(&dispatch.id))
            .expect("report");
        assert!(
            take_back(&mut store, &board, key)
                .expect("take back")
                .always_worktree
        );

        // Neither does a later Dispatch without a report change that.
        test_dispatch::dispatched(&store.conn, key, "mini");
        assert!(
            take_back(&mut store, &board, key)
                .expect("take back")
                .always_worktree
        );
    }

    #[test]
    fn if_one_item_cannot_be_taken_back_none_is() {
        let (mut store, board, dispatch) = mac();
        let here = ready_item(&mut store, board.id);
        let keys = [dispatch.key.clone(), here.clone()];
        let error = store.take_back(board.id, &keys).expect_err("one is here");
        assert!(matches!(&error, StoreError::NotDispatched(key) if *key == here));
        let error = store.take_back(board.id, &["S-9".to_string()]);
        assert!(matches!(error, Err(StoreError::ItemNotFound(_))));
        let away = item(&store, &board, &dispatch.key);
        assert_eq!(away.status, Status::InProgress);
        assert_eq!(store.outgoing_messages().expect("messages"), []);

        // The same item twice is one.
        let twice = [dispatch.key.clone(), dispatch.key.clone()];
        assert_eq!(
            store.take_back(board.id, &twice).expect("take back").len(),
            1
        );
        assert_eq!(store.outgoing_messages().expect("messages").len(), 1);
    }

    #[test]
    fn an_item_under_review_is_not_taken_back() {
        let (mut store, board, dispatch) = mac();
        let key = dispatch.key.as_str();
        store
            .move_item(board.id, key, Status::Review)
            .expect("review");
        start_test_review(&mut store, board.id, key);
        let error = take_back(&mut store, &board, key).expect_err("under review");
        assert!(matches!(error, StoreError::UnderReview { .. }), "{error}");
        assert_eq!(item(&store, &board, key).status, Status::Review);
    }

    /// Its agent would go on, and nobody could start another one.
    #[test]
    fn an_item_at_another_machine_only_goes_back_if_it_is_taken_back() {
        let (mut store, board, dispatch) = mac();
        // It is Ready for as long as its agent has not started there.
        for (from, to) in [
            (Status::InProgress, Status::Ready),
            (Status::Ready, Status::Backlog),
        ] {
            let set = "UPDATE item SET status = ?1";
            store.conn.execute(set, [from.as_str()]).expect("set");
            let error = store.move_item(board.id, &dispatch.key, to);
            assert!(
                matches!(error, Err(StoreError::Dispatched { .. })),
                "{to:?}"
            );
            assert_eq!(item(&store, &board, &dispatch.key).status, from);
        }
        take_back(&mut store, &board, &dispatch.key).expect("take back");
        store
            .move_item(board.id, &dispatch.key, Status::Backlog)
            .expect("move");
    }

    #[test]
    fn the_end_of_a_sprint_takes_back_what_is_not_finished() {
        let (mut store, board, dispatch) = mac();
        let sprint = store
            .start_sprint(board.id, "sprint-1", 7, None)
            .expect("sprint");
        let plan = "UPDATE item SET sprint_id = ?1";
        store.conn.execute(plan, [sprint.id]).expect("plan");

        store.close_sprint(board.id).expect("close");

        let left = item(&store, &board, &dispatch.key);
        assert_eq!((left.status, &left.machine), (Status::Backlog, &None));
        assert!(!left.always_worktree);
        assert!(store.open_dispatch(left.id).expect("look up").is_none());
        let kinds: Vec<String> = store
            .events_for_item(left.id)
            .expect("events")
            .into_iter()
            .map(|event| event.kind)
            .collect();
        assert!(kinds.ends_with(&["taken_back".to_string(), "sprint_closed".to_string()]));
        let messages = store.outgoing_messages().expect("messages");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].kind, STOP);
    }

    #[test]
    fn a_board_that_is_not_shared_any_more_sends_nothing() {
        let (mut store, board, dispatch) = mac();
        store.unshare_board(board.id).expect("unshare");
        let taken = take_back(&mut store, &board, &dispatch.key).expect("take back");
        assert_eq!(taken.status, Status::Ready);
        assert_eq!(store.outgoing_messages().expect("messages"), []);
    }

    #[test]
    fn all_items_at_other_machines_are_listed_with_their_boards() {
        let (mut store, board, dispatch) = mac();
        ready_item(&mut store, board.id);
        let elsewhere = store.items_elsewhere().expect("list");
        let [there] = &elsewhere[..] else {
            panic!("one item: {elsewhere:?}");
        };
        assert_eq!((&*there.board, &there.item.key), ("demo", &dispatch.key));
        assert_eq!(there.dispatch.id, dispatch.id);
        take_back(&mut store, &board, &dispatch.key).expect("take back");
        assert!(store.items_elsewhere().expect("list").is_empty());
    }

    /// The next `start` message about the same item.
    fn next_start(dispatch: &TestDispatch) -> Incoming {
        Incoming {
            id: "the next one".to_string(),
            board: dispatch.board.clone(),
            from: dispatch.main_machine.clone(),
            kind: "start".to_string(),
            payload: dispatch.start(),
            ..Incoming::default()
        }
    }

    #[test]
    fn the_other_machine_lets_go_of_an_item_once_its_agent_is_gone() {
        let (mut store, board, dispatch) = mini();
        let next = next_start(&dispatch);
        let has_to_wait = |store: &mut Store| {
            let waits = store.in_one_transaction(|handling| handling.is_being_stopped(&next));
            waits.expect("look up")
        };
        let to_let_go = |store: &Store| {
            let items = store.items_to_let_go();
            let keys = items.expect("list").into_iter().map(|item| item.key);
            keys.collect::<Vec<_>>()
        };
        assert_eq!(store.open_received().expect("list").len(), 1);
        assert!(to_let_go(&store).is_empty() && !has_to_wait(&mut store));
        let id = item(&store, &board, &dispatch.key).id;
        store.let_go_of_taken_back(&[id]).expect("too early");
        assert_eq!(
            item(&store, &board, &dispatch.key).status,
            Status::InProgress
        );

        store.end_received(&dispatch.id).expect("end");
        store.end_received(&dispatch.id).expect("a second time");

        assert!(store.open_received().expect("list").is_empty());
        assert_eq!(to_let_go(&store), [&*dispatch.key]);
        assert!(has_to_wait(&mut store));
        let held = item(&store, &board, &dispatch.key);
        assert_eq!(held.pane_id.as_deref(), Some(test_dispatch::PANE));

        store.let_go_of_taken_back(&[id]).expect("let go");

        let free = item(&store, &board, &dispatch.key);
        assert_eq!((free.status, free.linked_to()), (Status::Ready, None));
        let note = event_note::TAKEN_BACK_BY.to_string();
        let expected = (
            "taken_back".to_string(),
            Some(Status::InProgress),
            Some(Status::Ready),
            note,
        );
        assert_eq!(last_event(&store, &free), expected);
        assert!(to_let_go(&store).is_empty() && !has_to_wait(&mut store));
        // Another process has done the same.
        let events = store.events_for_item(id).expect("events").len();
        store.let_go_of_taken_back(&[id]).expect("again");
        assert_eq!(store.events_for_item(id).expect("events").len(), events);
    }
}
