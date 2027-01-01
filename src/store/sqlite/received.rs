//! An item that the Main Machine of a joined board has dispatched to this computer, from the
//! message to the start of its agent, and what the Main Machine hears of that.
//!
//! It is on the computer's own board, which nobody sees while the other one is joined in its
//! place, and in the Start Queue of that board. So whatever becomes of an entry of the queue is
//! the answer to the Dispatch: the two are written in one transaction, and no process can be
//! killed in between.

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::json;

use super::agents::this_server;
use super::dispatches::{first_received, set_received_step};
use super::error::StoreError;
use super::items::query_item;
use super::joined_boards::map_joined_board;
use super::messages::{Handling, send_in_tx};
use super::start_queue::{fail, leave_start_queue, queue_received};
use super::steps::end_round;
use super::{Store, now_rfc3339};
use crate::domain::dispatch::{NOT_STARTED, ReceivedDispatch, ReceivedStep, STARTED};
use crate::domain::{
    Difficulty, Incoming, Item, JoinedBoard, MESSAGE_FORMAT, NewMessage, event_note,
};

/// The Dispatch that brought an item here, if its agent has yet to be started.
fn waiting(tx: &Transaction<'_>, item_id: i64) -> Result<Option<ReceivedDispatch>, StoreError> {
    let condition = "item_id = ?1 AND superseded_at IS NULL AND step = 'waiting'";
    first_received(tx, condition, &item_id)
}

/// Record how the start of an agent has gone, and tell the Main Machine.
pub(super) fn answer(
    tx: &Transaction<'_>,
    dispatch: &ReceivedDispatch,
    (step, kind): (ReceivedStep, &str),
    (name, text): (&str, &str),
) -> Result<(), StoreError> {
    set_received_step(tx, &dispatch.id, step)?;
    let mut payload = json!({
        "format": MESSAGE_FORMAT,
        "key": dispatch.start.key,
        "dispatch": dispatch.id,
    });
    payload[name] = json!(text);
    let message = NewMessage {
        board: &dispatch.board,
        to: &dispatch.main_machine,
        kind,
        payload,
        file: None,
    };
    send_in_tx(tx, &message)?;
    Ok(())
}

/// An agent works on the item now. The Main Machine hears of it if it waits for that.
pub(super) fn is_started(
    tx: &Transaction<'_>,
    item: &Item,
    agent_name: &str,
) -> Result<(), StoreError> {
    let Some(dispatch) = waiting(tx, item.id)? else {
        return Ok(());
    };
    let how = (ReceivedStep::Started, STARTED);
    answer(tx, &dispatch, how, ("agent_name", agent_name))
}

/// The item has left the Start Queue because of what the `note` says.
pub(super) fn is_not_started(
    tx: &Transaction<'_>,
    item_id: i64,
    note: &str,
) -> Result<(), StoreError> {
    let Some(dispatch) = waiting(tx, item_id)? else {
        return Ok(());
    };
    let how = (ReceivedStep::NotStarted, NOT_STARTED);
    answer(tx, &dispatch, how, ("reason", note))
}

/// Start none of the agents any more that the Main Machine of the joined board `board_id` still
/// waits for, because this computer leaves that board. No message can tell it that.
pub(super) fn start_nothing(conn: &Connection, board_id: i64) -> Result<(), StoreError> {
    let ids = "(SELECT id FROM item WHERE board_id = ?1)";
    conn.execute(
        &format!(
            "UPDATE queued_start SET state = 'cancelled', ended_at = ?2
             WHERE state = 'queued' AND item_id IN {ids}"
        ),
        params![board_id, now_rfc3339()],
    )?;
    conn.execute(
        &format!(
            "UPDATE received_dispatch SET step = 'not_started'
             WHERE step = 'waiting' AND superseded_at IS NULL AND item_id IN {ids}"
        ),
        [board_id],
    )?;
    Ok(())
}

/// Put what a Dispatch says about its item on the board of this computer. Whatever has become
/// of an earlier Dispatch of it, the item is Ready again. Its history stays, and so does the
/// link to an agent that has to be stopped first.
fn put_item(
    tx: &Transaction<'_>,
    board_id: i64,
    dispatch: &ReceivedDispatch,
) -> Result<i64, StoreError> {
    let start = &dispatch.start;
    let item = &start.item;
    let known = query_item(tx, board_id, &start.key)?;
    if known.is_none() {
        tx.execute(
            "INSERT INTO item (board_id, key, kind, title, status, priority, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'ready', ?5, ?6, ?6)",
            params![
                board_id,
                start.key,
                item.kind.as_str(),
                item.title,
                item.priority,
                now_rfc3339()
            ],
        )?;
    }
    let id = match &known {
        Some(known) => known.id,
        None => tx.last_insert_rowid(),
    };
    let now = now_rfc3339();
    tx.execute(
        "UPDATE item
         SET kind = ?2, title = ?3, description = ?4, acceptance = ?5, priority = ?6, points = ?7,
             labels = ?8, branch = ?9, always_worktree = 1, status = 'ready', blocked_by = NULL,
             awaiting_agent_work = 0, completed_at = NULL, archived_at = NULL, updated_at = ?10
         WHERE id = ?1",
        params![
            id,
            item.kind.as_str(),
            item.title.trim(),
            item.description,
            item.acceptance,
            item.priority,
            item.points,
            serde_json::to_string(&item.labels)?,
            start.branch,
            now,
        ],
    )?;
    end_round(tx, id)?;
    match known {
        Some(known) => tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, 'moved', ?3, 'ready', ?4)",
            params![id, now, known.status.as_str(), event_note::DISPATCHED_AGAIN],
        )?,
        None => tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, 'created', NULL, 'ready', ?3)",
            params![id, now, item.title.trim()],
        )?,
    };
    Ok(id)
}

impl Handling<'_> {
    /// What this computer has joined under this id of the Hub.
    pub fn joined_board(&self, hub_id: &str) -> Result<Option<JoinedBoard>, StoreError> {
        let joined = "SELECT * FROM joined_board WHERE hub_board_id = ?1";
        let mut stmt = self.0.prepare_cached(joined)?;
        Ok(stmt.query_row([hub_id], map_joined_board).optional()?)
    }

    /// Whether this Dispatch is on record, however far it has come.
    pub fn has_received(&self, id: &str) -> Result<bool, StoreError> {
        let known = "SELECT 1 FROM received_dispatch WHERE id = ?1";
        Ok(self.0.prepare_cached(known)?.exists([id])?)
    }

    /// Put the item of a Dispatch that was just received on the own board `board_id`, and into
    /// its Start Queue. What an earlier Dispatch has put there is not started any more.
    pub fn have_started(
        &self,
        board_id: i64,
        dispatch: &ReceivedDispatch,
    ) -> Result<(), StoreError> {
        let tx = &self.0;
        let item_id = put_item(tx, board_id, dispatch)?;
        self.set_received_item(&dispatch.id, item_id)?;
        leave_start_queue(tx, item_id)?;
        queue_received(tx, item_id, &dispatch.start.agent)
    }

    /// Say why nothing is done about a `start` message, of which nothing is kept either.
    pub fn refuse_start(&self, message: &Incoming, reason: &str) -> Result<(), StoreError> {
        let answer = NewMessage {
            board: &message.board,
            to: &message.from,
            kind: NOT_STARTED,
            payload: json!({
                "format": MESSAGE_FORMAT,
                "key": message.key(),
                "dispatch": message.id,
                "reason": reason,
            }),
            file: None,
        };
        send_in_tx(&self.0, &answer)?;
        Ok(())
    }

    /// The agent of a Dispatch cannot be started, because this computer lacks commits. The
    /// message `has` is the answer: the Main Machine dispatches the item once more, with what
    /// is missing. `turn` is the entry of the Start Queue, and `note` is for the history here.
    pub fn lacks_commits(
        &self,
        dispatch: &ReceivedDispatch,
        turn: i64,
        has: &NewMessage<'_>,
        note: &str,
    ) -> Result<(), StoreError> {
        self.set_received_step(&dispatch.id, ReceivedStep::NotStarted)?;
        send_in_tx(&self.0, has)?;
        fail(&self.0, turn, note)?;
        Ok(())
    }
}

impl Store {
    /// Take down how hard an item is that the Main Machine has dispatched to this computer. Nobody
    /// has edited it here, so its history does not mention that.
    pub fn set_received_difficulty(
        &self,
        item_id: i64,
        difficulty: Option<Difficulty>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE item SET difficulty = ?1 WHERE id = ?2",
            params![difficulty.map(Difficulty::as_str), item_id],
        )?;
        Ok(())
    }

    /// The entries of the Start Queue that an item had before the entry `id`, if a process has
    /// begun with them. It may not have noticed yet that nobody wants it to go on.
    pub fn earlier_starts(&self, item_id: i64, id: i64) -> Result<Vec<i64>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id FROM queued_start
             WHERE item_id = ?1 AND id < ?2 AND opened_at IS NOT NULL ORDER BY id",
        )?;
        let ids = stmt.query_map([item_id, id], |row| row.get(0))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    /// The Herdr sessions, by their sockets, in which a process has begun to start an agent for
    /// the item, other than the one that this process would ask. Such an agent can be there
    /// without a link: whoever started it may have been killed.
    pub fn other_sessions_of_starts(&self, item_id: i64) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT herdr_socket FROM queued_start
             WHERE item_id = ?1 AND opened_at IS NOT NULL AND herdr_socket <> ?2
             ORDER BY herdr_socket",
        )?;
        let sockets = stmt.query_map(params![item_id, this_server()], |row| row.get(0))?;
        Ok(sockets.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::Value;

    use super::*;
    use crate::domain::dispatch::StopReason;
    use crate::domain::{EventKind, ItemEvent, QueuedStart, Status, Steps};
    use crate::store::NewJoin;
    use crate::store::sqlite::rework::NewAgentLink;
    use crate::store::sqlite::test_support::*;
    use crate::test_dispatch::TestDispatch;

    const SHOP: NewJoin<'_> = NewJoin {
        hub_id: "b_1",
        slug: "shop",
        name: "Shop",
        main_machine_id: "m_mac",
        main_machine: "mac",
    };

    /// `mini`, which has joined a board of `mac`. Returns the id of its own board as well.
    fn mini() -> (Store, i64) {
        let mut store = store();
        connect_as(&mut store, "mini");
        let joined = store.join_board(None, Path::new("/code/shop"), SHOP);
        let board = joined.expect("join").board_id;
        (store, board)
    }

    /// Dispatch number `number` of S-1 arrives, as `change` has it.
    fn arrive(
        store: &mut Store,
        board: i64,
        number: usize,
        change: impl FnOnce(&mut Value),
    ) -> ReceivedDispatch {
        let dispatch = TestDispatch {
            id: format!("d-{number}"),
            ..TestDispatch::default()
        };
        let mut payload = dispatch.start();
        change(&mut payload);
        let message = Incoming {
            id: dispatch.id,
            board: dispatch.board,
            from: dispatch.main_machine,
            kind: "start".to_string(),
            sent_at: now_rfc3339(),
            payload,
            ..Incoming::default()
        };
        let arrived = store.in_one_transaction(|handling| {
            let dispatch = handling.receive_start(&message)?.expect("understood");
            handling.have_started(board, &dispatch)?;
            Ok(dispatch)
        });
        arrived.expect("handle")
    }

    fn item(store: &Store, board: i64) -> Item {
        let item = store.get_item(board, "S-1").expect("look up");
        item.expect("the item")
    }

    fn queued(store: &Store, board: i64) -> QueuedStart {
        let mut queue = store.start_queue(board).expect("the queue");
        assert_eq!(queue.len(), 1, "{queue:?}");
        queue.remove(0).1
    }

    fn step(store: &Store, board: i64) -> ReceivedStep {
        let last = store.received_dispatch(item(store, board).id);
        last.expect("look up").expect("a dispatch").step
    }

    /// `kind: payload` of every message to `mac`.
    fn answers(store: &Store) -> Vec<(String, Value)> {
        let messages = store.outgoing_messages().expect("list").into_iter();
        let answers = messages.map(|message| {
            assert_eq!((&*message.board, &*message.to), ("b_1", "m_mac"));
            let payload = serde_json::from_str(&message.payload).expect("json");
            (message.kind, payload)
        });
        answers.collect()
    }

    fn answer(kind: &str, number: usize, extra: (&str, &str)) -> (String, Value) {
        let mut payload = json!({ "format": 1, "key": "S-1", "dispatch": format!("d-{number}") });
        payload[extra.0] = json!(extra.1);
        (kind.to_string(), payload)
    }

    #[test]
    fn a_dispatch_puts_its_item_on_the_own_board_and_into_the_start_queue() {
        let (mut store, board) = mini();
        arrive(&mut store, board, 1, |start| {
            start["item"]["title"] = json!("ship it");
            start["item"]["description"] = json!("soon");
            start["item"]["points"] = json!(5);
            start["item"]["labels"] = json!(["ui"]);
        });
        let first = item(&store, board);
        assert_eq!((first.title.as_str(), first.points), ("ship it", Some(5)));
        assert_eq!(first.description.as_deref(), Some("soon"));
        assert_eq!(first.labels, ["ui"]);
        assert_eq!(first.branch.as_deref(), Some("scrum/demo/s-1"));
        assert!(first.always_worktree && first.status == Status::Ready);
        let turn = queued(&store, board);
        assert_eq!(turn.agent, "claude");
        assert!(answers(&store).is_empty(), "nothing is known yet");

        // However far it has come, a new Dispatch starts it over.
        for status in [Status::InProgress, Status::Review] {
            store.move_item(board, "S-1", status).expect("move");
            if status == Status::InProgress {
                let steps = Steps { done: 1, total: 3 };
                store
                    .report_steps(board, "S-1", steps, None)
                    .expect("report");
            }
        }
        arrive(&mut store, board, 2, |start| {
            start["item"]["title"] = json!("ship it better");
            start["branch"] = json!("scrum/demo/s-1-better");
        });
        let second = item(&store, board);
        assert_eq!(second.id, first.id);
        assert_eq!(store.steps_of_item(second.id).expect("steps"), None);
        assert_eq!(second.title, "ship it better");
        assert_eq!((second.description, second.points), (None, None));
        assert_eq!(second.branch.as_deref(), Some("scrum/demo/s-1-better"));
        assert_eq!(second.status, Status::Ready);
        assert_ne!(queued(&store, board).id, turn.id);
        let events = store.events_for_item(first.id).expect("history");
        let is_that = |event: &&ItemEvent| {
            event.kind == EventKind::Moved.as_str() && event.to_status == Some(Status::Ready)
        };
        let note = events
            .iter()
            .find(is_that)
            .and_then(|event| event.note.clone());
        assert_eq!(note.as_deref(), Some(event_note::DISPATCHED_AGAIN));
    }

    #[test]
    fn the_main_machine_hears_how_a_start_has_gone() {
        let (mut store, board) = mini();
        arrive(&mut store, board, 1, |_| {});
        let turn = queued(&store, board).id;
        assert!(store.fail_queued_start(turn, "no disk").expect("fail"));
        let failed = answer("not_started", 1, ("reason", "no disk"));
        assert_eq!(answers(&store), std::slice::from_ref(&failed));
        assert_eq!(step(&store, board), ReceivedStep::NotStarted);
        assert!(!store.fail_queued_start(turn, "again").expect("fail"));

        arrive(&mut store, board, 2, |_| {});
        let turn = queued(&store, board).id;
        assert!(store.claim_start(board, turn, None, 0).expect("claim"));
        let link = NewAgentLink {
            workspace_id: "w1",
            pane_id: "w1:p1",
            tab_id: None,
            agent_name: "dev",
            kind: "codex",
            agent_session: None,
        };
        let started = store.start_queued_item(board, "S-1", link, turn);
        assert_eq!(started.expect("start").status, Status::InProgress);
        let started = answer("started", 2, ("agent_name", "dev"));
        assert_eq!(answers(&store), [failed, started]);
        assert_eq!(step(&store, board), ReceivedStep::Started);
    }

    /// The Main Machine has dispatched the item again before it could hear of the first one.
    #[test]
    fn nothing_is_said_about_a_dispatch_that_does_not_count_any_more() {
        let (mut store, board) = mini();
        let first = arrive(&mut store, board, 1, |_| {});
        let turn = queued(&store, board).id;
        arrive(&mut store, board, 2, |_| {});
        assert!(!store.fail_queued_start(turn, "no disk").expect("fail"));
        let has = NewMessage {
            board: "b_1",
            to: "m_mac",
            kind: "has",
            payload: json!({ "format": 1, "commits": [], "dispatch": "d-1" }),
            file: None,
        };
        let told = store.in_one_transaction(|handling| {
            handling.lacks_commits(&first, turn, &has, "commits are missing")
        });
        assert!(matches!(told, Err(StoreError::DispatchOver(id)) if id == "d-1"));
        assert!(answers(&store).is_empty());

        // The second one lacks them as well. That is the only answer to it.
        let turn = queued(&store, board).id;
        let second = store.received_dispatch(item(&store, board).id);
        let second = second.expect("look up").expect("a dispatch");
        store
            .in_one_transaction(|handling| {
                handling.lacks_commits(&second, turn, &has, "commits are missing")
            })
            .expect("tell");
        assert_eq!(answers(&store), [("has".to_string(), has.payload)]);
        assert_eq!(step(&store, board), ReceivedStep::NotStarted);
        assert_eq!(store.start_queue(board).expect("the queue"), []);
    }

    #[test]
    fn an_agent_that_nobody_waits_for_is_not_started() {
        let (mut store, board) = mini();
        arrive(&mut store, board, 1, |_| {});
        let turn = queued(&store, board).id;
        let end = ReceivedStep::Ended(StopReason::TakenBack);
        store
            .in_one_transaction(|handling| handling.set_received_step("d-1", end))
            .expect("end");
        assert_eq!(store.start_queue(board).expect("the queue"), []);
        assert!(!store.claim_start(board, turn, None, 0).expect("claim"));

        arrive(&mut store, board, 2, |_| {});
        store.leave_board(board).expect("leave");
        assert_eq!(store.start_queue(board).expect("the queue"), []);
        assert_eq!(step(&store, board), ReceivedStep::NotStarted);
        assert!(answers(&store).is_empty());

        // What has come from there is no reason not to join it again.
        let joined = store.join_board(Some(board), Path::new("/code/shop"), SHOP);
        assert_eq!(joined.expect("join").board_id, board);
        assert_eq!(item(&store, board).status, Status::Ready);
    }
}
