//! How the agent of a dispatched item is, which only the Machine that it is on can see. That
//! Machine says what has changed, and the Main Machine has the item follow as it follows an
//! agent of its own.
//!
//! What the agent does and whether somebody has declared an Impediment are two things, and a
//! message is about one of them. An agent can still be at work after it has declared one. So the
//! Main Machine keeps for each of the two when the last message about it was written, and one
//! that was written before that has no effect.
//!
//! What an agent does comes with its Steps and with the checks of its item. These change more
//! often and move nothing, so a change of them alone is told a while after the last message at the
//! earliest. Until then nothing is written: what counts is how it is at that time.

use std::collections::HashMap;

use jiff::{SignedDuration, Timestamp};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};

use super::agent_tests::developer_tests;
use super::agents::{
    AgentStateUpdate, AgentSyncChange, Agents, find_agent_update, follow_agent, linked_items,
};
use super::dispatches::{check, open_dispatch};
use super::error::StoreError;
use super::items::query_item;
use super::messages::{Handling, send_written_at, time};
use super::steps::{forget_steps, put_steps, steps_of};
use super::transitions::{apply_transition, await_linked_agent};
use super::{Store, now_rfc3339, parse_rfc3339};
use crate::domain::agent_message::{
    AGENT, BLOCKED, TOLD_AGAIN_AFTER, ToldAgent, ToldStatus, UNBLOCKED,
};
use crate::domain::dispatch::Dispatch;
use crate::domain::{
    BlockedBy, EventKind, EventPayload, Item, MESSAGE_FORMAT, MachinePayload, NewMessage,
    OpenCheck, Outcome, Status,
};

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
/// Returns the ids of the Dispatch and of the message. Whoever has committed that has to call
/// `live_connection::wake`.
fn tell(
    tx: &Transaction<'_>,
    item_id: i64,
    kind: &str,
    about: impl FnOnce(&str) -> Value,
) -> Result<Option<(String, String)>, StoreError> {
    let mut stmt = tx.prepare_cached(&format!(
        "SELECT id, hub_board_id, main_machine, key, told_at FROM received_dispatch
         WHERE item_id = ?1 AND {HEARD}"
    ))?;
    let received: Option<(String, String, String, String, Option<String>)> = stmt
        .query_row([item_id], |row| {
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
        return Ok(None);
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
    let id = send_written_at(tx, &message, &at)?;
    tx.execute(
        "UPDATE received_dispatch SET told_at = ?2 WHERE id = ?1",
        params![dispatch, at],
    )?;
    Ok(Some((dispatch, id)))
}

/// Why a message about an agent is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Because {
    /// The Main Machine must not miss what the agent does.
    Status,
    /// Only the Steps or the checks have changed.
    Progress,
}

/// Tell the Main Machine all about the agent of an item, and remember what was said.
fn tell_agent(
    tx: &Transaction<'_>,
    item_id: i64,
    agent: &ToldAgent,
    because: Because,
) -> Result<bool, StoreError> {
    let Some((dispatch, message)) = tell(tx, item_id, AGENT, |at| agent.write(at))? else {
        return Ok(false);
    };
    // The last one, whose place this takes.
    withdraw_replaceable(tx, &dispatch)?;
    tx.execute(
        "UPDATE received_dispatch
         SET told_status = ?2, told_steps = ?3, told_check = ?4, told_agent_at = ?5,
             replaceable_message = ?6
         WHERE id = ?1",
        params![
            dispatch,
            agent.status.as_str(),
            agent.steps.map(|steps| steps.to_string()),
            agent
                .check
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
            Timestamp::now().to_string(),
            (because == Because::Progress).then_some(message),
        ],
    )?;
    Ok(true)
}

/// Do not send the last message about the agent of this Dispatch if that only told of its Steps or
/// checks and the Hub does not have it yet: the next one says more, or nobody wants to hear of them
/// any more. Otherwise there would be more and more of them while the Hub cannot be reached.
pub(super) fn withdraw_replaceable(tx: &Transaction<'_>, dispatch: &str) -> Result<(), StoreError> {
    tx.execute(
        "DELETE FROM outgoing_message WHERE NOT refused
           AND id = (SELECT replaceable_message FROM received_dispatch WHERE id = ?1)",
        [dispatch],
    )?;
    Ok(())
}

/// The agent that has done the work before goes on with it because of a Rework. The Main Machine
/// hears of it even if nothing else has changed, because until then it takes it that nobody has the
/// reason. What the agent has reported since then follows later: without any Steps in this
/// message, the Main Machine could not tell them from those of the round before.
pub(super) fn tell_new_round(tx: &Transaction<'_>, item: &Item) -> Result<(), StoreError> {
    let agent = ToldAgent::from(ToldStatus::Unknown);
    tell_agent(tx, item.id, &agent, Because::Status)?;
    Ok(())
}

/// Another agent begins a round of work, which the Main Machine hears in another message.
pub(super) fn forget_told(tx: &Transaction<'_>, dispatch: &str) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE received_dispatch SET told_status = NULL, told_steps = NULL, told_check = NULL
         WHERE id = ?1",
        [dispatch],
    )?;
    Ok(())
}

/// Tell the Main Machine at once what is still unsaid about the Steps and the checks of an item,
/// of which these are under way: a message follows that it must not come after.
pub(super) fn tell_rest(
    tx: &Transaction<'_>,
    item_id: i64,
    check: Option<OpenCheck>,
) -> Result<(), StoreError> {
    let checks = check.map(|check| (item_id, check)).into_iter().collect();
    for unsaid in unsaid(tx, &checks)? {
        if unsaid.item_id == item_id {
            tell_agent(tx, item_id, &unsaid.agent, Because::Progress)?;
        }
    }
    // Nothing takes the place of the last one, or it would come after the other message as well.
    let keep = format!(
        "UPDATE received_dispatch SET replaceable_message = NULL WHERE item_id = ?1 AND {HEARD}"
    );
    tx.execute(&keep, [item_id])?;
    Ok(())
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
    tell(tx, item.id, kind, |_| json!({ "reason": note }))?;
    Ok(())
}

impl Store {
    /// Tell the Main Machine how the agents of this Herdr session are that work on the items it
    /// has dispatched to this computer, as far as that has changed. Returns whether there was
    /// anything to tell. Whoever gets `true` has to call `live_connection::wake`.
    ///
    /// `updates` are the agents as Herdr lists them now, and `open_checks` the checks that are under
    /// way, by the id of the item. Only one process at a time may do this.
    pub fn tell_agent_states(
        &mut self,
        board_id: i64,
        updates: &[AgentStateUpdate],
        open_checks: &HashMap<i64, OpenCheck>,
        limit: SignedDuration,
    ) -> Result<bool, StoreError> {
        self.tell_states(board_id, Agents::Here(updates), open_checks, limit)
    }

    /// The same for the agents that were in the Herdr session `socket`, which is gone.
    pub fn tell_gone_session(
        &mut self,
        board_id: i64,
        socket: &str,
        limit: SignedDuration,
    ) -> Result<bool, StoreError> {
        self.tell_states(board_id, Agents::Gone(socket), &HashMap::new(), limit)
    }

    fn tell_states(
        &mut self,
        board_id: i64,
        agents: Agents<'_>,
        open_checks: &HashMap<i64, OpenCheck>,
        limit: SignedDuration,
    ) -> Result<bool, StoreError> {
        let told = told_before(&self.conn, board_id)?;
        if told.is_empty() {
            return Ok(false);
        }
        let now = Timestamp::now();
        let checks = developer_tests(&self.conn, board_id, now, limit)?;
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
        // A Rework may have come since, or somebody has told the same with the Steps.
        let told = told_before(&tx, board_id)?;
        let mut any = false;
        for (item, status) in news {
            if told.get(&item.id).is_some_and(|told| *told != Some(status)) {
                let check = open_checks.get(&item.id).copied();
                let agent = ToldAgent::with(status, steps_of(&tx, item.id)?, check);
                any |= tell_agent(&tx, item.id, &agent, Because::Status)?;
            }
        }
        tx.commit()?;
        Ok(any)
    }

    /// The items of which a Main Machine wants to hear how their agents are.
    pub fn heard_items(&self) -> Result<Vec<i64>, StoreError> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT item_id FROM received_dispatch WHERE item_id IS NOT NULL AND {HEARD}"
        ))?;
        let items = stmt.query_map([], |row| row.get(0))?;
        Ok(items.collect::<rusqlite::Result<_>>()?)
    }

    /// Tell the Main Machines how far the agents here have come and which checks are under way, of
    /// which `open_checks` has those of all [`Self::heard_items`]. Returns how long the rest has to
    /// wait, for which it was too early after the last message. Whoever calls this sends messages
    /// afterwards.
    pub fn tell_progress_of_agents(
        &mut self,
        open_checks: &HashMap<i64, OpenCheck>,
    ) -> Result<Option<SignedDuration>, StoreError> {
        let now = Timestamp::now();
        let waits = |unsaid: Vec<Unsaid>| unsaid.into_iter().map(|it| it.wait(now)).min();
        let earliest = waits(unsaid(&self.conn, open_checks)?);
        if earliest.is_none_or(|wait| wait.is_positive()) {
            return Ok(earliest);
        }
        let tx = self.write_tx()?;
        for unsaid in unsaid(&tx, open_checks)? {
            if !unsaid.wait(now).is_positive() {
                tell_agent(&tx, unsaid.item_id, &unsaid.agent, Because::Progress)?;
            }
        }
        let rest = waits(unsaid(&tx, open_checks)?);
        tx.commit()?;
        Ok(rest)
    }
}

/// What a Main Machine does not know yet about the Steps or the checks of an item.
struct Unsaid {
    item_id: i64,
    /// All there is to say, with the status that it was told last.
    agent: ToldAgent,
    /// When it last heard of the agent, by the clock of this computer.
    told_at: Option<Timestamp>,
}

impl Unsaid {
    /// How long this has to wait, which is not positive if the time has come.
    fn wait(&self, now: Timestamp) -> SignedDuration {
        let since = self.told_at.map(|at| now.duration_since(at));
        // If the clock was set back, nobody knows how long ago it was.
        let since = since.filter(|since| !since.is_negative());
        since.map_or(SignedDuration::ZERO, |since| TOLD_AGAIN_AFTER - since)
    }
}

/// Everything of that kind. `open_checks` are those that are under way, by the id of the item.
///
/// As in [`told_before`], nothing is said about a Rework that has yet to begin. If the last message
/// was that an agent has stopped or exited, the rest comes with the next news of it.
fn unsaid(
    conn: &Connection,
    open_checks: &HashMap<i64, OpenCheck>,
) -> Result<Vec<Unsaid>, StoreError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT item_id, told_status, told_steps, told_check, told_agent_at FROM received_dispatch
         WHERE item_id IS NOT NULL AND rework IS NULL AND {HEARD} ORDER BY seq"
    ))?;
    let mut rows = stmt.query([])?;
    let mut unsaid = Vec::new();
    while let Some(row) = rows.next()? {
        let item_id = row.get("item_id")?;
        let status: Option<String> = row.get("told_status")?;
        let status = status.as_deref().and_then(ToldStatus::parse);
        let steps: Option<String> = row.get("told_steps")?;
        let told = ToldAgent {
            // Whoever reports Steps or has checks run is at work.
            status: status.unwrap_or(ToldStatus::Working),
            steps: steps.and_then(|steps| steps.parse().ok()),
            check: check(row, "told_check")?,
        };
        let agent = ToldAgent {
            steps: steps_of(conn, item_id)?,
            check: open_checks.get(&item_id).copied(),
            ..told
        };
        if agent != told && !agent.status.is_over() {
            unsaid.push(Unsaid {
                item_id,
                agent,
                told_at: time(row, "told_agent_at")?,
            });
        }
    }
    Ok(unsaid)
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

/// Take over the Steps of an agent and the checks of its item. Those of the round before a Rework
/// still come after that was sent, and only Steps can be from there: what a Machine says when its
/// agent goes on is without any.
fn put_progress(
    tx: &Transaction<'_>,
    dispatch: &Dispatch,
    agent: &ToldAgent,
) -> Result<(), StoreError> {
    let awaits = "SELECT awaits_new_round FROM dispatch WHERE id = ?1";
    let awaits: bool = tx.query_row(awaits, [&dispatch.id], |row| row.get(0))?;
    match agent.steps {
        Some(_) if awaits => return Ok(()),
        Some(steps) => put_steps(tx, dispatch.item_id, steps)?,
        None => forget_steps(tx, dispatch.item_id)?,
    }
    let check = agent.check.as_ref().map(serde_json::to_string);
    tx.execute(
        "UPDATE dispatch SET agent_check = ?2, awaits_new_round = 0 WHERE id = ?1",
        params![dispatch.id, check.transpose()?],
    )?;
    Ok(())
}

/// A round of work on a dispatched item begins, which has no Steps and no checks yet. With
/// `is_only_sent`, it is a Rework of which the Machine has not said yet that its agent has it.
pub(super) fn begin_round(
    tx: &Transaction<'_>,
    dispatch: &Dispatch,
    is_only_sent: bool,
) -> Result<(), StoreError> {
    forget_steps(tx, dispatch.item_id)?;
    tx.execute(
        "UPDATE dispatch SET agent_check = NULL, awaits_new_round = ?2 WHERE id = ?1",
        params![dispatch.id, is_only_sent],
    )?;
    Ok(())
}

impl Handling<'_> {
    /// The agent of a dispatched item is like this since `at`.
    pub fn agent_is(
        &self,
        dispatch: &Dispatch,
        agent: impl Into<ToldAgent>,
        at: Timestamp,
    ) -> Result<Outcome, StoreError> {
        let agent = agent.into();
        let status = agent.status;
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
        // Neither moves the item, and its history does not have them.
        put_progress(tx, dispatch, &agent)?;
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
            "UPDATE item_event SET payload_json = ?1 WHERE id = ?2",
            params![
                EventPayload::Machine(MachinePayload {
                    machine: dispatch.machine.clone(),
                })
                .to_json_for(EventKind::Blocked),
                event_id
            ],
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

    use crate::domain::dispatch::{DispatchEnd, ReceivedStep, StopReason};
    use crate::domain::{AgentRole, AgentStatus, Automation, Board, Incoming, Outgoing, Steps};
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
        let told = store.tell_agent_states(
            board.id,
            &updates,
            &HashMap::new(),
            crate::domain::DEFAULT_TEST_LIMIT,
        );
        told.expect("tell")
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

    /// The Main Machine does not know of the test, so it takes the agent at its word.
    #[test]
    fn an_agent_that_waits_for_its_own_test_is_told_to_be_at_work() {
        let (mut store, board, dispatch) = mini();
        let test = store.new_item_test(board.id, &dispatch.key).expect("ask");
        let test = test.expect("a test");
        store.begin_agent_test(test).expect("begin");
        assert!(sync(&mut store, &board, Some("idle")));
        assert_eq!(told(&store, &dispatch), [status("working")]);
        store.end_agent_test(test).expect("end");
        assert!(!sync(&mut store, &board, Some("idle")), "it may go on");

        let ended = "UPDATE finalizer_test SET ended_at = '2026-12-01T00:00:00Z'";
        store.conn.execute(ended, []).expect("age");
        assert!(sync(&mut store, &board, Some("idle")));
        let expected = [status("working"), status("idle")];
        assert_eq!(told(&store, &dispatch), expected);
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

    /// `mac` would move the item to Review otherwise, so it hears that the agent is at work.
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
        store.finish_check(&round, &[], 0).expect("finish");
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
        assert!(
            store
                .tell_gone_session(board.id, session, crate::domain::DEFAULT_TEST_LIMIT)
                .expect("tell")
        );
        assert!(
            !store
                .tell_gone_session(board.id, session, crate::domain::DEFAULT_TEST_LIMIT)
                .expect("tell")
        );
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

    const RUNNING: OpenCheck = OpenCheck::Running;

    fn steps(steps: &str) -> Steps {
        steps.parse().expect("steps")
    }

    /// A message that says all of this.
    fn agent(status: &str, steps: &str, check: Option<OpenCheck>) -> (String, Value) {
        let mut about = json!({ "status": status, "steps": self::steps(steps) });
        if let Some(check) = check {
            about["check"] = json!(check);
        }
        (AGENT.to_string(), about)
    }

    /// The agent at `mini` has come this far.
    fn report(store: &mut Store, board: &Board, steps: &str) {
        let pane = Some(test_dispatch::PANE);
        let reported = store.report_steps(board.id, "S-1", self::steps(steps), pane);
        reported.expect("report steps");
    }

    /// What `mini` does each time before it exchanges messages, while these checks are under way.
    /// Returns after how many seconds it wants to do that again.
    fn tell_progress(store: &mut Store, check: Option<OpenCheck>) -> Option<i64> {
        let items = store.heard_items().expect("items").into_iter();
        let checks = items.zip(check).collect();
        let wait = store.tell_progress_of_agents(&checks).expect("tell");
        // Some milliseconds have passed since the last message.
        wait.map(|wait| wait.as_secs() + 1)
    }

    /// So many seconds pass.
    fn pass(store: &Store, seconds: u32) {
        let age = "UPDATE received_dispatch SET told_agent_at =
                     strftime('%Y-%m-%dT%H:%M:%fZ', told_agent_at, ?1)";
        // SQLite rounds to milliseconds.
        let by = format!("-{seconds}.001 seconds");
        store.conn.execute(age, [by]).expect("pass");
    }

    /// The Hub takes what is to be sent, which this returns.
    fn send(store: &Store, dispatch: &TestDispatch) -> Vec<(String, Value)> {
        let messages = told(store, dispatch);
        let taken = "DELETE FROM outgoing_message";
        store.conn.execute(taken, []).expect("send");
        messages
    }

    /// The example of the protocol, up to the report.
    #[test]
    fn steps_and_checks_are_told_together_ten_seconds_after_the_last_message() {
        let (mut store, board, dispatch) = mini();
        let two_ahead = OpenCheck::Queued { ahead: 2 };
        assert!(sync(&mut store, &board, Some("working")));
        assert_eq!(send(&store, &dispatch), [status("working")]);
        for (seconds, reports, check, wait, told) in [
            (15, Some("0/5"), None, None, Some("0/5")),
            (3, Some("1/5"), None, Some(7), None),
            (4, Some("2/5"), None, Some(3), None),
            (3, None, None, None, Some("2/5")),
            (60, Some("5/5"), None, None, Some("5/5")),
            (40, None, Some(two_ahead), None, Some("5/5")),
            (1, None, Some(OpenCheck::Queued { ahead: 1 }), Some(9), None),
            (160, None, Some(RUNNING), None, Some("5/5")),
            (270, None, None, None, Some("5/5")),
            (60, None, None, None, None),
        ] {
            pass(&store, seconds);
            if let Some(steps) = reports {
                report(&mut store, &board, steps);
            }
            assert_eq!(
                tell_progress(&mut store, check),
                wait,
                "{reports:?} {check:?}"
            );
            let expected = told.map(|steps| agent("working", steps, check));
            assert_eq!(send(&store, &dispatch), Vec::from_iter(expected));
        }
        // It stops after its report.
        settle(&store);
        assert!(sync(&mut store, &board, Some("idle")));
        assert_eq!(send(&store, &dispatch), [agent("idle", "5/5", None)]);
    }

    #[test]
    fn what_is_as_it_was_told_when_the_time_comes_is_not_told_again() {
        let (mut store, board, dispatch) = mini();
        // There was no message in this round yet, so this one does not have to wait.
        report(&mut store, &board, "1/5");
        assert_eq!(tell_progress(&mut store, None), None);
        assert_eq!(send(&store, &dispatch), [agent("working", "1/5", None)]);
        report(&mut store, &board, "2/5");
        assert_eq!(tell_progress(&mut store, Some(RUNNING)), Some(10));
        report(&mut store, &board, "1/5");
        assert_eq!(tell_progress(&mut store, None), None);
        pass(&store, 10);
        assert_eq!(tell_progress(&mut store, None), None);
        assert_eq!(told(&store, &dispatch), []);
        // What the agent does is known by then as well.
        assert!(!sync(&mut store, &board, Some("working")));
    }

    #[test]
    fn a_change_of_the_agent_is_told_at_once_with_all_that_waits() {
        let (mut store, board, dispatch) = mini();
        sync(&mut store, &board, Some("working"));
        report(&mut store, &board, "1/5");
        assert_eq!(tell_progress(&mut store, Some(RUNNING)), Some(10));
        assert_eq!(send(&store, &dispatch), [status("working")]);

        let updates = listed(Some("blocked"));
        let id = store.heard_items().expect("items")[0];
        let checks = HashMap::from([(id, RUNNING)]);
        let tell = store.tell_agent_states(
            board.id,
            &updates,
            &checks,
            crate::domain::DEFAULT_TEST_LIMIT,
        );
        assert!(tell.expect("tell"));
        assert_eq!(
            told(&store, &dispatch),
            [agent("blocked", "1/5", Some(RUNNING))]
        );
        assert_eq!(tell_progress(&mut store, Some(RUNNING)), None);
        assert_eq!(send(&store, &dispatch).len(), 1);

        // Whatever is told of the rest goes with what the agent did last.
        pass(&store, 10);
        assert_eq!(tell_progress(&mut store, None), None);
        assert_eq!(send(&store, &dispatch), [agent("blocked", "1/5", None)]);
    }

    /// The Hub cannot be reached for a while.
    #[test]
    fn only_the_last_message_about_steps_waits_for_the_hub() {
        let (mut store, board, dispatch) = mini();
        sync(&mut store, &board, Some("blocked"));
        sync(&mut store, &board, Some("working"));
        let ids = |store: &Store| -> Vec<String> {
            let messages = store.outgoing_messages().expect("list").into_iter();
            messages.map(|message| message.id).collect()
        };
        let mut known = ids(&store);
        for at in 1..=3 {
            pass(&store, 10);
            report(&mut store, &board, &format!("{at}/5"));
            assert_eq!(tell_progress(&mut store, None), None);
            let last = agent("working", &format!("{at}/5"), None);
            assert_eq!(
                told(&store, &dispatch),
                [status("blocked"), status("working"), last]
            );
            let now = ids(&store);
            assert_eq!(now[..2], known[..2]);
            assert!(!known.contains(&now[2]), "it is another message");
            known = now;
        }
        // The next one about the agent says the same and more.
        sync(&mut store, &board, Some("blocked"));
        let last = agent("blocked", "3/5", None);
        let expected = [status("blocked"), status("working"), last];
        assert_eq!(told(&store, &dispatch), expected);
        // That one is not replaced.
        pass(&store, 10);
        assert_eq!(tell_progress(&mut store, Some(RUNNING)), None);
        assert_eq!(told(&store, &dispatch)[..3], expected);
        assert_eq!(told(&store, &dispatch).len(), 4);
    }

    /// The Main Machine moves the item to Review because of it, which must not happen twice.
    #[test]
    fn that_an_agent_is_through_is_not_repeated_for_the_steps_or_the_checks() {
        for (agent_is, word) in [(Some("done"), "idle"), (None, "gone")] {
            let (mut store, board, dispatch) = mini();
            report(&mut store, &board, "1/5");
            assert!(sync(&mut store, &board, agent_is));
            assert_eq!(send(&store, &dispatch), [agent(word, "1/5", None)]);
            store
                .move_item(board.id, "S-1", Status::InProgress)
                .expect("move");
            report(&mut store, &board, "2/5");
            pass(&store, 60);
            assert_eq!(tell_progress(&mut store, Some(RUNNING)), None);
            assert_eq!(told(&store, &dispatch), []);
            assert!(sync(&mut store, &board, Some("working")));
            assert_eq!(send(&store, &dispatch), [agent("working", "2/5", None)]);
        }
    }

    #[test]
    fn steps_are_told_only_while_the_main_machine_wants_to_hear_of_them() {
        let (mut store, board, dispatch) = mini();
        report(&mut store, &board, "1/5");
        for state in [
            "step = 'waiting'",
            "step = 'not_started'",
            "step = 'ended', stop_reason = 'taken_back'",
            "step = 'started', stop_reason = NULL, superseded_at = '2026-12-28T00:00:00Z'",
            "superseded_at = NULL, rework = '{}'",
        ] {
            let set = format!("UPDATE received_dispatch SET {state}");
            store.conn.execute(&set, []).expect("set");
            assert_eq!(tell_progress(&mut store, Some(RUNNING)), None, "{state}");
        }
        assert_eq!(told(&store, &dispatch), []);
        let begun = "UPDATE received_dispatch SET rework = NULL";
        store.conn.execute(begun, []).expect("set");
        assert_eq!(tell_progress(&mut store, Some(RUNNING)), None);
        let expected = [agent("working", "1/5", Some(RUNNING))];
        assert_eq!(told(&store, &dispatch), expected);
    }

    #[test]
    fn what_waits_goes_before_the_report() {
        let (mut store, board, dispatch) = mini();
        sync(&mut store, &board, Some("working"));
        send(&store, &dispatch);
        report(&mut store, &board, "5/5");
        assert_eq!(tell_progress(&mut store, Some(RUNNING)), Some(10));
        let message = NewMessage {
            board: &dispatch.board,
            to: &dispatch.main_machine,
            kind: "report",
            payload: dispatch.payload(),
            file: None,
        };
        let pane = Some(test_dispatch::PANE);
        let reported =
            store.report_to_main_machine(board.id, "S-1", "done", &message, Some(RUNNING), pane);
        reported.expect("report");
        let mut expected = vec![
            agent("working", "5/5", Some(RUNNING)),
            ("report".to_string(), json!({})),
        ];
        assert_eq!(told(&store, &dispatch), expected);

        // The next one does not take its place, which would leave the report without it.
        pass(&store, 10);
        assert_eq!(tell_progress(&mut store, None), None);
        expected.push(agent("working", "5/5", None));
        assert_eq!(told(&store, &dispatch), expected);

        // There is nothing to say before the next report.
        let again = store.report_to_main_machine(board.id, "S-1", "done", &message, None, pane);
        again.expect("report");
        expected.push(("report".to_string(), json!({})));
        assert_eq!(told(&store, &dispatch), expected);
    }

    #[test]
    fn what_was_not_sent_yet_is_withdrawn_when_the_dispatch_is_over() {
        let another = |store: &mut Store, dispatch: &TestDispatch| {
            let start = Incoming {
                id: "0b0e5c1a-0000-4000-8000-000000000002".to_string(),
                board: dispatch.board.clone(),
                from: dispatch.main_machine.clone(),
                kind: "start".to_string(),
                payload: dispatch.start(),
                ..Incoming::default()
            };
            let received = store.in_one_transaction(|handling| handling.receive_start(&start));
            assert!(received.expect("receive").is_some());
        };
        let stopped = |store: &mut Store, dispatch: &TestDispatch| {
            let over = ReceivedStep::Ended(StopReason::TakenBack);
            store
                .in_one_transaction(|handling| handling.set_received_step(&dispatch.id, over))
                .expect("stop");
        };
        let ends: [fn(&mut Store, &TestDispatch); 2] = [another, stopped];
        for end in ends {
            let (mut store, board, dispatch) = mini();
            sync(&mut store, &board, Some("working"));
            pass(&store, 10);
            report(&mut store, &board, "1/5");
            assert_eq!(tell_progress(&mut store, None), None);
            assert_eq!(told(&store, &dispatch).len(), 2);
            end(&mut store, &dispatch);
            assert_eq!(told(&store, &dispatch), [status("working")]);
            assert_eq!(tell_progress(&mut store, Some(RUNNING)), None);
            assert_eq!(told(&store, &dispatch), [status("working")]);
        }
    }

    #[test]
    fn a_clock_that_was_set_back_holds_up_no_steps() {
        let (mut store, board, dispatch) = mini();
        sync(&mut store, &board, Some("working"));
        let ahead = "UPDATE received_dispatch SET told_at = '2099-01-01T00:00:00Z',
                                                  told_agent_at = '2099-01-01T00:00:00Z'";
        store.conn.execute(ahead, []).expect("set");
        report(&mut store, &board, "1/5");
        assert_eq!(tell_progress(&mut store, None), None);
        let messages = store.outgoing_messages().expect("list");
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1].sent_at, "2099-01-01T00:00:00.000001Z");
        assert_eq!(told(&store, &dispatch)[1], agent("working", "1/5", None));
        // From now on by the new time.
        report(&mut store, &board, "2/5");
        assert_eq!(tell_progress(&mut store, None), Some(10));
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

    /// `mini` has said all of this in the second `at`.
    fn hear_all(store: &mut Store, item_id: i64, says: ToldAgent, at: i64) -> Outcome {
        let dispatch = store.open_dispatch(item_id).expect("look up");
        let dispatch = dispatch.expect("a dispatch");
        let at = Timestamp::from_second(1_800_000_000 + at).expect("a time");
        let heard = store.in_one_transaction(|handling| handling.agent_is(&dispatch, says, at));
        heard.expect("handle")
    }

    /// How far the agent at `mini` has come and which checks are under way there.
    fn progress(store: &Store, item_id: i64) -> (Option<String>, Option<OpenCheck>) {
        let steps = store.steps_of_item(item_id).expect("steps");
        let dispatch = store.open_dispatch(item_id).expect("look up");
        let steps = steps.map(|steps| steps.to_string());
        (steps, dispatch.and_then(|dispatch| dispatch.check))
    }

    #[test]
    fn the_last_steps_and_checks_count_and_the_history_has_none() {
        let (mut store, board, id, key) = mac();
        hear(&mut store, id, Agent(Working), 1);
        let before = store.events_for_item(id).expect("events").len();
        let updated = item(&store, &board, &key).updated_at;
        let queued = Some(OpenCheck::Queued { ahead: 2 });
        for (at, (status, steps, check)) in [
            (Working, Some("0/5"), None),
            (Working, Some("4/5"), queued),
            // The agent has changed its plan.
            (Working, Some("3/4"), Some(RUNNING)),
            (Unknown, Some("3/4"), None),
            // A version that knows nothing of either.
            (Working, None, None),
            (Working, None, queued),
        ]
        .into_iter()
        .enumerate()
        {
            let says = ToldAgent {
                status,
                steps: steps.map(self::steps),
                check,
            };
            let at = at as i64 + 2;
            assert_eq!(hear_all(&mut store, id, says, at), Outcome::Done);
            let expected = (steps.map(str::to_string), check);
            assert_eq!(progress(&store, id), expected, "{says:?}");
        }
        assert_eq!(store.events_for_item(id).expect("events").len(), before);
        assert_eq!(item(&store, &board, &key).updated_at, updated);
        assert_eq!(store.agent_changes_after(0).expect("changes").len(), 0);
    }

    #[test]
    fn a_message_that_is_late_brings_no_steps_back() {
        let (mut store, _, id, _) = mac();
        let says = |steps: &str, check| ToldAgent {
            status: Working,
            steps: Some(self::steps(steps)),
            check,
        };
        hear_all(&mut store, id, says("3/5", None), 5);
        let outcome = hear_all(&mut store, id, says("2/5", Some(RUNNING)), 4);
        assert_eq!(outcome, late());
        let three = Some("3/5".to_string());
        assert_eq!(progress(&store, id), (three, None));
        // Of two that were written at the same time, the one that is handled later.
        hear_all(&mut store, id, says("4/5", Some(RUNNING)), 5);
        let four = Some("4/5".to_string());
        assert_eq!(progress(&store, id), (four, Some(RUNNING)));
    }

    #[test]
    fn nothing_is_left_of_the_steps_and_checks_once_the_dispatch_is_over() {
        let (mut store, board, id, key) = mac();
        let says = ToldAgent {
            status: Working,
            steps: Some(steps("3/5")),
            check: Some(RUNNING),
        };
        hear_all(&mut store, id, says, 1);
        store.take_back(board.id, &[key]).expect("take back");
        assert_eq!(progress(&store, id), (None, None));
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
        let says = ToldAgent {
            status: Working,
            steps: Some(steps("3/5")),
            check: Some(RUNNING),
        };
        let handled = store.in_one_transaction(|handling| handling.agent_is(&there, says, now));
        handled.expect("handle");
        let copy = store.copy_of_board(board.id).expect("copy");
        let copy = Store::open_copy(&copy.database).expect("open");
        let statuses = copy.told_agent_statuses(board.id).expect("read");
        assert_eq!(statuses, HashMap::from([(id, "working".to_string())]));
        assert_eq!(
            progress(&copy, id),
            (Some("3/5".to_string()), Some(RUNNING))
        );
    }
}
