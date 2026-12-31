//! What the Main Machine keeps track of between dispatching an item and the start of its agent
//! at the other Machine. The item stays Ready for that long.
//!
//! Each step is one transaction, together with the message that it follows from. So wherever a
//! process is interrupted, an item is either Ready without a Dispatch, or [`Starting`], which
//! the next step finds.

use jiff::Timestamp;
use rusqlite::{Connection, Row, Transaction, params};

use super::dispatches::{map_dispatch, open_dispatch};
use super::error::StoreError;
use super::items::{ITEM_COLUMNS, map_item, mark_always_worktree};
use super::messages::{Handling, time};
use super::told_agents::begin_round;
use super::transitions::apply_transition;
use super::{Store, clean_text, now_rfc3339};
use crate::domain::dispatch::{Dispatch, DispatchEnd, StartPayload};
use crate::domain::{EventKind, Item, Message, Status, event_note, short_commit};

/// A Dispatch whose agent has not started yet, as far as this computer knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Starting {
    pub dispatch: Dispatch,
    pub board_id: i64,
    pub key: String,
    /// The kind of the agent that was asked for.
    pub agent: Option<String>,
    /// When the Hub got the `start` message. `None` if it does not have it yet.
    pub sent_at: Option<Timestamp>,
    /// Whether that waits for a file which has to go before it.
    pub has_file_to_send: bool,
    /// Why the Hub will never take the message.
    pub refused: Option<String>,
    /// The Machine has answered that it cannot use the Bundle, because it lacks commits.
    pub lacks_commits: bool,
    /// The item was dispatched for the same reason before.
    pub is_second_attempt: bool,
}

fn map_starting(row: &Row<'_>) -> rusqlite::Result<Starting> {
    Ok(Starting {
        dispatch: map_dispatch(row)?,
        board_id: row.get("board_id")?,
        key: row.get("key")?,
        agent: row.get("agent")?,
        sent_at: time(row, "sent_at")?,
        has_file_to_send: row.get("has_file")?,
        refused: row.get("refusal")?,
        lacks_commits: row.get("lacks_commits")?,
        is_second_attempt: row.get("is_second")?,
    })
}

/// The Hub has a message, which may be what a Dispatch begins with.
pub(super) fn dispatch_is_sent(tx: &Transaction<'_>, message_id: &str) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE dispatch SET sent_at = COALESCE(sent_at, ?2) WHERE id = ?1",
        params![message_id, now_rfc3339()],
    )?;
    Ok(())
}

/// Refuse to move an item while its agent is being started at another Machine.
pub(super) fn guard_not_starting_elsewhere(
    conn: &Connection,
    item: &Item,
) -> Result<(), StoreError> {
    match open_dispatch(conn, item.id)? {
        Some(open) if open.is_starting() => Err(StoreError::Dispatched {
            key: item.key.clone(),
            machine: open.machine,
        }),
        _ => Ok(()),
    }
}

fn record(
    tx: &Transaction<'_>,
    item_id: i64,
    kind: EventKind,
    note: &Message,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
         SELECT id, ?2, ?3, status, status, ?4 FROM item WHERE id = ?1",
        params![
            item_id,
            now_rfc3339(),
            kind.as_str(),
            clean_text(Some(&note.to_string()))
        ],
    )?;
    Ok(())
}

fn item_of(tx: &Transaction<'_>, dispatch: &Dispatch) -> Result<Item, StoreError> {
    let select = format!("SELECT {ITEM_COLUMNS} FROM item WHERE id = ?1");
    Ok(tx.query_row(&select, [dispatch.item_id], map_item)?)
}

impl Handling<'_> {
    /// Have the history say that a human has just dispatched an item, with what Earlier Work, and
    /// remember the kind of the agent that they want.
    pub fn record_dispatch(
        &self,
        dispatch: &Dispatch,
        start: &StartPayload,
    ) -> Result<(), StoreError> {
        self.set_agent(dispatch, &start.agent)?;
        let machine = dispatch.machine.clone();
        let base = dispatch.base.branch.clone();
        let commit = short_commit(&dispatch.base.commit).to_string();
        let note = match &start.continues {
            None => Message::new(event_note::DISPATCHED, [machine, base, commit]),
            Some(work) => {
                let template = match work.changes {
                    Some(_) => event_note::DISPATCHED_WITH_CHANGES,
                    None => event_note::DISPATCHED_WITH_WORK,
                };
                let tip = short_commit(&work.commit).to_string();
                Message::new(template, [machine, base, commit, tip])
            }
        };
        record(&self.0, dispatch.item_id, EventKind::Dispatched, &note)
    }

    /// The same for the second attempt, which nobody had to ask for.
    pub fn record_dispatch_again(
        &self,
        dispatch: &Dispatch,
        agent: &str,
    ) -> Result<(), StoreError> {
        self.set_agent(dispatch, agent)?;
        let note = Message::new(event_note::DISPATCHED_ONCE_MORE, [dispatch.machine.clone()]);
        record(&self.0, dispatch.item_id, EventKind::Dispatched, &note)
    }

    fn set_agent(&self, dispatch: &Dispatch, agent: &str) -> Result<(), StoreError> {
        let set = "UPDATE dispatch SET agent = ?2 WHERE id = ?1";
        self.0.execute(set, params![dispatch.id, agent])?;
        Ok(())
    }

    /// `agent` is at work at the other Machine: the item is In Progress from now on. The same
    /// message a second time changes nothing.
    ///
    /// If the item has left Ready meanwhile, only the Dispatch knows of it.
    pub fn agent_has_started(&self, dispatch: &Dispatch, agent: &str) -> Result<(), StoreError> {
        self.dispatch_started(&dispatch.id)?;
        begin_round(&self.0, dispatch, false)?;
        let item = item_of(&self.0, dispatch)?;
        if !dispatch.is_starting() || item.status != Status::Ready {
            return Ok(());
        }
        let values = [agent.to_string(), dispatch.machine.clone()];
        let note = Message::new(event_note::STARTED_ON, values).to_string();
        let (to, kind) = (Status::InProgress, EventKind::Started);
        apply_transition(&self.0, &item, to, None, kind, Some(&note))?;
        self.0.execute(
            "UPDATE item SET agent_name = ?2 WHERE id = ?1",
            params![item.id, clean_text(Some(agent))],
        )?;
        Ok(())
    }

    /// No agent starts because of this Dispatch, which `note` says why. The item stays Ready
    /// and assigned, and it is up to the human what happens next.
    pub fn dispatch_has_failed(
        &self,
        dispatch: &Dispatch,
        end: &DispatchEnd,
        note: &Message,
    ) -> Result<(), StoreError> {
        self.end_dispatch(&dispatch.id, end)?;
        let kind = EventKind::DispatchFailed;
        record(&self.0, dispatch.item_id, kind, note)?;
        // Nobody has worked on it in a worktree, so where it is started next decides about that
        // again.
        let reported = "SELECT 1 FROM dispatch WHERE item_id = ?1 AND reported_at IS NOT NULL";
        if !self.0.prepare(reported)?.exists([dispatch.item_id])? {
            let item = item_of(&self.0, dispatch)?;
            mark_always_worktree(&self.0, item.board_id, &item.key, false)?;
        }
        Ok(())
    }

    /// The Machine cannot use the Bundle of a Dispatch. What it has instead was recorded with
    /// [`Self::record_commits`].
    pub fn commits_are_missing(&self, dispatch: &Dispatch) -> Result<(), StoreError> {
        self.0.execute(
            "UPDATE dispatch SET lacks_commits = 1 WHERE id = ?1 AND ended_at IS NULL",
            [&dispatch.id],
        )?;
        Ok(())
    }
}

impl Store {
    /// The Dispatches of all boards whose agent has not started yet, in the order in which they
    /// were made.
    pub fn starting_dispatches(&self) -> Result<Vec<Starting>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT d.*, i.board_id, i.key,
                    m.file IS NOT NULL AND NOT m.refused AS has_file,
                    CASE WHEN m.refused THEN m.problem END AS refusal,
                    COALESCE((SELECT before.outcome = 'replaced' FROM dispatch before
                              WHERE before.item_id = d.item_id AND before.seq < d.seq
                              ORDER BY before.seq DESC LIMIT 1), 0) AS is_second
             FROM dispatch d
             JOIN item i ON i.id = d.item_id
             LEFT JOIN outgoing_message m ON m.id = d.id
             WHERE d.ended_at IS NULL AND d.started_at IS NULL
             ORDER BY d.seq",
        )?;
        let starting = stmt.query_map([], map_starting)?;
        Ok(starting.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::Board;
    use crate::domain::dispatch::{NewDispatch, StartPayload, StopReason};
    use crate::store::sqlite::test_support::*;
    use crate::test_dispatch::{AGENT, TestDispatch};

    /// The Main Machine of a Shared Board with one item, which is Ready.
    fn main_machine() -> (Store, Board) {
        let mut store = store();
        let board = board(&mut store);
        connect_as(&mut store, "mac");
        store.share_board(board.id, "b_1").expect("share");
        ready_item(&mut store, board.id);
        (store, board)
    }

    /// Dispatch the item to `mini`, instead of the Dispatch `replaces` if there is one.
    fn dispatch(store: &mut Store, board: &Board, replaces: Option<&str>) -> Dispatch {
        let start: StartPayload =
            serde_json::from_value(TestDispatch::default().start()).expect("a start");
        let new = NewDispatch {
            board_id: board.id,
            machine: "mini",
            start: &start,
            file: None,
            replaces,
            turn: None,
        };
        let dispatched = store.in_one_transaction(|handling| {
            let dispatched = handling.dispatch(new)?;
            handling.record_dispatch(&dispatched, &start)?;
            Ok(dispatched)
        });
        dispatched.expect("dispatch")
    }

    fn fail(store: &mut Store, dispatch: &Dispatch) -> Result<(), StoreError> {
        let note = Message::new(event_note::NOT_PICKED_UP, ["mini".to_string()]);
        store.in_one_transaction(|handling| {
            handling.dispatch_has_failed(dispatch, &DispatchEnd::Withdrawn, &note)
        })
    }

    fn item(store: &Store, board: &Board) -> Item {
        let item = store.get_item(board.id, "S-1").expect("look up");
        item.expect("the item")
    }

    fn events(store: &Store, board: &Board, kind: EventKind) -> usize {
        let events = store
            .events_for_item(item(store, board).id)
            .expect("history");
        events.iter().filter(|event| event.is(kind)).count()
    }

    #[test]
    fn only_work_that_was_done_there_needs_a_worktree_after_a_failure() {
        let (mut store, board) = main_machine();
        let first = dispatch(&mut store, &board, None);
        assert!(item(&store, &board).always_worktree);
        fail(&mut store, &first).expect("fail");
        assert!(!item(&store, &board).always_worktree);
        assert!(fail(&mut store, &first).is_err(), "it is over already");
        assert_eq!(events(&store, &board, EventKind::DispatchFailed), 1);

        // An agent has worked on this one, and its commits are on the branch of the item.
        let second = dispatch(&mut store, &board, None);
        let reported = store.in_one_transaction(|handling| {
            handling.agent_has_started(&second, AGENT)?;
            handling.dispatch_reported(&second.id)?;
            handling.end_dispatch(&second.id, &DispatchEnd::Stopped(StopReason::TakenBack))
        });
        reported.expect("report");
        for status in [Status::Review, Status::InProgress, Status::Ready] {
            store.move_item(board.id, "S-1", status).expect("move");
        }
        let third = dispatch(&mut store, &board, None);
        fail(&mut store, &third).expect("fail");
        assert!(item(&store, &board).always_worktree);
    }

    #[test]
    fn an_agent_starts_once_and_not_for_an_item_that_has_left_ready() {
        let (mut store, board) = main_machine();
        let sent = dispatch(&mut store, &board, None);
        let start = |store: &mut Store, dispatch: &Dispatch| {
            store.in_one_transaction(|handling| handling.agent_has_started(dispatch, AGENT))
        };
        start(&mut store, &sent).expect("start");
        assert_eq!(item(&store, &board).status, Status::InProgress);
        assert!(store.starting_dispatches().expect("look up").is_empty());
        store
            .move_item(board.id, "S-1", Status::Blocked)
            .expect("move");
        // The Hub may deliver it once more.
        let again = store.open_dispatch(sent.item_id).expect("look up");
        start(&mut store, &again.expect("it goes on")).expect("nothing to do");
        assert_eq!(item(&store, &board).status, Status::Blocked);
        assert_eq!(events(&store, &board, EventKind::Started), 1);
    }

    #[test]
    fn a_dispatch_says_what_it_waits_for() {
        let (mut store, board) = main_machine();
        let first = dispatch(&mut store, &board, None);
        let starting = |store: &Store| store.starting_dispatches().expect("look up").remove(0);
        let waits = starting(&store);
        assert_eq!((&*waits.key, waits.board_id), ("S-1", board.id));
        assert_eq!(waits.agent.as_deref(), Some("claude"));
        assert!(waits.sent_at.is_none() && !waits.lacks_commits && !waits.is_second_attempt);

        store.message_is_sent(&first.id).expect("sent");
        assert!(starting(&store).sent_at.is_some());
        store
            .in_one_transaction(|handling| handling.commits_are_missing(&first))
            .expect("record");
        assert!(starting(&store).lacks_commits);
        dispatch(&mut store, &board, Some(&first.id));
        let second = starting(&store);
        assert!(second.is_second_attempt && !second.lacks_commits && second.sent_at.is_none());

        // What a human does after that is a new beginning.
        fail(&mut store, &second.dispatch).expect("fail");
        dispatch(&mut store, &board, None);
        assert!(!starting(&store).is_second_attempt);
    }
}
