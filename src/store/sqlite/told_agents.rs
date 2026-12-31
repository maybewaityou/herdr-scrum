//! How the agent of a dispatched item is, which only the Machine that it is on can see. That
//! Machine says what has changed, and the Main Machine has the item follow as it follows an
//! agent of its own.
//!
//! What the agent does and whether somebody has declared an Impediment are two things, and a
//! message is about one of them. An agent can still be at work after it has declared one. So the
//! Main Machine keeps for each of the two when the last message about it was written, and one
//! that was written before that has no effect.

use std::collections::HashMap;

use jiff::{SignedDuration, Timestamp};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};

use super::agents::{
    AgentStateUpdate, AgentSyncChange, Agents, find_agent_update, follow_agent, linked_items,
};
use super::checks::item_checks;
use super::dispatches::open_dispatch;
use super::error::StoreError;
use super::items::query_item;
use super::messages::{Handling, send_written_at};
use super::transitions::{apply_transition, await_linked_agent};
use super::{Store, now_rfc3339, parse_rfc3339};
use crate::domain::agent_message::{AGENT, BLOCKED, ToldStatus, UNBLOCKED};
use crate::domain::dispatch::Dispatch;
use crate::domain::{BlockedBy, EventKind, Item, MESSAGE_FORMAT, NewMessage, Outcome, Status};

/// SQL condition: the agent of this `received_dispatch` has started, and the Main Machine wants
/// to hear of it.
const HEARD: &str = "superseded_at IS NULL AND step IN ('started', 'reported')";

// ---------------------------------------------------------------------------
// On the Machine that the agent is on
// ---------------------------------------------------------------------------

/// Tell the Main Machine something about the agent of an item, unless the item was not
/// dispatched to this computer or the Main Machine does not want to hear of it any more.
///
/// `about` is what a message of this `kind` has besides the item, given when it is written.
/// Whoever has committed that has to call `live_connection::wake`.
fn tell(
    tx: &Transaction<'_>,
    item: &Item,
    kind: &str,
    about: impl FnOnce(&str) -> Value,
) -> Result<bool, StoreError> {
    let mut stmt = tx.prepare_cached(&format!(
        "SELECT id, hub_board_id, main_machine, key, told_at FROM received_dispatch
         WHERE item_id = ?1 AND {HEARD}"
    ))?;
    let received: Option<(String, String, String, String, Option<String>)> = stmt
        .query_row([item.id], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .optional()?;
    let Some((dispatch, board, main_machine, key, told_at)) = received else {
        return Ok(false);
    };
    // The other side goes by these times, so they must not go back when the clock does.
    let after_last = told_at
        .and_then(|at| {
            parse_rfc3339(&at)?
                .checked_add(SignedDuration::from_micros(1))
                .ok()
        })
        .unwrap_or_default();
    let at = Timestamp::now().max(after_last).to_string();
    let mut payload = json!({ "format": MESSAGE_FORMAT, "key": key, "dispatch": dispatch });
    if let (Some(payload), Value::Object(about)) = (payload.as_object_mut(), about(&at)) {
        payload.extend(about);
    }
    let message = NewMessage {
        board: &board,
        to: &main_machine,
        kind,
        payload,
        file: None,
    };
    send_written_at(tx, &message, &at)?;
    tx.execute(
        "UPDATE received_dispatch SET told_at = ?2 WHERE id = ?1",
        params![dispatch, at],
    )?;
    Ok(true)
}

/// Tell the Main Machine how the agent of an item is now, and remember what was said.
pub(super) fn tell_status(
    tx: &Transaction<'_>,
    item: &Item,
    status: ToldStatus,
) -> Result<bool, StoreError> {
    let status = status.as_str();
    let about = |at: &str| json!({ "status": status, "at": at });
    if !tell(tx, item, AGENT, about)? {
        return Ok(false);
    }
    tx.execute(
        &format!("UPDATE received_dispatch SET told_status = ?2 WHERE item_id = ?1 AND {HEARD}"),
        params![item.id, status],
    )?;
    Ok(true)
}

/// Tell the Main Machine that an Impediment was declared for an item, or that one is over. This
/// is called for every change of a status; `blocked_by` and `note` are those of the new one.
pub(super) fn tell_impediment(
    tx: &Transaction<'_>,
    item: &Item,
    to: Status,
    blocked_by: Option<BlockedBy>,
    note: Option<&str>,
) -> Result<(), StoreError> {
    let is_declared = |by: Option<BlockedBy>| by == Some(BlockedBy::Human);
    let kind = match to {
        Status::Blocked if is_declared(blocked_by) => BLOCKED,
        Status::InProgress if is_declared(item.blocked_by) => UNBLOCKED,
        _ => return Ok(()),
    };
    tell(tx, item, kind, |_| json!({ "reason": note }))?;
    Ok(())
}

impl Store {
    /// Tell the Main Machine how the agents of this Herdr session are that work on the items it
    /// has dispatched to this computer, as far as that has changed. Returns whether there was
    /// anything to tell. Whoever gets `true` has to call `live_connection::wake`.
    ///
    /// `updates` are the agents as Herdr lists them now. Only one process at a time may do this.
    pub fn tell_agent_states(
        &mut self,
        board_id: i64,
        updates: &[AgentStateUpdate],
    ) -> Result<bool, StoreError> {
        self.tell_states(board_id, Agents::Here(updates))
    }

    /// The same for the agents that were in the Herdr session `socket`, which is gone.
    pub fn tell_gone_session(&mut self, board_id: i64, socket: &str) -> Result<bool, StoreError> {
        self.tell_states(board_id, Agents::Gone(socket))
    }

    fn tell_states(&mut self, board_id: i64, agents: Agents<'_>) -> Result<bool, StoreError> {
        let told = told_before(&self.conn, board_id)?;
        if told.is_empty() {
            return Ok(false);
        }
        let checks = item_checks(&self.conn, board_id)?;
        let now = Timestamp::now();
        let mut news = Vec::new();
        for item in linked_items(&self.conn, board_id, agents)? {
            let Some(before) = told.get(&item.id) else {
                continue;
            };
            let agent = find_agent_update(&item, agents.listed()).map(|update| &update.status);
            let checks = checks.get(&item.id).copied().unwrap_or_default();
            let status = ToldStatus::of(&item, agent, checks, now);
            if let Some(status) = status.filter(|status| Some(*status) != *before) {
                news.push((item, status));
            }
        }
        if news.is_empty() {
            return Ok(false);
        }
        let tx = self.write_tx()?;
        let mut any = false;
        for (item, status) in news {
            any |= tell_status(&tx, &item, status)?;
        }
        tx.commit()?;
        Ok(any)
    }
}

/// What the Main Machine was told last about the agent of each item that it has dispatched to
/// this computer, by the id of the item.
///
/// Those are left out whose Rework has yet to begin, because the Main Machine takes it from any
/// news that it has. It hears how the agent is as soon as that is so.
fn told_before(
    conn: &Connection,
    board_id: i64,
) -> Result<HashMap<i64, Option<ToldStatus>>, StoreError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT r.item_id, r.told_status FROM received_dispatch r
         JOIN item i ON i.id = r.item_id
         WHERE i.board_id = ?1 AND r.rework IS NULL AND {HEARD}"
    ))?;
    let told = stmt.query_map([board_id], |row| {
        let status: Option<String> = row.get(1)?;
        Ok((row.get(0)?, status.as_deref().and_then(ToldStatus::parse)))
    })?;
    Ok(told.collect::<rusqlite::Result<_>>()?)
}

// ---------------------------------------------------------------------------
// On the Main Machine
// ---------------------------------------------------------------------------

/// Record that a message counts that was written `at`, about what the `column` is for. `false`
/// if a later one has come before.
fn is_news(
    tx: &Transaction<'_>,
    dispatch: &Dispatch,
    column: &str,
    at: Timestamp,
) -> Result<bool, StoreError> {
    let last: Option<String> = tx.query_row(
        &format!("SELECT {column} FROM dispatch WHERE id = ?1"),
        [&dispatch.id],
        |row| row.get(0),
    )?;
    if last
        .as_deref()
        .and_then(parse_rfc3339)
        .is_some_and(|last| at < last)
    {
        return Ok(false);
    }
    tx.execute(
        &format!("UPDATE dispatch SET {column} = ?2 WHERE id = ?1"),
        params![dispatch.id, at.to_string()],
    )?;
    Ok(true)
}

fn late() -> Outcome {
    Outcome::Ignored("a later message about the same has come before it".to_string())
}

fn item_of(tx: &Transaction<'_>, dispatch: &Dispatch) -> Result<Item, StoreError> {
    let (board_id, key): (i64, String) = tx.query_row(
        "SELECT board_id, key FROM item WHERE id = ?1",
        [dispatch.item_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    query_item(tx, board_id, &key)?.ok_or(StoreError::ItemNotFound(key))
}

/// Have the item follow what was said last about its agent.
fn follow_told(
    tx: &Transaction<'_>,
    dispatch: &Dispatch,
) -> Result<Option<AgentSyncChange>, StoreError> {
    let status: Option<String> = tx.query_row(
        "SELECT agent_status FROM dispatch WHERE id = ?1",
        [&dispatch.id],
        |row| row.get(0),
    )?;
    let Some(status) = status.as_deref().and_then(ToldStatus::parse) else {
        return Ok(None);
    };
    let item = item_of(tx, dispatch)?;
    let decision = status.decide(&item);
    follow_agent(
        tx,
        &item,
        status.as_str(),
        decision,
        Some(&dispatch.machine),
    )
}

/// Have an item that a human has just moved to Review follow its agent, if that is at another
/// Machine. One that is Waiting for Approval has said so, and does not repeat it.
pub(super) fn follow_there(tx: &Transaction<'_>, item: &Item) -> Result<(), StoreError> {
    if let Some(dispatch) = open_dispatch(tx, item.id)?
        && !dispatch.is_starting()
    {
        follow_told(tx, &dispatch)?;
    }
    Ok(())
}

impl Handling<'_> {
    /// The agent of a dispatched item is like this since `at`.
    pub fn agent_is(
        &self,
        dispatch: &Dispatch,
        status: ToldStatus,
        at: Timestamp,
    ) -> Result<Outcome, StoreError> {
        let tx = &self.0;
        if !is_news(tx, dispatch, "agent_status_at", at)? {
            return Ok(late());
        }
        if status == ToldStatus::Gone && self.agent_lacks_rework(dispatch)? {
            let why = "it is about the agent before the rework, which has yet to begin there";
            return Ok(Outcome::Ignored(why.to_string()));
        }
        tx.execute(
            "UPDATE dispatch SET agent_status = ?2 WHERE id = ?1",
            params![dispatch.id, status.as_str()],
        )?;
        // Until the Machine has said that the agent has started, the item stays Ready.
        if !dispatch.is_starting() {
            follow_told(tx, dispatch)?;
        }
        Ok(Outcome::Done)
    }

    /// The agent of a dispatched item has declared an Impediment, which was `at` this time. The
    /// human hears of it as if the agent were here.
    pub fn agent_is_impeded(
        &self,
        dispatch: &Dispatch,
        reason: Option<&str>,
        at: Timestamp,
    ) -> Result<Outcome, StoreError> {
        let tx = &self.0;
        if !is_news(tx, dispatch, "impediment_at", at)? {
            return Ok(late());
        }
        let item = item_of(tx, dispatch)?;
        let kind = EventKind::Blocked;
        let event_id = match (item.status, item.blocked_by) {
            (Status::InProgress | Status::Review, _)
            | (Status::Blocked, Some(BlockedBy::Agent)) => {
                let by = Some(BlockedBy::Human);
                apply_transition(tx, &item, Status::Blocked, by, kind, reason)?
            }
            // For another reason, which goes on. This one has to be dealt with as well.
            (Status::Blocked, _) => {
                tx.execute(
                    "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, ?3, ?4)",
                    params![item.id, now_rfc3339(), kind.as_str(), reason],
                )?;
                tx.last_insert_rowid()
            }
            _ => return Ok(not_at_work(&item)),
        };
        // The human is told of the Machine as well.
        tx.execute(
            "UPDATE item_event SET payload_json = json_object('machine', ?1) WHERE id = ?2",
            params![dispatch.machine, event_id],
        )?;
        Ok(Outcome::Done)
    }

    /// The Impediment of a dispatched item is over, which was `at` this time.
    pub fn agent_goes_on(
        &self,
        dispatch: &Dispatch,
        note: Option<&str>,
        at: Timestamp,
    ) -> Result<Outcome, StoreError> {
        let tx = &self.0;
        if !is_news(tx, dispatch, "impediment_at", at)? {
            return Ok(late());
        }
        let item = item_of(tx, dispatch)?;
        if item.status != Status::Blocked || item.blocked_by == Some(BlockedBy::Agent) {
            return Ok(Outcome::Ignored(format!("{} is not blocked", item.key)));
        }
        let kind = EventKind::Unblocked;
        apply_transition(tx, &item, Status::InProgress, None, kind, note)?;
        // The message does not say who has ended it. If that was the agent, it is at work, and
        // the Main Machine knows already.
        await_linked_agent(tx, &item)?;
        follow_told(tx, dispatch)?;
        Ok(Outcome::Done)
    }
}

fn not_at_work(item: &Item) -> Outcome {
    Outcome::Ignored(format!("{} is {}", item.key, item.status))
}

impl Store {
    /// What other Machines have said last about the agents of the items that are there, by the
    /// id of the item. One that has exited is not among them.
    pub fn told_agent_statuses(&self, board_id: i64) -> Result<HashMap<i64, String>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT d.item_id, d.agent_status FROM dispatch d JOIN item i ON i.id = d.item_id
             WHERE i.board_id = ?1 AND d.ended_at IS NULL
               AND d.agent_status IS NOT NULL AND d.agent_status <> 'gone'",
        )?;
        let told = stmt.query_map([board_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(told.collect::<rusqlite::Result<_>>()?)
    }

    /// Have those of the items `keys` follow their agents again that are at other Machines, after
    /// somebody here has moved them. No message will come about an agent that goes on with what
    /// it does.
    pub fn follow_told_states(
        &mut self,
        board_id: i64,
        keys: &[&str],
    ) -> Result<Vec<AgentSyncChange>, StoreError> {
        let dispatches = self.open_dispatches(board_id)?;
        if dispatches.is_empty() {
            return Ok(Vec::new());
        }
        let tx = self.write_tx()?;
        let mut changes = Vec::new();
        for key in keys {
            let item = query_item(&tx, board_id, key)?;
            if let Some(dispatch) = item.and_then(|item| dispatches.get(&item.id)) {
                changes.extend(follow_told(&tx, dispatch)?);
            }
        }
        tx.commit()?;
        Ok(changes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::dispatch::DispatchEnd;
    use crate::domain::{AgentRole, AgentStatus, Automation, Board, Outgoing};
    use crate::store::IncomingReport;
    use crate::store::sqlite::test_support::*;
    use crate::test_dispatch::{self, TestDispatch};

    fn item(store: &Store, board: &Board, key: &str) -> Item {
        let item = store.get_item(board.id, key).expect("look up");
        item.expect("the item")
    }

    /// What was told so far, without what is the same in every message.
    fn told(store: &Store, dispatch: &TestDispatch) -> Vec<(String, Value)> {
        let messages = store.outgoing_messages().expect("list").into_iter();
        let about = |message: Outgoing| {
            assert_eq!((&*message.board, &*message.to), ("b_1", "m_mac"));
            let mut payload: Value = serde_json::from_str(&message.payload).expect("json");
            let fields = payload.as_object_mut().expect("an object");
            assert_eq!(fields.remove("format"), Some(json!(1)));
            assert_eq!(fields.remove("key"), Some(json!(dispatch.key)));
            assert_eq!(fields.remove("dispatch"), Some(json!(dispatch.id)));
            if let Some(at) = fields.remove("at") {
                assert_eq!(at, message.sent_at);
            }
            (message.kind, payload)
        };
        messages.map(about).collect()
    }

    fn status(status: &str) -> (String, Value) {
        (AGENT.to_string(), json!({ "status": status }))
    }

    /// The agent as Herdr lists it.
    fn listed(status: Option<&str>) -> Vec<AgentStateUpdate> {
        let agent = status.map(|status| AgentStateUpdate {
            pane_id: Some(test_dispatch::PANE.to_string()),
            agent_name: Some(test_dispatch::AGENT.to_string()),
            status: AgentStatus::parse(status),
        });
        agent.into_iter().collect()
    }

    /// What a sync does while the agent is like this. Returns whether there was news.
    fn sync(store: &mut Store, board: &Board, status: Option<&str>) -> bool {
        let updates = listed(status);
        store.apply_agent_states(board.id, &updates).expect("sync");
        store.tell_agent_states(board.id, &updates).expect("tell")
    }

    /// The last change of every item was long enough ago for a stop to count.
    fn settle(store: &Store) {
        let age = "UPDATE item SET updated_at = '2026-12-01T00:00:00Z'";
        store.conn.execute(age, []).expect("age");
    }

    /// This computer is `mini`, where an agent works on an item from `mac`.
    fn mini() -> (Store, Board, TestDispatch) {
        let mut store = store();
        let board = board(&mut store);
        let dispatch = received_from_mac(&mut store, &board);
        settle(&store);
        (store, board, dispatch)
    }

    #[test]
    fn every_change_of_an_agent_is_told_once() {
        let (mut store, board, dispatch) = mini();
        let mut expected = Vec::new();
        for (agent, word) in [
            (Some("working"), "working"),
            (Some("blocked"), "blocked"),
            (Some("working"), "working"),
            (Some("thinking"), "unknown"),
            (Some("done"), "idle"),
            (None, "gone"),
        ] {
            settle(&store);
            assert!(sync(&mut store, &board, agent), "{word}");
            expected.push(status(word));
            assert_eq!(told(&store, &dispatch), expected);
            assert!(!sync(&mut store, &board, agent), "{word} is no news");
        }
        // Herdr calls an agent idle that has stopped, once the human has looked at it.
        sync(&mut store, &board, Some("done"));
        assert!(!sync(&mut store, &board, Some("idle")));
        assert_eq!(told(&store, &dispatch).len(), expected.len() + 1);
    }

    /// It has reported, and goes on all the same. The human is told on the Main Machine.
    #[test]
    fn an_agent_that_waits_in_review_is_told_as_well() {
        let (mut store, board, dispatch) = mini();
        let key = &dispatch.key;
        let report = store.report_completion(board.id, key, "done", Some(test_dispatch::PANE));
        report.expect("report");
        store
            .conn
            .execute("DELETE FROM outgoing_message", [])
            .unwrap();
        for (agent, column) in [
            ("blocked", Status::Blocked),
            ("working", Status::Review),
            ("blocked", Status::Blocked),
        ] {
            assert!(sync(&mut store, &board, Some(agent)));
            assert_eq!(told(&store, &dispatch).pop(), Some(status(agent)));
            let item = item(&store, &board, key);
            assert_eq!((item.status, item.column()), (Status::Review, column));
            assert!(store.undecided_waits(board.id).unwrap().is_empty());
        }
    }

    #[test]
    fn an_agent_that_has_yet_to_begin_has_not_stopped() {
        let (mut store, board, dispatch) = mini();
        let fresh = "UPDATE item SET updated_at = ?1";
        store.conn.execute(fresh, [now_rfc3339()]).expect("start");
        for agent in [Some("idle"), None] {
            assert!(!sync(&mut store, &board, agent));
        }
        settle(&store);
        assert!(sync(&mut store, &board, Some("idle")));
        assert_eq!(told(&store, &dispatch), [status("idle")]);
        assert_eq!(item(&store, &board, &dispatch.key).status, Status::Review);
    }

    /// `mac` does not know that its checks run, so it hears that the agent is at work.
    #[test]
    fn an_agent_that_waits_for_its_checks_has_not_stopped() {
        let (mut store, board, dispatch) = mini();
        assert!(sync(&mut store, &board, Some("working")));
        let pane = Some(test_dispatch::PANE);
        let round = store.request_check_by_hand(board.id, &dispatch.key, pane);
        let round = round.expect("request");
        assert!(store.begin_check(round.id).expect("begin"));
        assert!(!sync(&mut store, &board, Some("done")));
        assert!(sync(&mut store, &board, Some("blocked")));
        // Nobody has seen it work in between.
        assert!(sync(&mut store, &board, Some("idle")));
        let mut expected = ["working", "blocked", "working"].map(status).to_vec();
        assert_eq!(told(&store, &dispatch), expected);

        settle(&store);
        store.finish_check(&round, &[]).expect("finish");
        assert!(!sync(&mut store, &board, Some("idle")));
        let ended = "UPDATE item_check SET finished_at = '2026-12-01T00:00:00Z'";
        store.conn.execute(ended, []).expect("age");
        assert!(sync(&mut store, &board, Some("idle")));
        expected.push(status("idle"));
        assert_eq!(told(&store, &dispatch), expected);
    }

    #[test]
    fn an_agent_whose_herdr_session_has_ended_is_gone() {
        let (mut store, board, dispatch) = mini();
        let session = "/sessions/other/herdr.sock";
        let id = item(&store, &board, &dispatch.key).id;
        link_in_session(&store, id, Some(session));
        let elsewhere = sync(&mut store, &board, Some("working"));
        assert!(!elsewhere, "an agent here is somebody else's");
        assert!(store.tell_gone_session(board.id, session).expect("tell"));
        assert!(!store.tell_gone_session(board.id, session).expect("tell"));
        assert_eq!(told(&store, &dispatch), [status("gone")]);
    }

    /// However somebody declares it. The reason is what the human reads.
    #[test]
    fn an_impediment_is_told_with_its_reason() {
        let (mut store, board, dispatch) = mini();
        let key = &dispatch.key;
        let own = Some(test_dispatch::PANE);
        let about = |kind: &str, reason: Value| (kind.to_string(), json!({ "reason": reason }));
        // It may have to ask before it can run the command.
        sync(&mut store, &board, Some("blocked"));
        let reason = Some("which key?");
        store.block_item(board.id, key, reason, own).expect("block");
        let note = Some("found it");
        store.unblock_item(board.id, key, note, own).expect("go on");
        for to in [Status::Blocked, Status::InProgress] {
            store.move_item(board.id, key, to).expect("move");
        }
        assert_eq!(
            told(&store, &dispatch),
            [
                status("blocked"),
                about(BLOCKED, json!("which key?")),
                about(UNBLOCKED, json!("found it")),
                about(BLOCKED, Value::Null),
                about(UNBLOCKED, Value::Null),
            ]
        );
    }

    /// Those of `mini` itself, and the one from `mac` while nobody there wants to hear of it.
    #[test]
    fn nothing_is_told_about_other_items() {
        let (mut store, board, dispatch) = mini();
        let own = item_in_review(&mut store, board.id, "own").key;
        store
            .move_item(board.id, &own, Status::Blocked)
            .expect("block");
        for state in [
            "step = 'waiting'",
            "step = 'not_started'",
            "step = 'ended', stop_reason = 'taken_back'",
            "step = 'started', stop_reason = NULL, superseded_at = '2026-12-28T00:00:00Z'",
        ] {
            let set = format!("UPDATE received_dispatch SET {state}");
            store.conn.execute(&set, []).expect("set");
            assert!(!sync(&mut store, &board, Some("working")), "{state}");
            for to in [Status::Blocked, Status::InProgress] {
                store.move_item(board.id, &dispatch.key, to).expect("move");
            }
        }
        assert_eq!(told(&store, &dispatch), []);
        let again = "UPDATE received_dispatch SET step = 'reported', superseded_at = NULL";
        store.conn.execute(again, []).expect("set");
        assert!(sync(&mut store, &board, Some("working")));
    }

    /// Otherwise the Main Machine would take the agent of the earlier attempt for one that has
    /// the reason and has stopped.
    #[test]
    fn nothing_is_told_about_an_agent_that_has_yet_to_get_the_reason() {
        let (mut store, board, dispatch) = mini();
        let set = |store: &Store, rework: Option<&str>| {
            let sql = "UPDATE received_dispatch SET rework = ?1, step = 'reported'";
            store.conn.execute(sql, [rework]).expect("set");
        };
        set(&store, Some("{}"));
        for agent in [Some("idle"), Some("working"), Some("done"), None] {
            settle(&store);
            assert!(!sync(&mut store, &board, agent), "{agent:?}");
        }
        assert_eq!(told(&store, &dispatch), []);
        set(&store, None);
        assert!(sync(&mut store, &board, Some("working")));
        assert_eq!(told(&store, &dispatch), [status("working")]);
    }

    #[test]
    fn a_later_message_has_a_later_time_although_the_clock_was_set_back() {
        let (mut store, board, dispatch) = mini();
        let ahead = "UPDATE received_dispatch SET told_at = '2099-01-01T00:00:00Z'";
        store.conn.execute(ahead, []).expect("set");
        sync(&mut store, &board, Some("working"));
        store
            .block_item(board.id, &dispatch.key, None, None)
            .expect("block");
        let messages = store.outgoing_messages().expect("list").into_iter();
        let times: Vec<String> = messages.map(|message| message.sent_at).collect();
        assert_eq!(
            times,
            ["2099-01-01T00:00:00.000001Z", "2099-01-01T00:00:00.000002Z"]
        );
    }

    /// What `mini` can say, for the tests of the other side.
    #[derive(Debug, Clone, Copy)]
    enum Says {
        Agent(ToldStatus),
        Impeded(&'static str),
        GoesOn,
    }

    use Says::{Agent, GoesOn, Impeded};
    use ToldStatus::{Blocked, Gone, Idle, Unknown, Working};

    /// This computer is `mac`, and has dispatched an item to `mini`, which has started.
    fn mac() -> (Store, Board, i64, String) {
        let mut store = store();
        let board = board(&mut store);
        let key = dispatched_to_mini(&mut store, &board).key;
        let id = item(&store, &board, &key).id;
        (store, board, id, key)
    }

    /// `mini` has said this in the second `at`, and it arrives now.
    fn hear(store: &mut Store, item_id: i64, says: Says, at: i64) -> Outcome {
        let dispatch = store.open_dispatch(item_id).expect("look up");
        let dispatch = dispatch.expect("a dispatch");
        let at = Timestamp::from_second(1_800_000_000 + at).expect("a time");
        let heard = store.in_one_transaction(|handling| match says {
            Agent(status) => handling.agent_is(&dispatch, status, at),
            Impeded(reason) => handling.agent_is_impeded(&dispatch, Some(reason), at),
            GoesOn => handling.agent_goes_on(&dispatch, None, at),
        });
        heard.expect("handle")
    }

    /// The status of the item, who has blocked it, whether it waits for its agent, and how that is.
    fn state(
        store: &Store,
        board: &Board,
        key: &str,
    ) -> (Status, Option<BlockedBy>, bool, Option<String>) {
        let item = item(store, board, key);
        let mut statuses = store.told_agent_statuses(board.id).expect("statuses");
        let agent = statuses.remove(&item.id);
        (
            item.status,
            item.blocked_by,
            item.awaiting_agent_work,
            agent,
        )
    }

    #[test]
    fn an_item_follows_its_agent_at_another_machine() {
        let (mut store, board, id, key) = mac();
        assert_eq!(
            state(&store, &board, &key),
            (Status::InProgress, None, false, None)
        );
        let by_agent = Some(BlockedBy::Agent);
        let by_human = Some(BlockedBy::Human);
        for (at, (says, status, blocked_by, agent)) in [
            (Agent(Working), Status::InProgress, None, Some("working")),
            (Agent(Blocked), Status::Blocked, by_agent, Some("blocked")),
            (Agent(Unknown), Status::Blocked, by_agent, Some("unknown")),
            (Agent(Working), Status::InProgress, None, Some("working")),
            (Impeded("why?"), Status::Blocked, by_human, Some("working")),
            (Agent(Idle), Status::Blocked, by_human, Some("idle")),
            (Agent(Working), Status::Blocked, by_human, Some("working")),
            (GoesOn, Status::InProgress, None, Some("working")),
            (Agent(Gone), Status::Review, None, None),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(hear(&mut store, id, says, at as i64), Outcome::Done);
            let agent = agent.map(str::to_string);
            let expected = (status, blocked_by, false, agent);
            assert_eq!(state(&store, &board, &key), expected, "{says:?}");
        }
        let changes = store.agent_changes_after(0).expect("changes");
        let changes: Vec<_> = changes
            .iter()
            .map(|change| (change.to, &*change.agent_status, change.machine.as_deref()))
            .collect();
        assert_eq!(
            changes,
            [
                (Status::Blocked, "blocked", Some("mini")),
                (Status::InProgress, "working", Some("mini")),
                (Status::Review, "gone", Some("mini")),
            ]
        );
    }

    /// As if the agent were here, down to the notification.
    #[test]
    fn the_human_is_told_and_hears_which_machine_it_is() {
        for (says, reason) in [
            (Agent(Blocked), "its agent on mini is Waiting for Approval"),
            (
                Agent(Idle),
                "agent stopped without a Completion Report (on mini)",
            ),
            (
                Agent(Gone),
                "agent exited without a Completion Report (on mini)",
            ),
            (Impeded("which key?"), "blocked (on mini) · which key?"),
        ] {
            let (mut store, board, id, key) = mac();
            let by = Automation::default();
            hear(&mut store, id, says, 1);
            let turns = store.undecided_turns(board.id, by).expect("turns");
            let reasons: Vec<_> = turns.iter().filter_map(|turn| turn.reason(by)).collect();
            assert_eq!(reasons, [reason]);
            assert!(
                store
                    .your_turns(board.id, by)
                    .expect("turns")
                    .contains(&key)
            );
        }
    }

    #[test]
    fn once_an_item_is_taken_back_the_human_hears_of_that_machine_no_more() {
        let (mut store, board, id, key) = mac();
        let by = Automation::default();
        let reasons = |store: &Store| -> Vec<String> {
            let turns = store.undecided_turns(board.id, by).expect("turns");
            turns.iter().filter_map(|turn| turn.reason(by)).collect()
        };
        hear(&mut store, id, Impeded("which key?"), 1);
        assert_eq!(reasons(&store), ["blocked (on mini) · which key?"]);
        let keys = [key];
        store.take_back(board.id, &keys).expect("take back");
        assert_eq!(reasons(&store), [""; 0]);

        let ([key], pane) = (&keys, "w1:p1");
        store
            .start_item_link(board.id, key, "w1", pane, None, "dev")
            .expect("start here");
        store
            .block_item(board.id, key, Some("and where?"), Some(pane))
            .expect("block");
        assert_eq!(reasons(&store), ["blocked · and where?"]);
    }

    fn orders(of: &[(i64, Says)]) -> Vec<Vec<(i64, Says)>> {
        let Some((last, others)) = of.split_last() else {
            return vec![Vec::new()];
        };
        let mut orders = Vec::new();
        for order in self::orders(others) {
            for place in 0..=order.len() {
                let mut order = order.clone();
                order.insert(place, *last);
                orders.push(order);
            }
        }
        orders
    }

    #[test]
    fn whatever_order_messages_come_in_the_last_ones_count() {
        let approval = [
            (1, Agent(Working)),
            (2, Impeded("which key?")),
            (3, GoesOn),
            (4, Agent(Blocked)),
        ];
        let at_work = [
            (1, Agent(Blocked)),
            (2, Agent(Working)),
            (3, Impeded("which key?")),
            (4, GoesOn),
        ];
        let impeded = [
            (1, Impeded("which key?")),
            (2, GoesOn),
            (3, Impeded("and where?")),
            (4, Agent(Idle)),
        ];
        for messages in [approval, at_work, impeded] {
            let mut expected = None;
            for order in orders(&messages) {
                let (mut store, board, id, key) = mac();
                for (at, says) in &order {
                    hear(&mut store, id, *says, *at);
                }
                let state = state(&store, &board, &key);
                // The first is the order in which they were written.
                let expected = expected.get_or_insert_with(|| state.clone());
                assert_eq!(state, *expected, "{order:?}");
            }
        }
        let late = {
            let (mut store, _, id, _) = mac();
            hear(&mut store, id, Agent(Working), 2);
            hear(&mut store, id, Agent(Blocked), 1)
        };
        assert_eq!(late, self::late());
    }

    #[test]
    fn a_second_impediment_is_news_as_well() {
        let (mut store, board, id, key) = mac();
        store
            .block_item(board.id, &key, Some("no budget"), None)
            .expect("block");
        let by = Automation::default();
        assert!(
            store
                .undecided_turns(board.id, by)
                .expect("turns")
                .is_empty()
        );
        hear(&mut store, id, Impeded("which key?"), 1);
        let turns = store.undecided_turns(board.id, by).expect("turns");
        let reason = turns[0].reason(by);
        assert_eq!(reason.as_deref(), Some("blocked (on mini) · which key?"));
        assert_eq!(item(&store, &board, &key).status, Status::Blocked);
    }

    #[test]
    fn an_item_that_has_not_started_yet_only_shows_its_agent() {
        let (mut store, board, id, key) = mac();
        let ready = "UPDATE item SET status = 'ready'; UPDATE dispatch SET started_at = NULL;";
        store.conn.execute_batch(ready).expect("set");
        hear(&mut store, id, Agent(Working), 1);
        let working = Some("working".to_string());
        assert_eq!(
            state(&store, &board, &key),
            (Status::Ready, None, false, working)
        );
        let ignored = |outcome| matches!(outcome, Outcome::Ignored(_));
        assert!(ignored(hear(&mut store, id, Impeded("why?"), 2)));
        assert!(ignored(hear(&mut store, id, GoesOn, 3)));
    }

    /// The other Machine has nothing to say then, because nothing has changed there.
    #[test]
    fn an_item_that_a_human_moves_goes_on_with_what_is_known_of_its_agent() {
        for (known, expected) in [
            (Working, (Status::InProgress, None, false)),
            (Blocked, (Status::Blocked, Some(BlockedBy::Agent), false)),
            // It has the next message still to come.
            (Idle, (Status::InProgress, None, true)),
            (Gone, (Status::Review, None, false)),
        ] {
            let (mut store, board, id, key) = mac();
            hear(&mut store, id, Agent(known), 1);
            hear(&mut store, id, Impeded("why?"), 2);
            store
                .unblock_item(board.id, &key, None, None)
                .expect("unblock");
            store.follow_told_states(board.id, &[&key]).expect("follow");
            let (status, blocked_by, waits, _) = state(&store, &board, &key);
            assert_eq!((status, blocked_by, waits), expected, "{known:?}");
        }
    }

    /// Also a version that knows nothing of it there says how its agent is, whatever the status
    /// of the item.
    #[test]
    fn an_item_in_review_is_in_blocked_while_its_agent_waits_elsewhere() {
        let (mut store, board, id, key) = mac();
        hear(&mut store, id, Agent(Working), 1);
        store.move_item(board.id, &key, Status::Review).unwrap();
        for (at, (says, column)) in [
            (Agent(Blocked), Status::Blocked),
            (Agent(Unknown), Status::Blocked),
            (Agent(Working), Status::Review),
            (Agent(Blocked), Status::Blocked),
            (Agent(Idle), Status::Review),
            (Agent(Blocked), Status::Blocked),
            (Agent(Gone), Status::Review),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(hear(&mut store, id, says, at as i64 + 2), Outcome::Done);
            let item = item(&store, &board, &key);
            assert_eq!(item.column(), column, "{says:?}");
            assert_eq!(item.status, Status::Review, "{says:?}");
            if let Some(wait) = item.agent_wait() {
                assert_eq!(wait.role, AgentRole::Developer);
                assert_eq!(wait.machine.as_deref(), Some("mini"));
            }
        }
        let changes = store.agent_changes_after(0).expect("changes");
        assert_eq!(changes.len(), 6, "{changes:?}");
        assert!(changes.iter().all(|change| {
            change.machine.as_deref() == Some("mini")
                && change.waiting == Some(AgentRole::Developer)
        }));

        // An Impediment that the agent declares is about something else, and lasts.
        hear(&mut store, id, Agent(Blocked), 20);
        hear(&mut store, id, Impeded("why?"), 21);
        hear(&mut store, id, Agent(Working), 22);
        let item = item(&store, &board, &key);
        assert_eq!((item.status, item.agent_wait()), (Status::Blocked, None));
        assert_eq!(item.blocked_by, Some(BlockedBy::Human));
    }

    #[test]
    fn an_agent_does_not_wait_any_more_once_its_dispatch_is_over() {
        let (mut store, board, id, key) = mac();
        store.move_item(board.id, &key, Status::Review).unwrap();
        hear(&mut store, id, Agent(Blocked), 1);
        assert_eq!(item(&store, &board, &key).column(), Status::Blocked);
        let dispatch = store.open_dispatch(id).unwrap().expect("a dispatch");
        let ended = store.in_one_transaction(|handling| {
            handling.end_dispatch(&dispatch.id, &DispatchEnd::Withdrawn)
        });
        ended.expect("end it");
        assert_eq!(item(&store, &board, &key).column(), Status::Review);
    }

    /// The report has come before the message that the agent goes on.
    #[test]
    fn an_agent_elsewhere_that_reports_does_not_wait() {
        let (mut store, board, id, key) = mac();
        for is_in_review in [false, true] {
            if is_in_review {
                hear(&mut store, id, Agent(Working), 3);
            }
            hear(&mut store, id, Agent(Blocked), 4);
            assert_eq!(item(&store, &board, &key).column(), Status::Blocked);
            let dispatch = store.open_dispatch(id).unwrap().expect("a dispatch");
            let message = format!("report {is_in_review}");
            let report = IncomingReport {
                message: &message,
                dispatch: &dispatch.id,
                report: "it works".into(),
                checks: &[],
            };
            let reported = store.report_incoming(board.id, &key, report);
            assert_eq!(reported.expect("report").column(), Status::Review);
        }
    }

    #[test]
    fn a_dispatch_that_is_over_says_nothing_about_the_agent() {
        let (mut store, board, id, key) = mac();
        hear(&mut store, id, Agent(Working), 1);
        store
            .move_item(board.id, &key, Status::Cancelled)
            .expect("cancel");
        assert_eq!(store.told_agent_statuses(board.id).expect("read").len(), 0);
    }

    /// The other computers show the board from a copy.
    #[test]
    fn a_copy_of_the_board_has_how_the_agents_elsewhere_are() {
        let mut store = store();
        let board = board(&mut store);
        let dispatch = dispatched_to_mini(&mut store, &board);
        let id = item(&store, &board, &dispatch.key).id;
        let there = store.open_dispatch(id).expect("read").expect("a dispatch");
        let now = Timestamp::now();
        let handled = store
            .in_one_transaction(|handling| handling.agent_is(&there, ToldStatus::Working, now));
        handled.expect("handle");
        let copy = store.copy_of_board(board.id).expect("copy");
        let copy = Store::open_copy(&copy.database).expect("open");
        let statuses = copy.told_agent_statuses(board.id).expect("read");
        assert_eq!(statuses, HashMap::from([(id, "working".to_string())]));
    }
}
