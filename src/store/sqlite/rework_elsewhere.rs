//! The Rework of an item that is at another Machine: what the Main Machine and the other one
//! keep of it.
//!
//! The Main Machine returns the item and writes the `rework` message in one transaction, and
//! does not wait for the other one, which may be Offline. It keeps what the message contained
//! until something comes back. If no agent can go on with the item, that is as if the item had
//! never been returned: it is in Review again, and up to the human.
//!
//! An agent may have exited after its report. That is no news to the Main Machine once the item
//! is returned, because a new one starts for the Rework then, but the message may come late. So
//! the Main Machine forgets how the agent was, and does not believe that it has exited until it
//! has heard anything else: the other Machine says so of an agent that has got the reason.
//!
//! The other Machine records what it has to begin, and a process of its own does that. The
//! answer goes together with the end of that record.
//!
//! After a merge that has failed, the agent has to merge the newest Base Branch. If the commits of
//! that are not there yet, the Rework waits for them, and the Main Machine is told once. It sends
//! the Rework a second time then, with all that is lacking. Whichever comes first begins it, and
//! the other one has no effect: that is what the id of the message is kept for. If the second one
//! is not enough either, nobody waits any more.
//!
//! The human can return the item once more in the meantime. The message that says what is lacking
//! does not say for which Rework, so it counts for the new one, on both sides, if it has not been
//! answered by then. This is why the new one also says what has to be merged.

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use super::dispatches::{map_dispatch, map_received, open_dispatch, set_received_step};
use super::error::StoreError;
use super::items::{ITEM_COLUMNS, map_item};
use super::messages::{Handling, send_in_tx};
use super::received::answer;
use super::rework::{NewRework, return_in_tx};
use super::shared_boards::shared_board;
use super::told_agents::{begin_round, forget_told, tell_new_round, withdraw_replaceable};
use super::transitions::{apply_transition, await_linked_agent};
use super::{Store, clean_text, now_rfc3339};
use crate::domain::dispatch::{
    Base, Dispatch, NOT_STARTED, REWORK, ReceivedDispatch, ReceivedStep, ReworkPayload, STARTED,
};
use crate::domain::{EventKind, Item, Message, NewMessage, Status, event_note};

// ---------------------------------------------------------------------------
// On the Main Machine
// ---------------------------------------------------------------------------

/// A Rework that the other Machine has got, or is about to get, and has not answered yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRework {
    pub dispatch: Dispatch,
    pub board_id: i64,
    pub rework: ReworkPayload,
    /// The id of the last message that it was sent with.
    pub message: String,
    /// Whether that one has a Bundle, as long as the Hub does not have it.
    pub has_file: bool,
    /// Why the Hub will never take the message.
    pub refused: Option<String>,
    /// The Machine has answered that it cannot use the Bundle, because it lacks commits.
    pub lacks_commits: bool,
    /// It was sent for the same reason before.
    pub is_second_attempt: bool,
    /// Why that went without what the Machine lacks, or without a part of it.
    pub problem: Option<String>,
}

fn item_of(tx: &Transaction<'_>, dispatch: &Dispatch) -> Result<Item, StoreError> {
    let select = format!("SELECT {ITEM_COLUMNS} FROM item WHERE id = ?1");
    Ok(tx.query_row(&select, [dispatch.item_id], map_item)?)
}

/// Write the message, and remember what is in it. `problem` says what is lacking in the `file`.
fn send(
    tx: &Transaction<'_>,
    dispatch: &Dispatch,
    item: &Item,
    payload: &ReworkPayload,
    file: Option<&str>,
    problem: Option<&str>,
) -> Result<(), StoreError> {
    let board = shared_board(tx, item.board_id)?
        .ok_or_else(|| StoreError::BoardNotShared(item.key.clone()))?;
    let content = serde_json::to_value(payload)?;
    let message = NewMessage {
        board: &board.hub_id,
        to: &dispatch.machine_id,
        kind: REWORK,
        payload: content.clone(),
        file,
    };
    let id = send_in_tx(tx, &message)?;
    tx.execute(
        "UPDATE dispatch SET rework = ?2, rework_message = ?3, reworks_sent = reworks_sent + 1,
                             lacks_commits = 0, rework_problem = ?4
         WHERE id = ?1",
        params![dispatch.id, content.to_string(), id, problem],
    )?;
    Ok(())
}

/// Nothing is to be sent once more any more. Returns whether there was anything.
fn forget(tx: &Transaction<'_>, dispatch: &Dispatch) -> Result<bool, StoreError> {
    let changed = tx.execute(
        "UPDATE dispatch SET rework = NULL, rework_message = NULL, reworks_sent = 0,
                             lacks_commits = 0, rework_problem = NULL
         WHERE id = ?1 AND rework IS NOT NULL",
        [&dispatch.id],
    )?;
    Ok(changed > 0)
}

/// Whether the Machine waits for commits, and nothing was sent since it has said so.
fn has_said_what_it_lacks(tx: &Transaction<'_>, dispatch: &Dispatch) -> Result<bool, StoreError> {
    let mut stmt = tx.prepare_cached(
        "SELECT 1 FROM dispatch
         WHERE id = ?1 AND lacks_commits AND reworks_sent = 1
               AND json_extract(rework, '$.base') IS NOT NULL",
    )?;
    Ok(stmt.exists([&dispatch.id])?)
}

/// Whatever the Machine has said about the agent is not about the one that does the Rework.
fn forget_status(tx: &Transaction<'_>, dispatch: &Dispatch) -> Result<(), StoreError> {
    let forget = "UPDATE dispatch SET agent_status = NULL WHERE id = ?1";
    tx.execute(forget, [&dispatch.id])?;
    Ok(())
}

impl Handling<'_> {
    /// Whether nothing has come yet from the agent that is to do the Rework.
    pub(super) fn agent_lacks_rework(&self, dispatch: &Dispatch) -> Result<bool, StoreError> {
        let mut stmt = self.0.prepare_cached(
            "SELECT 1 FROM dispatch
             WHERE id = ?1 AND rework IS NOT NULL AND agent_status IS NULL",
        )?;
        Ok(stmt.exists([&dispatch.id])?)
    }

    /// Return an item from Review to the Machine that has worked on it. `payload` is what that
    /// one gets, with the Bundle `file` if it lacks commits.
    pub fn return_to_machine(
        &self,
        dispatch: &Dispatch,
        rework: NewRework<'_>,
        payload: &ReworkPayload,
        file: Option<&str>,
    ) -> Result<(), StoreError> {
        let tx = &self.0;
        if open_dispatch(tx, dispatch.item_id)?.is_none_or(|open| open.id != dispatch.id) {
            return Err(StoreError::DispatchOver(dispatch.id.clone()));
        }
        let item = item_of(tx, dispatch)?;
        return_in_tx(tx, &item, rework, true)?;
        await_linked_agent(tx, &item)?;
        // The Machine says it only once, see [`Self::receive_rework`].
        let lacks_commits = payload.base.is_some() && has_said_what_it_lacks(tx, dispatch)?;
        forget(tx, dispatch)?;
        forget_status(tx, dispatch)?;
        begin_round(tx, dispatch, true)?;
        send(tx, dispatch, &item, payload, file, None)?;
        if lacks_commits {
            self.commits_are_missing(dispatch)?;
        }
        Ok(())
    }

    /// Send the same Rework once more, now with a Bundle that has what the Machine lacks. If that
    /// could not be made, `problem` says why, which the human hears if it does not help.
    pub fn send_rework_again(
        &self,
        dispatch: &Dispatch,
        payload: &ReworkPayload,
        file: Option<&str>,
        problem: Option<&str>,
    ) -> Result<(), StoreError> {
        let item = item_of(&self.0, dispatch)?;
        send(&self.0, dispatch, &item, payload, file, problem)
    }

    /// The Machine has started a new `agent` for the Rework. Nothing happens if it was not
    /// waited for.
    pub fn rework_has_begun(&self, dispatch: &Dispatch, agent: &str) -> Result<(), StoreError> {
        if !forget(&self.0, dispatch)? {
            return Ok(());
        }
        forget_status(&self.0, dispatch)?;
        let values = [agent.to_string(), dispatch.machine.clone()];
        let note = Message::new(event_note::STARTED_ON, values).to_string();
        let item = item_of(&self.0, dispatch)?;
        if item.status == Status::Review {
            // The earlier agent has stopped before the Rework got there.
            let (to, kind) = (Status::InProgress, EventKind::Started);
            apply_transition(&self.0, &item, to, None, kind, Some(&note))?;
        } else {
            self.0.execute(
                "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, ?3, ?4)",
                params![
                    item.id,
                    now_rfc3339(),
                    EventKind::Started.as_str(),
                    clean_text(Some(&note))
                ],
            )?;
        }
        // Its brief starts the work, so it does not have to pick that up first.
        self.0.execute(
            "UPDATE item SET agent_name = ?2, awaiting_agent_work = 0 WHERE id = ?1",
            params![dispatch.item_id, clean_text(Some(agent))],
        )?;
        Ok(())
    }

    /// No agent goes on with the item, which `note` says why: it is in Review again, as if the
    /// Rework had failed here. The Dispatch goes on. `false` if no Rework was waited for.
    pub fn rework_has_failed(
        &self,
        dispatch: &Dispatch,
        note: &Message,
    ) -> Result<bool, StoreError> {
        if !forget(&self.0, dispatch)? {
            return Ok(false);
        }
        let item = item_of(&self.0, dispatch)?;
        let note = clean_text(Some(&note.to_string()));
        // The human may have done something else with it since.
        if matches!(item.status, Status::InProgress | Status::Blocked) {
            let (to, kind) = (Status::Review, EventKind::DispatchFailed);
            apply_transition(&self.0, &item, to, None, kind, note.as_deref())?;
        }
        Ok(true)
    }

    /// The same if `message` is the one that the Rework was sent with.
    pub fn rework_has_failed_with(
        &self,
        dispatch: &Dispatch,
        message: &str,
        note: &Message,
    ) -> Result<bool, StoreError> {
        let is_it = "SELECT 1 FROM dispatch WHERE id = ?1 AND rework_message = ?2";
        let is_it = self.0.prepare_cached(is_it)?;
        if !{ is_it }.exists([&*dispatch.id, message])? {
            return Ok(false);
        }
        self.rework_has_failed(dispatch, note)
    }
}

impl Store {
    /// The Base Branch that has to be merged for the last Rework, as long as nothing says that an
    /// agent has begun with it.
    pub fn base_still_to_merge(&self, dispatch: &Dispatch) -> Result<Option<Base>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT rework FROM dispatch
             WHERE id = ?1 AND rework IS NOT NULL AND agent_status IS NULL",
        )?;
        let rework: Option<String> = stmt
            .query_row([&dispatch.id], |row| row.get(0))
            .optional()?;
        let Some(rework) = rework else {
            return Ok(None);
        };
        Ok(serde_json::from_str::<ReworkPayload>(&rework)?.base)
    }

    /// The Reworks of all boards that are to be looked after: those that are not answered.
    pub fn open_reworks(&self) -> Result<Vec<OpenRework>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT d.*, i.board_id, m.file IS NOT NULL AS has_file,
                    CASE WHEN m.refused THEN m.problem END AS refusal
             FROM dispatch d
             JOIN item i ON i.id = d.item_id
             LEFT JOIN outgoing_message m ON m.id = d.rework_message
             WHERE d.ended_at IS NULL AND d.rework IS NOT NULL
             ORDER BY d.seq",
        )?;
        let mut rows = stmt.query([])?;
        let mut open = Vec::new();
        while let Some(row) = rows.next()? {
            let payload: String = row.get("rework")?;
            open.push(OpenRework {
                dispatch: map_dispatch(row)?,
                board_id: row.get("board_id")?,
                rework: serde_json::from_str(&payload)?,
                message: row.get("rework_message")?,
                has_file: row.get("has_file")?,
                refused: row.get("refusal")?,
                lacks_commits: row.get("lacks_commits")?,
                is_second_attempt: row.get::<_, i64>("reworks_sent")? > 1,
                problem: row.get("rework_problem")?,
            });
        }
        Ok(open)
    }
}

// ---------------------------------------------------------------------------
// On the Machine that the item is at
// ---------------------------------------------------------------------------

/// SQL condition: a Rework of this `received_dispatch` is still to be begun, and wanted.
pub(super) const TO_BEGIN: &str = "rework IS NOT NULL AND superseded_at IS NULL
                                   AND step NOT IN ('not_started', 'ended')";

/// SQL condition: the Rework of this `received_dispatch` waits for commits, and nobody has set out
/// to begin it.
const WAITS: &str = "rework_lacks IS NOT NULL AND rework_begun_at IS NULL";

/// A Rework that has come from the Main Machine, and whose agent does not have it yet.
#[derive(Debug, Clone)]
pub struct ReceivedRework {
    pub received: ReceivedDispatch,
    /// On the board of this computer.
    pub item: Item,
    pub rework: ReworkPayload,
    /// The SHA-256 of the Bundle that came with it.
    pub file: Option<String>,
    /// When a process set out to begin it.
    pub begun_at: Option<String>,
    /// The commits that it waits for, as far as that is known. Others may be lacking once these
    /// are here.
    pub lacks: Vec<String>,
}

/// How far the last Rework of a Dispatch has come here, for another message about one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastRework {
    /// It is the very one that the other message repeats, and the Main Machine has heard, or is
    /// about to, that an agent goes on with it or that none does.
    IsRepeated,
    /// Nothing is left to begin.
    IsOver,
    /// It waits for commits. Whatever comes next takes its place.
    Waits,
    /// Some process is about to give it to an agent. Until it is done, nobody knows whether the
    /// Rework waits or is over.
    IsBeingBegun,
}

/// Nothing is to be begun any more, and the item is `Started` or `Reported` again. Returns
/// whether there was anything.
fn is_begun(
    tx: &Transaction<'_>,
    received: &ReceivedDispatch,
    step: ReceivedStep,
) -> Result<bool, StoreError> {
    let changed = tx.execute(
        &format!(
            "UPDATE received_dispatch
             SET rework = NULL, rework_file = NULL, rework_begun_at = NULL, rework_lacks = NULL
             WHERE id = ?1 AND {TO_BEGIN}"
        ),
        [&received.id],
    )?;
    if changed == 0 {
        return Ok(false);
    }
    set_received_step(tx, &received.id, step)?;
    Ok(true)
}

/// A Rework that waits for commits is not to be begun any more, because its agent has reported
/// again without having heard of it. That ends the Rework for the Main Machine as well.
pub(super) fn is_reported_meanwhile(
    tx: &Transaction<'_>,
    dispatch: &str,
) -> Result<(), StoreError> {
    tx.execute(
        &format!(
            "UPDATE received_dispatch SET rework = NULL, rework_file = NULL, rework_lacks = NULL
             WHERE id = ?1 AND {WAITS}"
        ),
        [dispatch],
    )?;
    Ok(())
}

/// Where a Dispatch is without the Rework.
fn step_before(received: &ReceivedDispatch) -> ReceivedStep {
    match received.reported {
        Some(_) => ReceivedStep::Reported,
        None => ReceivedStep::Started,
    }
}

impl Handling<'_> {
    /// How far the last Rework has come, for a message that `repeats` the one with this id, or
    /// brings another.
    pub fn last_rework(
        &self,
        received: &ReceivedDispatch,
        repeats: Option<&str>,
    ) -> Result<LastRework, StoreError> {
        last_rework(&self.0, &received.id, repeats)
    }

    /// Record that an item is to be worked on again, as the message with the id `message` says.
    /// `false` if some process begins the last Rework of it at the moment. One that waits for
    /// commits is not wanted any more.
    ///
    /// If the Main Machine has been told what that one lacks, and has not answered with the same
    /// Rework, it had not heard of it when it wrote this one, and takes it to be about this one.
    /// Should this one lack something, telling it again would seem to be about the answer to that.
    pub fn receive_rework(
        &self,
        received: &ReceivedDispatch,
        message: &str,
        rework: &ReworkPayload,
        file: Option<&str>,
    ) -> Result<bool, StoreError> {
        let changed = self.0.execute(
            &format!(
                "UPDATE received_dispatch
                 SET rework = ?2, rework_file = ?3, rework_message = ?4, rework_begun_at = NULL,
                     rework_lacks = CASE WHEN ?5 AND rework IS NOT NULL
                                              AND json_extract(rework, '$.repeats') IS NULL
                                         THEN '[]' END
                 WHERE id = ?1 AND (rework IS NULL OR ({WAITS}))"
            ),
            params![
                received.id,
                serde_json::to_string(rework)?,
                file,
                message,
                rework.may_wait()
            ],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        // The Main Machine would take it for news of the agent that has the reason.
        withdraw_replaceable(&self.0, &received.id)?;
        // Its agent may report again as soon as it has the reason.
        set_received_step(&self.0, &received.id, ReceivedStep::Started)?;
        Ok(true)
    }

    /// The Rework begins as soon as the commits that it `lacks` are here. The Main Machine is told
    /// with the message `has`, but only the first time: after a second one, it would take it that
    /// what it has sent since is not enough either.
    pub fn rework_waits(
        &self,
        received: &ReceivedDispatch,
        lacks: &[String],
        has: &NewMessage<'_>,
    ) -> Result<(), StoreError> {
        let is_told: Option<bool> = self
            .0
            .prepare_cached(&format!(
                "SELECT rework_lacks IS NOT NULL FROM received_dispatch
                 WHERE id = ?1 AND {TO_BEGIN}"
            ))?
            .query_row([&received.id], |row| row.get(0))
            .optional()?;
        let Some(is_told) = is_told else {
            return Ok(());
        };
        self.0.execute(
            "UPDATE received_dispatch SET rework_lacks = ?2, rework_begun_at = NULL WHERE id = ?1",
            params![received.id, serde_json::to_string(lacks)?],
        )?;
        // Nobody is at work on it. The agent may still be there, without having heard of it.
        set_received_step(&self.0, &received.id, step_before(received))?;
        if !is_told {
            send_in_tx(&self.0, has)?;
        }
        Ok(())
    }

    /// An agent goes on with the item. The Main Machine hears of a `new` one, by its name. If
    /// it is the one that has done the work before, see [`tell_new_round`].
    pub fn rework_is_begun(
        &self,
        received: &ReceivedDispatch,
        new: Option<&str>,
    ) -> Result<(), StoreError> {
        // It may have reported already.
        let step = self.received_step(&received.id)?.unwrap_or(received.step);
        if !is_begun(&self.0, received, step)? {
            return Ok(());
        }
        if let Some(name) = new {
            forget_told(&self.0, &received.id)?;
            answer(&self.0, received, (step, STARTED), ("agent_name", name))?;
        } else {
            let select = format!("SELECT {ITEM_COLUMNS} FROM item WHERE id = ?1");
            let item = self.0.query_row(&select, [received.item_id], map_item)?;
            tell_new_round(&self.0, &item)?;
        }
        Ok(())
    }

    /// No agent goes on with the item, and the Main Machine hears why.
    pub fn rework_is_not_begun(
        &self,
        received: &ReceivedDispatch,
        reason: &str,
    ) -> Result<(), StoreError> {
        let step = step_before(received);
        if is_begun(&self.0, received, step)? {
            answer(&self.0, received, (step, NOT_STARTED), ("reason", reason))?;
        }
        Ok(())
    }

    /// The Bundle builds on commits that are not here, and the Rework does not wait for them.
    /// `has` says which ones are here. After that, the Main Machine sends the Rework once more, or
    /// gives it up if this was the second time.
    pub fn rework_lacks_commits(
        &self,
        received: &ReceivedDispatch,
        has: &NewMessage<'_>,
    ) -> Result<(), StoreError> {
        if is_begun(&self.0, received, step_before(received))? {
            send_in_tx(&self.0, has)?;
        }
        Ok(())
    }

    fn received_step(&self, id: &str) -> Result<Option<ReceivedStep>, StoreError> {
        let mut stmt = self
            .0
            .prepare_cached("SELECT * FROM received_dispatch WHERE id = ?1")?;
        let mut rows = stmt.query([id])?;
        let received = rows.next()?.map(map_received).transpose()?;
        Ok(received.map(|received| received.step))
    }
}

fn last_rework(
    conn: &Connection,
    dispatch: &str,
    repeats: Option<&str>,
) -> Result<LastRework, StoreError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT rework IS NULL, COALESCE(rework_message = ?2, 0), {WAITS}
         FROM received_dispatch WHERE id = ?1"
    ))?;
    let last = stmt.query_row(params![dispatch, repeats], |row| {
        Ok(match (row.get(0)?, row.get(1)?, row.get(2)?) {
            (true, true, _) => LastRework::IsRepeated,
            (true, false, _) => LastRework::IsOver,
            (false, _, true) => LastRework::Waits,
            (false, _, false) => LastRework::IsBeingBegun,
        })
    });
    Ok(last.optional()?.unwrap_or(LastRework::IsOver))
}

impl Store {
    /// The same as [`Handling::last_rework`] for the Dispatch with the id `dispatch`.
    pub fn last_rework(
        &self,
        dispatch: &str,
        repeats: Option<&str>,
    ) -> Result<LastRework, StoreError> {
        last_rework(&self.conn, dispatch, repeats)
    }

    /// The Reworks that are still to be begun here, in the order in which their items came. Some
    /// may wait for commits.
    pub fn reworks_to_begin(&self) -> Result<Vec<ReceivedRework>, StoreError> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT * FROM received_dispatch
             WHERE item_id IS NOT NULL AND {TO_BEGIN} ORDER BY seq"
        ))?;
        let select = format!("SELECT {ITEM_COLUMNS} FROM item WHERE id = ?1");
        let mut item = self.conn.prepare_cached(&select)?;
        let mut rows = stmt.query([])?;
        let mut reworks = Vec::new();
        while let Some(row) = rows.next()? {
            let payload: String = row.get("rework")?;
            let lacks: Option<String> = row.get("rework_lacks")?;
            let lacks = lacks
                .map(|lacks| serde_json::from_str(&lacks))
                .transpose()?;
            let received = map_received(row)?;
            reworks.push(ReceivedRework {
                item: item.query_row([received.item_id], map_item)?,
                received,
                rework: serde_json::from_str(&payload)?,
                file: row.get("rework_file")?,
                begun_at: row.get("rework_begun_at")?,
                lacks: lacks.unwrap_or_default(),
            });
        }
        Ok(reworks)
    }

    /// Get to be the only process that starts another one for this, or that begins it itself. From
    /// now on, its agent may report again at any moment.
    pub fn claim_rework(&self, received: &ReceivedDispatch) -> Result<bool, StoreError> {
        let claimed = self.conn.execute(
            &format!(
                "UPDATE received_dispatch SET rework_begun_at = ?2, step = 'started'
                 WHERE id = ?1 AND rework_begun_at IS NULL AND {TO_BEGIN}"
            ),
            params![received.id, now_rfc3339()],
        )?;
        Ok(claimed > 0)
    }

    /// Give a claimed Rework back to the next step, because `config.toml` cannot be read, so
    /// that it begins once the file is corrected.
    pub fn release_rework(&self, received: &ReceivedDispatch) -> Result<(), StoreError> {
        let step = match received.reported {
            Some(_) => ReceivedStep::Reported,
            None => ReceivedStep::Started,
        };
        self.conn.execute(
            &format!(
                "UPDATE received_dispatch SET rework_begun_at = NULL, step = ?2
                 WHERE id = ?1 AND rework_begun_at IS NOT NULL AND {TO_BEGIN}"
            ),
            params![received.id, step.as_str()],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use jiff::Timestamp;

    use crate::domain::agent_message::{ToldAgent, ToldStatus};
    use crate::domain::dispatch::ReturnedBy;
    use crate::domain::{Board, OpenCheck, Outcome, ReworkBy};
    use crate::store::sqlite::steps::forget_steps;
    use crate::store::sqlite::test_support::*;
    use crate::test_dispatch::{AGENT, TestDispatch};

    const REWORK: NewRework<'_> = NewRework {
        by: ReworkBy::Human,
        reason: "no tests",
        commit: None,
        unmerged_base: None,
        kind: None,
        agent_kind: None,
    };

    fn payload(dispatch: &TestDispatch) -> ReworkPayload {
        ReworkPayload {
            format: 1,
            key: dispatch.key.clone(),
            dispatch: dispatch.id.clone(),
            by: ReturnedBy::Human,
            reason: REWORK.reason.to_string(),
            head: "9b2d7f3e5a1c4d6e8f0a2b4c6d8e0f1a3b5c7d9e".to_string(),
            base: None,
            repeats: None,
        }
    }

    fn item(store: &Store, board: &Board) -> Item {
        let item = store.get_item(board.id, "S-1").expect("look up");
        item.expect("the item")
    }

    /// The kinds of what is still to be sent.
    fn sent(store: &Store) -> Vec<String> {
        let messages = store.outgoing_messages().expect("list").into_iter();
        messages.map(|message| message.kind).collect()
    }

    /// The Main Machine, which has just returned the item to `mini`.
    fn returned() -> (Store, Board, Dispatch) {
        let mut store = store();
        let board = board(&mut store);
        let sample = dispatched_to_mini(&mut store, &board);
        let dispatch = store.open_dispatch(item(&store, &board).id);
        let dispatch = dispatch.expect("look up").expect("a dispatch");
        give_back(&mut store, &board, &dispatch, &payload(&sample));
        (store, board, dispatch)
    }

    fn give_back(store: &mut Store, board: &Board, dispatch: &Dispatch, payload: &ReworkPayload) {
        // What has happened to its agent after the report is known by then.
        is(store, dispatch, ToldStatus::Gone);
        if item(store, board).status != Status::Review {
            store
                .move_item(board.id, "S-1", Status::Review)
                .expect("move");
        }
        store
            .in_one_transaction(|handling| {
                handling.return_to_machine(dispatch, REWORK, payload, None)
            })
            .expect("return");
        assert_eq!(item(store, board).status, Status::InProgress);
    }

    fn is(store: &mut Store, dispatch: &Dispatch, status: ToldStatus) -> Outcome {
        let now = Timestamp::now();
        let outcome = store.in_one_transaction(|handling| handling.agent_is(dispatch, status, now));
        outcome.expect("handle")
    }

    fn has_failed(store: &mut Store, dispatch: &Dispatch) -> bool {
        let note = Message::verbatim("no space left");
        let failed =
            store.in_one_transaction(|handling| handling.rework_has_failed(dispatch, &note));
        failed.expect("fail")
    }

    #[test]
    fn news_of_the_earlier_agent_do_not_end_a_rework() {
        let (mut store, board, dispatch) = returned();
        let late = is(&mut store, &dispatch, ToldStatus::Gone);
        assert!(matches!(late, Outcome::Ignored(_)), "{late:?}");
        assert_eq!(item(&store, &board).status, Status::InProgress);
        // It has the reason now, and has yet to pick it up.
        for status in [ToldStatus::Unknown, ToldStatus::Idle] {
            is(&mut store, &dispatch, status);
            assert_eq!(item(&store, &board).status, Status::InProgress);
        }
        is(&mut store, &dispatch, ToldStatus::Gone);
        assert_eq!(item(&store, &board).status, Status::Review);

        // Another one starts all the same: the first had only seemed to be there still.
        let begin = |store: &mut Store| {
            store.in_one_transaction(|handling| handling.rework_has_begun(&dispatch, "scrum-2"))
        };
        begin(&mut store).expect("begin");
        let begun = item(&store, &board);
        assert_eq!(begun.status, Status::InProgress);
        assert_eq!(begun.agent_name.as_deref(), Some("scrum-2"));
        assert!(!begun.awaiting_agent_work);
        // This is about the new one.
        is(&mut store, &dispatch, ToldStatus::Gone);
        assert_eq!(item(&store, &board).status, Status::Review);
        begin(&mut store).expect("nothing to do");
        assert_eq!(item(&store, &board).status, Status::Review);
    }

    #[test]
    fn a_rework_is_open_until_something_comes_back() {
        let (mut store, board, dispatch) = returned();
        let [open] = &store.open_reworks().expect("list")[..] else {
            panic!("one");
        };
        assert!(!open.lacks_commits && !open.is_second_attempt);
        assert_eq!(sent(&store), ["rework"]);
        let rework = open.rework.clone();
        store
            .in_one_transaction(|handling| {
                handling.commits_are_missing(&dispatch)?;
                handling.send_rework_again(&dispatch, &rework, None, Some("too large"))
            })
            .expect("send again");
        let [again] = &store.open_reworks().expect("list")[..] else {
            panic!("one");
        };
        assert!(!again.lacks_commits && again.is_second_attempt);
        assert_eq!(again.problem.as_deref(), Some("too large"));
        assert_ne!(again.message, open.message);
        assert_eq!(sent(&store), ["rework", "rework"]);

        assert!(has_failed(&mut store, &dispatch));
        assert_eq!(item(&store, &board).status, Status::Review);
        assert!(!has_failed(&mut store, &dispatch), "nobody waits for it");
        assert_eq!(store.open_reworks().expect("list"), []);
        assert!(store.open_dispatch(dispatch.item_id).unwrap().is_some());

        // Its report says that an agent there has gone on with it.
        give_back(&mut store, &board, &dispatch, &rework);
        let anew = &store.open_reworks().expect("list")[0];
        assert!(!anew.is_second_attempt && anew.problem.is_none());
        store
            .in_one_transaction(|handling| handling.dispatch_reported(&dispatch.id))
            .expect("report");
        assert_eq!(store.open_reworks().expect("list"), []);
        assert!(!has_failed(&mut store, &dispatch));
        assert_eq!(item(&store, &board).status, Status::InProgress);
    }

    /// What `mini` says of its agent, which it has begun to check or not.
    fn has_come(store: &mut Store, dispatch: &Dispatch, steps: Option<&str>, check: bool) {
        let agent = ToldAgent {
            status: ToldStatus::Idle,
            steps: steps.map(|steps| steps.parse().expect("steps")),
            check: check.then_some(OpenCheck::Running),
        };
        let now = Timestamp::now();
        let heard = store.in_one_transaction(|handling| handling.agent_is(dispatch, agent, now));
        assert_eq!(heard.expect("handle"), Outcome::Done);
    }

    #[test]
    fn a_rework_begins_without_the_steps_and_the_checks_of_the_round_before() {
        let progress = |store: &Store, id: i64| {
            let steps = store.steps_of_item(id).expect("steps");
            let dispatch = store.open_dispatch(id).expect("look up");
            let check = dispatch.expect("a dispatch").check;
            (steps.map(|steps| steps.to_string()), check.is_some())
        };
        let none = (None, false);
        for new in [None, Some("scrum-2")] {
            let mut store = store();
            let board = board(&mut store);
            let sample = dispatched_to_mini(&mut store, &board);
            let id = item(&store, &board).id;
            let dispatch = store.open_dispatch(id).expect("look up");
            let dispatch = dispatch.expect("a dispatch");
            has_come(&mut store, &dispatch, Some("5/5"), true);
            assert_eq!(progress(&store, id), (Some("5/5".to_string()), true));
            give_back(&mut store, &board, &dispatch, &payload(&sample));
            assert_eq!(progress(&store, id), none);

            // It was on its way when the item was returned, and is newer than all others.
            has_come(&mut store, &dispatch, Some("5/5"), true);
            assert_eq!(progress(&store, id), none);
            assert_eq!(
                store.told_agent_statuses(board.id).expect("statuses")[&id],
                "idle"
            );

            if let Some(name) = new {
                // What a `started` message does.
                let begun = store.in_one_transaction(|handling| {
                    handling.agent_has_started(&dispatch, name)?;
                    handling.rework_has_begun(&dispatch, name)
                });
                begun.expect("begin");
            } else {
                has_come(&mut store, &dispatch, None, false);
            }
            assert_eq!(progress(&store, id), none);
            has_come(&mut store, &dispatch, Some("0/2"), true);
            assert_eq!(progress(&store, id), (Some("0/2".to_string()), true));
        }
    }

    /// `mini`, which has got a Rework for the item that it has reported.
    fn got() -> (Store, Board, ReceivedRework) {
        let mut store = store();
        let board = board(&mut store);
        let sample = received_from_mac(&mut store, &board);
        let received = store.received_dispatch(item(&store, &board).id);
        let mut received = received.expect("look up").expect("a dispatch");
        received.reported = Some("9b2d7f3".to_string());
        let receive = |store: &mut Store| {
            store.in_one_transaction(|handling| {
                handling.receive_rework(&received, "r-1", &payload(&sample), None)
            })
        };
        assert!(receive(&mut store).expect("receive"));
        assert!(!receive(&mut store).expect("receive"), "one at a time");
        let mut reworks = store.reworks_to_begin().expect("list");
        let mut rework = reworks.pop().expect("a rework");
        rework.received = received;
        (store, board, rework)
    }

    fn step(store: &Store, rework: &ReceivedRework) -> ReceivedStep {
        let received = store.received_dispatch(rework.item.id).expect("look up");
        received.expect("a dispatch").step
    }

    #[test]
    fn the_main_machine_hears_what_becomes_of_a_rework() {
        for (new, kind) in [(Some("scrum-2"), "started"), (None, "agent")] {
            let (mut store, _, rework) = got();
            assert!(store.claim_rework(&rework.received).expect("claim"));
            assert!(!store.claim_rework(&rework.received).expect("claim"));
            for _ in 0..2 {
                store
                    .in_one_transaction(|handling| handling.rework_is_begun(&rework.received, new))
                    .expect("begin");
            }
            assert_eq!(sent(&store), [kind]);
            assert_eq!(step(&store, &rework), ReceivedStep::Started);
            assert!(store.reworks_to_begin().expect("list").is_empty());
        }

        let (mut store, board, rework) = got();
        store
            .in_one_transaction(|handling| handling.rework_is_not_begun(&rework.received, "why"))
            .expect("fail");
        assert_eq!(sent(&store), ["not_started"]);
        assert_eq!(step(&store, &rework), ReceivedStep::Reported);
        assert_eq!(item(&store, &board).agent_name.as_deref(), Some(AGENT));
    }

    /// The first message to the Main Machine about the new round has none, so that it can tell the
    /// Steps of this round from those before.
    #[test]
    fn the_steps_of_a_new_round_are_told_after_it_has_begun() {
        let said = |store: &Store| -> Vec<serde_json::Value> {
            let messages = store.outgoing_messages().expect("list").into_iter();
            let agents = messages.filter(|message| message.kind == "agent");
            let read = |text: &str| serde_json::from_str::<serde_json::Value>(text).expect("json");
            let about = |payload: serde_json::Value| {
                serde_json::json!([payload["status"], payload["steps"], payload["check"]])
            };
            agents
                .map(|message| about(read(&message.payload)))
                .collect()
        };
        for (new, status) in [(Some("scrum-2"), "working"), (None, "unknown")] {
            let mut store = store();
            let board = board(&mut store);
            let sample = received_from_mac(&mut store, &board);
            let id = item(&store, &board).id;
            let checks = std::collections::HashMap::from([(id, OpenCheck::Running)]);
            let tell = |store: &mut Store| {
                let long_ago = "UPDATE received_dispatch
                                SET told_agent_at = '2026-12-01T00:00:00Z'";
                store.conn.execute(long_ago, []).expect("age");
                store.tell_progress_of_agents(&checks).expect("tell")
            };
            let steps = |store: &mut Store, steps: &str| {
                let steps = steps.parse().expect("steps");
                store
                    .report_steps(board.id, "S-1", steps, None)
                    .expect("report");
            };
            steps(&mut store, "5/5");
            tell(&mut store);
            assert_eq!(said(&store).len(), 1);

            let received = store.received_dispatch(id).expect("look up");
            let received = received.expect("a dispatch");
            store
                .in_one_transaction(|handling| {
                    handling.receive_rework(&received, "r-1", &payload(&sample), None)
                })
                .expect("receive");
            // Nobody wants to hear it any more. Until the agent has the reason, that is all.
            assert_eq!(said(&store).len(), 0);
            assert_eq!(tell(&mut store), None);
            assert!(store.claim_rework(&received).expect("claim"));
            assert_eq!(tell(&mut store), None);
            assert_eq!(said(&store).len(), 0);

            store
                .in_one_transaction(|handling| {
                    forget_steps(&handling.0, id)?;
                    handling.rework_is_begun(&received, new)
                })
                .expect("begin");
            let mut expected = Vec::new();
            if new.is_none() {
                expected.push(serde_json::json!(["unknown", null, null]));
            }
            assert_eq!(said(&store), expected);
            steps(&mut store, "0/2");
            let wait = store.tell_progress_of_agents(&checks).expect("tell");
            assert!(wait.is_none_or(|wait| wait.is_positive()));
            tell(&mut store);
            // Without the first one, the Main Machine would ignore this.
            let running = serde_json::json!({ "state": "running" });
            let steps = serde_json::json!({ "done": 0, "total": 2 });
            expected.push(serde_json::json!([status, steps, running]));
            assert_eq!(said(&store), expected);
        }
    }

    fn has(dispatch: &str) -> NewMessage<'_> {
        NewMessage {
            board: "b_1",
            to: "m_mac",
            kind: "has",
            payload: serde_json::json!({ "format": 1, "commits": [], "dispatch": dispatch }),
            file: None,
        }
    }

    fn last(store: &Store, rework: &ReceivedRework, repeats: Option<&str>) -> LastRework {
        let last = store.last_rework(&rework.received.id, repeats);
        last.expect("look up")
    }

    #[test]
    fn a_rework_waits_for_commits_and_the_main_machine_hears_of_it_once() {
        let (mut store, _, rework) = got();
        let received = &rework.received;
        let wait = |store: &mut Store, lacks: &str| {
            assert!(store.claim_rework(received).expect("claim"));
            assert_eq!(last(store, &rework, Some("r-1")), LastRework::IsBeingBegun);
            let lacks = [lacks.to_string()];
            let has = has(&received.id);
            store
                .in_one_transaction(|handling| handling.rework_waits(received, &lacks, &has))
                .expect("wait");
            let waiting = store.reworks_to_begin().expect("list").pop();
            assert_eq!(waiting.expect("a rework").lacks, lacks);
        };
        for lacks in ["c-1", "c-2"] {
            wait(&mut store, lacks);
            assert_eq!(sent(&store), ["has"]);
            assert_eq!(last(&store, &rework, None), LastRework::Waits);
            // Its agent does not have the reason, so nothing says that it goes on.
            assert_eq!(step(&store, &rework), ReceivedStep::Reported);
        }

        // Somebody has set out to begin it, so nothing takes its place.
        assert!(store.claim_rework(received).expect("claim"));
        assert_eq!(step(&store, &rework), ReceivedStep::Started);
        let receive = |store: &mut Store, id: &str| {
            let receive = |handling: &Handling<'_>| {
                handling.receive_rework(received, id, &rework.rework, Some("the bundle"))
            };
            store.in_one_transaction(receive).expect("receive")
        };
        assert!(!receive(&mut store, "r-2"));
        let begin = |store: &mut Store| {
            store
                .in_one_transaction(|handling| handling.rework_is_begun(received, None))
                .expect("begin");
        };
        begin(&mut store);
        assert_eq!(last(&store, &rework, Some("r-1")), LastRework::IsRepeated);
        for other in [None, Some("r-0")] {
            assert_eq!(last(&store, &rework, other), LastRework::IsOver);
        }

        // The next one is replaced while it waits, and its file stays for as long as that takes.
        assert!(receive(&mut store, "r-3"));
        wait(&mut store, "c-3");
        assert!(receive(&mut store, "r-4"));
        let next = store.reworks_to_begin().expect("list").pop();
        assert!(next.expect("a rework").lacks.is_empty());
        let files = |store: &Store| store.files_of_messages().expect("list");
        assert!(files(&store).contains("the bundle"));
        assert!(store.claim_rework(received).expect("claim"));
        begin(&mut store);
        assert_eq!(last(&store, &rework, Some("r-3")), LastRework::IsOver);
        assert_eq!(last(&store, &rework, Some("r-4")), LastRework::IsRepeated);
        assert!(files(&store).is_empty());
    }

    fn with_base(mut payload: ReworkPayload) -> ReworkPayload {
        payload.base = Some(Base {
            branch: "main".to_string(),
            commit: "4c1e9a7b2d5f8036e1a4c7b0d3f6928e5b1a4c7d".to_string(),
        });
        payload
    }

    /// The other Machine has said it for the first Rework, and the human has returned the item
    /// again since. Neither side takes that for an answer to the second message of the new one.
    #[test]
    fn what_is_lacking_counts_for_the_rework_that_comes_after_it() {
        let (mut store, _, rework) = got();
        let received = &rework.received;
        let has = has(&received.id);
        let wait = |store: &mut Store| {
            assert!(store.claim_rework(received).expect("claim"));
            let lacks = ["c-1".to_string()];
            store
                .in_one_transaction(|handling| handling.rework_waits(received, &lacks, &has))
                .expect("wait");
        };
        let receive = |store: &mut Store, id: &str, payload: &ReworkPayload| {
            let receive =
                |handling: &Handling<'_>| handling.receive_rework(received, id, payload, None);
            assert!(store.in_one_transaction(receive).expect("receive"));
        };
        wait(&mut store);
        let next = with_base(rework.rework.clone());
        receive(&mut store, "r-2", &next);
        wait(&mut store);
        assert_eq!(sent(&store), ["has"]);
        // The Main Machine has answered by now, so the next one is something new to it.
        let again = ReworkPayload {
            repeats: Some("r-2".to_string()),
            ..next.clone()
        };
        receive(&mut store, "r-3", &again);
        wait(&mut store);
        receive(&mut store, "r-4", &next);
        let messages = sent(&store).len();
        wait(&mut store);
        assert_eq!(sent(&store).len(), messages + 1);

        let (mut store, board, dispatch) = returned();
        assert_eq!(store.base_still_to_merge(&dispatch).expect("read"), None);
        let sample = store.open_reworks().expect("list").remove(0).rework;
        let merge = with_base(sample.clone());
        let lacks = |store: &mut Store| {
            store
                .in_one_transaction(|handling| handling.commits_are_missing(&dispatch))
                .expect("record");
        };
        let is_lacking = |store: &Store| store.open_reworks().expect("list")[0].lacks_commits;
        // What it lacks for one without a Base Branch was only about that one.
        lacks(&mut store);
        give_back(&mut store, &board, &dispatch, &merge);
        assert!(!is_lacking(&store));
        lacks(&mut store);
        give_back(&mut store, &board, &dispatch, &merge);
        assert!(is_lacking(&store));
        let again = |store: &mut Store| {
            store
                .in_one_transaction(|handling| {
                    handling.send_rework_again(&dispatch, &merge, None, None)
                })
                .expect("send again");
        };
        again(&mut store);
        lacks(&mut store);
        give_back(&mut store, &board, &dispatch, &merge);
        assert!(!is_lacking(&store), "that was the end of the one before");

        let base = store.base_still_to_merge(&dispatch).expect("read");
        assert_eq!(base, merge.base);
        is(&mut store, &dispatch, ToldStatus::Working);
        assert_eq!(store.base_still_to_merge(&dispatch).expect("read"), None);
    }

    #[test]
    fn nobody_begins_a_rework_of_an_item_that_was_taken_back() {
        let (mut store, _, rework) = got();
        store
            .in_one_transaction(|handling| {
                set_received_step(
                    &handling.0,
                    &rework.received.id,
                    ReceivedStep::Ended(crate::domain::dispatch::StopReason::TakenBack),
                )
            })
            .expect("stop");
        assert!(store.reworks_to_begin().expect("list").is_empty());
        assert!(!store.claim_rework(&rework.received).expect("claim"));
        store
            .in_one_transaction(|handling| handling.rework_is_not_begun(&rework.received, "why"))
            .expect("nothing to do");
        assert_eq!(sent(&store), [""; 0]);
    }
}
