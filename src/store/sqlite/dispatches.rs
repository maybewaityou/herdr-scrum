//! Which items are at another Machine, and which came here from one: the Dispatches, and what
//! follows from them.
//!
//! What changes a Dispatch is a method of [`Handling`], because it goes together with other
//! changes: with the message that tells of it, or with the one that has told this computer. A
//! command gets one from [`Store::in_one_transaction`]. None of these methods changes the
//! status of an item. That is up to the caller, in the same transaction.
//!
//! What becomes of the records:
//!
//! - **Backup and restore** leave out both tables; `SCHEMA_V41` says why.
//! - **A copy of the board** has both, like everything else of it: other Machines show where an
//!   item is, and whose turn it is.
//! - **A board is not deleted** while a Dispatch of one of its items is not over, in either
//!   direction. An agent on another computer would go on with work that nobody waits for, or
//!   the Main Machine would wait for a report that never comes. After that, the records go with
//!   the board.
//! - **An item is not archived or moved to another board** meanwhile, for the same reason.
//!   Items are never deleted alone. A copy of an item on another board is a new one, which
//!   nobody has dispatched, so the Dispatch stays with the original.
//! - **A board that is not shared or not joined any more** and a connection that is given up
//!   leave the records as they are. Its open Dispatches can still be ended here, and no message
//!   about them can come any more. Agents that were still to be started here are not, though.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use super::error::StoreError;
use super::hand_over::goes_on_at;
use super::hub::hub_link;
use super::items::{mark_always_worktree, query_item};
use super::machines::{assign_chosen, assign_in_tx};
use super::messages::{Handling, send_in_tx, time};
use super::saved_progress::progress_is_over;
use super::shared_boards::shared_board;
use super::start_queue::{end_queued_start, leave_start_queue};
use super::told_agents::withdraw_replaceable;
use super::{Store, now_rfc3339};
use crate::domain::dispatch::{
    Base, Dispatch, DispatchEnd, NewDispatch, ReceivedDispatch, ReceivedStep, START, STOP,
    StartPayload, StopPayload, StopReason,
};
use crate::domain::{
    Incoming, Item, MESSAGE_FORMAT, NOT_UNDERSTOOD, NewMessage, OpenCheck, Status,
};

/// SQL condition: the item `i` is not at another Machine now, nor on its way there. If it is,
/// nothing on this computer says how its agent is.
pub(super) const NOT_DISPATCHED: &str = "NOT EXISTS (SELECT 1 FROM dispatch away
                 WHERE away.item_id = i.id AND away.ended_at IS NULL)";

/// SQL condition: the item `i` did not come from the Main Machine of its board, which notifies
/// the human, has the item reviewed, and accepts and merges it. That stays so when the Dispatch
/// is over.
pub(super) const NOT_RECEIVED: &str = "NOT EXISTS (SELECT 1 FROM received_dispatch received
                 WHERE received.item_id = i.id)";

/// Those that are not over, with the item `i` of each.
pub(super) const OPEN: &str = "SELECT d.* FROM dispatch d JOIN item i ON i.id = d.item_id
                    WHERE d.ended_at IS NULL";

pub(super) fn map_dispatch(row: &Row<'_>) -> rusqlite::Result<Dispatch> {
    Ok(Dispatch {
        id: row.get("id")?,
        item_id: row.get("item_id")?,
        machine_id: row.get("machine_id")?,
        machine: row.get("machine")?,
        base: Base {
            branch: row.get("base_branch")?,
            commit: row.get("base_commit")?,
        },
        dispatched_at: time(row, "dispatched_at")?.unwrap_or_default(),
        started_at: time(row, "started_at")?,
        reported_at: time(row, "reported_at")?,
        check: check(row, "agent_check")?,
    })
}

/// The checks that are under way at another Machine, as a `column` has them.
pub(super) fn check(row: &Row<'_>, column: &str) -> rusqlite::Result<Option<OpenCheck>> {
    let text: Option<String> = row.get(column)?;
    Ok(text.and_then(|text| serde_json::from_str(&text).ok()))
}

pub(super) fn map_received(row: &Row<'_>) -> Result<ReceivedDispatch, StoreError> {
    let payload: String = row.get("payload")?;
    let step: String = row.get("step")?;
    let reason: Option<String> = row.get("stop_reason")?;
    let reason = reason.and_then(|text| {
        let mut all = StopReason::ALL.into_iter();
        all.find(|reason| reason.as_str() == text)
    });
    // The table allows no other step, and a reason only for one that has ended.
    let step = match (step.as_str(), reason) {
        (_, Some(reason)) => ReceivedStep::Ended(reason),
        ("started", None) => ReceivedStep::Started,
        ("not_started", None) => ReceivedStep::NotStarted,
        ("reported", None) => ReceivedStep::Reported,
        _ => ReceivedStep::Waiting,
    };
    Ok(ReceivedDispatch {
        id: row.get("id")?,
        board: row.get("hub_board_id")?,
        main_machine: row.get("main_machine")?,
        start: serde_json::from_str(&payload)?,
        file: row.get("file")?,
        item_id: row.get("item_id")?,
        step,
        reported: row.get("reported_commit")?,
        received_at: time(row, "received_at")?.unwrap_or_default(),
    })
}

pub(super) fn open_dispatch(
    conn: &Connection,
    item_id: i64,
) -> Result<Option<Dispatch>, StoreError> {
    let mut stmt = conn.prepare_cached(&format!("{OPEN} AND d.item_id = ?1"))?;
    Ok(stmt.query_row([item_id], map_dispatch).optional()?)
}

/// The first of those that `condition` leaves, which has the one parameter `value`.
pub(super) fn first_received(
    conn: &Connection,
    condition: &str,
    value: &dyn rusqlite::ToSql,
) -> Result<Option<ReceivedDispatch>, StoreError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT * FROM received_dispatch WHERE {condition}"
    ))?;
    let mut rows = stmt.query([value])?;
    rows.next()?.map(map_received).transpose()
}

fn received_dispatch(
    conn: &Connection,
    item_id: i64,
) -> Result<Option<ReceivedDispatch>, StoreError> {
    first_received(conn, "item_id = ?1 ORDER BY seq DESC LIMIT 1", &item_id)
}

/// See [`Handling::set_received_step`].
pub(super) fn set_received_step(
    tx: &Transaction<'_>,
    id: &str,
    step: ReceivedStep,
) -> Result<(), StoreError> {
    let reason = match step {
        ReceivedStep::Ended(reason) => Some(reason.as_str()),
        _ => None,
    };
    let changed = tx.execute(
        "UPDATE received_dispatch SET step = ?2, stop_reason = ?3
         WHERE id = ?1 AND superseded_at IS NULL AND step NOT IN ('not_started', 'ended')",
        params![id, step.as_str(), reason],
    )?;
    was_open(changed, id)?;
    if let ReceivedStep::Ended(_) = step {
        withdraw_replaceable(tx, id)?;
        let item = "SELECT item_id FROM received_dispatch WHERE id = ?1";
        if let Some(item) = tx.query_row(item, [id], |row| row.get::<_, Option<i64>>(0))? {
            leave_start_queue(tx, item)?;
        }
    }
    Ok(())
}

/// Whoever ends a Dispatch may be late: another process has ended it, or the item has been
/// dispatched again.
fn was_open(changed: usize, id: &str) -> Result<(), StoreError> {
    if changed == 0 {
        return Err(StoreError::DispatchOver(id.to_string()));
    }
    Ok(())
}

pub(super) fn end_dispatch(
    tx: &Transaction<'_>,
    id: &str,
    end: &DispatchEnd,
) -> Result<(), StoreError> {
    let reason = match end {
        DispatchEnd::NotStarted(reason) => Some(reason),
        DispatchEnd::Withdrawn | DispatchEnd::Replaced | DispatchEnd::Stopped(_) => None,
    };
    let ended = tx.execute(
        "UPDATE dispatch SET ended_at = ?2, outcome = ?3, reason = ?4
         WHERE id = ?1 AND ended_at IS NULL",
        params![id, now_rfc3339(), end.as_str(), reason],
    )?;
    was_open(ended, id)?;
    // Nobody will say here any more that the agent has its answer.
    tx.execute(
        "UPDATE item SET agent_waiting_since = NULL
         WHERE id = (SELECT item_id FROM dispatch WHERE id = ?1)
           AND agent_waiting_since IS NOT NULL",
        [id],
    )?;
    // The Hub may not have been reached since. An agent would start for nothing.
    tx.execute(
        "DELETE FROM outgoing_message WHERE id = ?1 AND NOT refused",
        [id],
    )?;
    Ok(())
}

/// End a Dispatch whose work there is over, and have the Machine hear of it. With `save`, it is
/// to tell how far the work has come once its agent is gone. Whoever has committed that has to
/// call `live_connection::wake`.
pub(super) fn stop_dispatch(
    tx: &Transaction<'_>,
    item: &Item,
    open: &Dispatch,
    reason: StopReason,
    save: bool,
) -> Result<(), StoreError> {
    end_dispatch(tx, &open.id, &DispatchEnd::Stopped(reason))?;
    // The Machine may know of the Dispatch even if the Hub has not confirmed its `start` message.
    // If it does not, it ignores this.
    let Some(board) = shared_board(tx, item.board_id)? else {
        return Ok(());
    };
    let stop = StopPayload {
        format: MESSAGE_FORMAT,
        key: item.key.clone(),
        dispatch: open.id.clone(),
        reason,
        save,
    };
    let message = NewMessage {
        board: &board.hub_id,
        to: &open.machine_id,
        kind: STOP,
        payload: serde_json::to_value(stop)?,
        file: None,
    };
    send_in_tx(tx, &message)?;
    if save {
        let await_it = "UPDATE dispatch SET awaits_last = 1 WHERE id = ?1";
        tx.execute(await_it, [&open.id])?;
    }
    Ok(())
}

/// An item that is Done or cancelled is not at another Machine any more, which stops its agent
/// and cleans up. Nobody needs what was saved of its work either. This is called for every change
/// of a status.
pub(super) fn end_with_item(
    tx: &Transaction<'_>,
    item: &Item,
    to: Status,
) -> Result<(), StoreError> {
    let reason = match to {
        Status::Done => StopReason::Done,
        Status::Cancelled => StopReason::Cancelled,
        _ => return Ok(()),
    };
    progress_is_over(tx, item.id)?;
    match open_dispatch(tx, item.id)? {
        Some(open) => stop_dispatch(tx, item, &open, reason, false),
        None => Ok(()),
    }
}

/// Refuse what is not possible while the item is at another Machine.
pub(super) fn guard_not_dispatched(conn: &Connection, item: &Item) -> Result<(), StoreError> {
    match open_dispatch(conn, item.id)? {
        Some(open) => Err(StoreError::Dispatched {
            key: item.key.clone(),
            machine: open.machine,
        }),
        None => Ok(()),
    }
}

/// Refuse to take an item off its board while another computer counts on it.
pub(super) fn guard_may_leave_board(conn: &Connection, item: &Item) -> Result<(), StoreError> {
    guard_not_dispatched(conn, item)?;
    match received_dispatch(conn, item.id)? {
        Some(received) if !received.step.is_over() => {
            Err(StoreError::DecidedElsewhere(item.key.clone()))
        }
        _ => Ok(()),
    }
}

/// On the Main Machine.
impl Handling<'_> {
    /// Dispatch a Ready item: write the `start` message, record the Dispatch, assign the item to
    /// the Machine, and have it always worked on in a worktree of its own. As with an agent that
    /// is started here, the item also remembers its Base Branch.
    ///
    /// Refused if the item is worked on here, or is at a Machine already.
    pub fn dispatch(&self, new: NewDispatch<'_>) -> Result<Dispatch, StoreError> {
        let NewDispatch { start, .. } = new;
        let tx = &self.0;
        let item = query_item(tx, new.board_id, &start.key)?
            .ok_or_else(|| StoreError::ItemNotFound(start.key.clone()))?;
        if item.archived_at.is_some() {
            return Err(StoreError::ItemArchived(item.key));
        }
        if item.status != Status::Ready {
            return Err(StoreError::ItemNotReady(item.column()));
        }
        if let Some(agent) = item.linked_to() {
            let agent = agent.to_string();
            return Err(StoreError::WorkedOnHere {
                key: item.key,
                agent,
            });
        }
        let (Some(board), Some(hub)) = (shared_board(tx, new.board_id)?, hub_link(tx)?) else {
            return Err(StoreError::BoardNotShared(item.key));
        };
        let Some(machine) = hub.machine(new.machine) else {
            let registered = hub.machines.iter().map(|machine| machine.name.clone());
            return Err(StoreError::MachineNotRegistered {
                name: new.machine.to_string(),
                registered: registered.collect(),
            });
        };

        match (open_dispatch(tx, item.id)?, new.replaces) {
            (None, None) => {}
            (Some(open), Some(old)) if open.id == old => {
                end_dispatch(tx, old, &DispatchEnd::Replaced)?;
            }
            (None, Some(old)) => return Err(StoreError::DispatchOver(old.to_string())),
            (Some(_), _) => guard_not_dispatched(tx, &item)?,
        }
        // What the queue gives to another Machine is assigned to it, or the queue has chosen it.
        let is_chosen = new.turn.is_some() && item.machine.is_none();
        end_queued_start(tx, &item, new.turn)?;
        goes_on_at(tx, item.id, &machine.name)?;
        let now = now_rfc3339();
        if is_chosen {
            assign_chosen(tx, &item, &machine.name, &now)?;
        } else {
            assign_in_tx(tx, &item, Some(&machine.name), &now)?;
        }
        mark_always_worktree(tx, new.board_id, &item.key, true)?;
        let base = &start.base;
        tx.execute(
            "UPDATE item SET base_branch = ?1 WHERE id = ?2",
            params![base.branch, item.id],
        )?;
        let message = NewMessage {
            board: &board.hub_id,
            to: &machine.id,
            kind: START,
            payload: serde_json::to_value(start)?,
            file: new.file,
        };
        let id = send_in_tx(tx, &message)?;
        tx.execute(
            "INSERT INTO dispatch
               (id, item_id, machine_id, machine, base_branch, base_commit, dispatched_at,
                is_chosen)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7,
                     ?8 OR EXISTS (SELECT 1 FROM dispatch WHERE id = ?9 AND is_chosen))",
            params![
                id,
                item.id,
                machine.id,
                machine.name,
                base.branch,
                base.commit,
                now,
                is_chosen,
                new.replaces
            ],
        )?;
        open_dispatch(tx, item.id)?.ok_or(StoreError::DispatchOver(id))
    }

    /// The Machine has said that the agent is at work.
    pub fn dispatch_started(&self, id: &str) -> Result<(), StoreError> {
        let changed = self.0.execute(
            "UPDATE dispatch SET started_at = COALESCE(started_at, ?2)
             WHERE id = ?1 AND ended_at IS NULL",
            params![id, now_rfc3339()],
        )?;
        was_open(changed, id)
    }

    /// A Completion Report has come. The Dispatch goes on: a Rework belongs to it as well.
    pub fn dispatch_reported(&self, id: &str) -> Result<(), StoreError> {
        let changed = self.0.execute(
            "UPDATE dispatch SET reported_at = ?2, started_at = COALESCE(started_at, ?2),
                                 rework = NULL, rework_message = NULL, reworks_sent = 0,
                                 rework_problem = NULL
             WHERE id = ?1 AND ended_at IS NULL",
            params![id, now_rfc3339()],
        )?;
        was_open(changed, id)
    }

    /// End a Dispatch, after which the item can be dispatched again. If the Hub does not have
    /// its `start` message yet, that is not sent any more. The item stays assigned, and goes on
    /// having a worktree of its own.
    ///
    /// Moving the item to Done or cancelling it does this as well, and tells the Machine.
    pub fn end_dispatch(&self, id: &str, end: &DispatchEnd) -> Result<(), StoreError> {
        end_dispatch(&self.0, id, end)
    }

    /// The Dispatch that a message to the Main Machine belongs to, if that is not over and the
    /// message is from its Machine.
    pub fn current_dispatch(&self, message: &Incoming) -> Result<Option<Dispatch>, StoreError> {
        let mut stmt = self.0.prepare_cached(&format!(
            "{OPEN} AND d.id = ?1 AND d.machine_id = ?2 AND i.key = COALESCE(?3, i.key)
               AND i.board_id = (SELECT board_id FROM shared_board WHERE hub_board_id = ?4)"
        ))?;
        let values = params![
            message.dispatch(),
            message.from,
            message.key(),
            message.board
        ];
        Ok(stmt.query_row(values, map_dispatch).optional()?)
    }
}

/// On the Machine that an item is dispatched to.
impl Handling<'_> {
    /// Record what a `start` message has brought. It takes the place of an earlier Dispatch of
    /// the same item, and has the item of this computer from it. The same message a second time
    /// changes nothing.
    ///
    /// `None` if the message does not contain what the protocol says, which the Main Machine
    /// has to hear.
    pub fn receive_start(
        &self,
        message: &Incoming,
    ) -> Result<Option<ReceivedDispatch>, StoreError> {
        let Ok(StartPayload { key, .. }) = serde_json::from_value(message.payload.clone()) else {
            return Ok(None);
        };
        let tx = &self.0;
        let known = "SELECT 1 FROM received_dispatch WHERE id = ?1";
        if !tx.prepare_cached(known)?.exists([&message.id])? {
            let now = now_rfc3339();
            let before: Option<(String, Option<i64>)> = tx
                .query_row(
                    "UPDATE received_dispatch SET superseded_at = ?3
                     WHERE hub_board_id = ?1 AND key = ?2 AND superseded_at IS NULL
                     RETURNING id, item_id",
                    params![message.board, key, now],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((dispatch, _)) = &before {
                withdraw_replaceable(tx, dispatch)?;
            }
            tx.execute(
                "INSERT INTO received_dispatch
                   (id, hub_board_id, main_machine, key, payload, file, item_id, step, received_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'waiting', ?8)",
                params![
                    message.id,
                    message.board,
                    message.from,
                    key,
                    message.payload.to_string(),
                    message.file,
                    before.and_then(|(_, item)| item),
                    now,
                ],
            )?;
        }
        first_received(tx, "id = ?1", &message.id)
    }

    /// Record which item on the board of this computer a Dispatch is about.
    pub fn set_received_item(&self, id: &str, item_id: i64) -> Result<(), StoreError> {
        let changed = self.0.execute(
            "UPDATE received_dispatch SET item_id = ?2 WHERE id = ?1 AND superseded_at IS NULL",
            params![id, item_id],
        )?;
        was_open(changed, id)
    }

    /// Record how far a Dispatch has come, unless it is over.
    ///
    /// Once it has ended, its agent is not started any more. That one has started or not goes
    /// together with what the Start Queue does with the item, see `received`.
    pub fn set_received_step(&self, id: &str, step: ReceivedStep) -> Result<(), StoreError> {
        set_received_step(&self.0, id, step)
    }

    /// The Dispatch that a message from the Main Machine belongs to, if that is the last one of
    /// its item, is not over, and came from the same Machine.
    pub fn current_received(
        &self,
        message: &Incoming,
    ) -> Result<Option<ReceivedDispatch>, StoreError> {
        let last = first_received(
            &self.0,
            "id = ?1 AND superseded_at IS NULL",
            &message.dispatch(),
        )?;
        Ok(last.filter(|last| {
            !last.step.is_over()
                && (&last.main_machine, &last.board) == (&message.from, &message.board)
                && message.key().is_none_or(|key| key == last.start.key)
        }))
    }
}

impl Handling<'_> {
    /// Whether the message belongs to the Dispatch that counts now for its item, or is about no
    /// Dispatch. What an earlier one or another Machine still sends must not have an effect.
    ///
    /// Whoever needs that Dispatch gets it from [`Self::current_dispatch`] on the Main Machine
    /// and from [`Self::current_received`] on the other one.
    pub fn is_current(&self, message: &Incoming) -> Result<bool, StoreError> {
        if message.kind == START {
            // Only the Main Machine of a board that this computer has joined gives it work.
            let joined = "SELECT 1 FROM joined_board
                          WHERE hub_board_id = ?1 AND main_machine_id = ?2";
            let is_ours = self
                .0
                .prepare_cached(joined)?
                .exists([&message.board, &message.from])?;
            let known = "SELECT 1 FROM received_dispatch WHERE id = ?1";
            let is_new = !self.0.prepare_cached(known)?.exists([&message.id])?;
            return Ok(is_ours && (is_new || self.current_received(message)?.is_some()));
        }
        if message.dispatch().is_none() {
            // About an item, only the answer to a message without a Dispatch has none.
            return Ok(message.key().is_none() || message.kind == NOT_UNDERSTOOD);
        }
        Ok(if self.is_main_machine(&message.board)? {
            self.current_dispatch(message)?.is_some()
        } else {
            self.current_received(message)?.is_some()
        })
    }
}

impl Store {
    /// The Dispatch of an item that is not over. `None` if the item is not at another Machine.
    pub fn open_dispatch(&self, item_id: i64) -> Result<Option<Dispatch>, StoreError> {
        open_dispatch(&self.conn, item_id)
    }

    /// All of a board that are not over, by the ids of their items.
    pub fn open_dispatches(&self, board_id: i64) -> Result<HashMap<i64, Dispatch>, StoreError> {
        let mut stmt = self
            .conn
            .prepare_cached(&format!("{OPEN} AND i.board_id = ?1"))?;
        let open = stmt.query_map([board_id], map_dispatch)?;
        let by_item = open.map(|dispatch| dispatch.map(|dispatch| (dispatch.item_id, dispatch)));
        Ok(by_item.collect::<rusqlite::Result<_>>()?)
    }

    /// The last Dispatch that has brought an item of this computer here, which may be over.
    /// `None` if the item was made here.
    pub fn received_dispatch(&self, item_id: i64) -> Result<Option<ReceivedDispatch>, StoreError> {
        received_dispatch(&self.conn, item_id)
    }

    /// Whether the Main Machine of its board has dispatched an item to this computer. That
    /// Machine reviews, accepts and merges it, and notifies the human, also once the Dispatch is
    /// over.
    pub fn is_received(&self, item_id: i64) -> Result<bool, StoreError> {
        let received = "SELECT 1 FROM received_dispatch WHERE item_id = ?1";
        Ok(self.conn.prepare_cached(received)?.exists([item_id])?)
    }

    /// Refuse to accept or merge an item here that [`Self::is_received`].
    pub fn guard_decided_here(&self, item: &Item) -> Result<(), StoreError> {
        if self.is_received(item.id)? {
            return Err(StoreError::DecidedElsewhere(item.key.clone()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::Path;
    use std::sync::Barrier;
    use std::thread;

    use serde_json::{Value, json};

    use crate::domain::dispatch::tests::example;
    use crate::domain::{AgentStatus, Board};
    use crate::store::migrations;
    use crate::store::sqlite::delete_board::tests::contents;
    use crate::store::sqlite::test_support::*;
    use crate::store::{AgentStateUpdate, NewJoin, NewQueuedStart};
    use crate::test_dispatch::{self, TestDispatch};

    /// What the Main Machine writes for the item `key`.
    fn start(key: &str) -> StartPayload {
        let mut start: StartPayload = serde_json::from_value(example()).expect("the example");
        start.key = key.to_string();
        start
    }

    fn new_dispatch<'a>(board: &Board, start: &'a StartPayload) -> NewDispatch<'a> {
        NewDispatch {
            board_id: board.id,
            machine: "mini",
            start,
            file: None,
            replaces: None,
            turn: None,
        }
    }

    fn dispatch(store: &mut Store, new: NewDispatch<'_>) -> Result<Dispatch, StoreError> {
        store.in_one_transaction(|handling| handling.dispatch(new))
    }

    /// The Main Machine `mac` of a Shared Board with a Ready item.
    fn main_machine(mut store: Store) -> (Store, Board, String) {
        connect_as(&mut store, "mac");
        let board = board(&mut store);
        store.share_board(board.id, "b_1").expect("share");
        let key = ready_item(&mut store, board.id);
        (store, board, key)
    }

    fn end(store: &mut Store, id: &str, end: DispatchEnd) -> Result<(), StoreError> {
        store.in_one_transaction(|handling| handling.end_dispatch(id, &end))
    }

    fn item(store: &Store, board: &Board, key: &str) -> Item {
        let item = store.get_item(board.id, key).expect("look up");
        item.expect("the item")
    }

    /// `outcome: reason` of every Dispatch so far, `open` for one that is not over.
    fn outcomes(store: &Store) -> Vec<String> {
        let select = "SELECT COALESCE(outcome, 'open') || COALESCE(': ' || reason, '')
                      FROM dispatch ORDER BY seq";
        let mut stmt = store.conn.prepare(select).expect("the table");
        let outcomes = stmt.query_map([], |row| row.get(0)).expect("read");
        outcomes.collect::<rusqlite::Result<_>>().expect("read")
    }

    fn message(kind: &str, from: &str, payload: Value) -> Incoming {
        Incoming {
            id: "message".to_string(),
            board: "b_1".to_string(),
            from: from.to_string(),
            kind: kind.to_string(),
            sent_at: now_rfc3339(),
            payload,
            ..Incoming::default()
        }
    }

    fn start_message(id: &str, key: &str) -> Incoming {
        let payload = serde_json::to_value(start(key)).expect("write");
        Incoming {
            id: id.to_string(),
            file: Some("the bundle".to_string()),
            ..message(START, "m_mac", payload)
        }
    }

    fn receive(store: &mut Store, message: &Incoming) -> Option<ReceivedDispatch> {
        let received = store.in_one_transaction(|handling| handling.receive_start(message));
        received.expect("receive")
    }

    fn is_current(store: &mut Store, message: &Incoming) -> bool {
        let is_current = store.in_one_transaction(|handling| handling.is_current(message));
        is_current.expect("look up")
    }

    /// The Dispatches whose agent has to be started here, in the order in which they came.
    fn waiting(store: &Store) -> Vec<String> {
        let waiting = "SELECT id FROM received_dispatch
                       WHERE step = 'waiting' AND superseded_at IS NULL ORDER BY seq";
        let mut waiting = store.conn.prepare(waiting).expect("prepare");
        let waiting = waiting.query_map([], |row| row.get(0)).expect("query");
        waiting.collect::<rusqlite::Result<_>>().expect("ids")
    }

    #[test]
    fn a_database_from_before_dispatches_gets_the_tables_and_keeps_the_rest() {
        let (mut store, board, key) = main_machine(store());
        let tables = "DROP TABLE dispatch; DROP TABLE received_dispatch; PRAGMA user_version = 39;";
        store.conn.execute_batch(tables).expect("v39");
        migrations::migrate(&store.conn).expect("upgrade");
        let version = migrations::schema_version(&store.conn).expect("version");
        assert_eq!(version, migrations::SCHEMA_VERSION);
        assert_eq!(store.open_dispatches(board.id).expect("list").len(), 0);
        dispatch(&mut store, new_dispatch(&board, &start(&key))).expect("dispatch");
    }

    #[test]
    fn a_dispatch_is_a_message_a_record_and_an_assignment() {
        let (mut store, board, key) = main_machine(store());
        let other = ready_item(&mut store, board.id);
        let start = start(&key);
        let new = NewDispatch {
            file: Some("the bundle"),
            ..new_dispatch(&board, &start)
        };
        let made = dispatch(&mut store, new).expect("dispatch");

        let messages = store.outgoing_messages().expect("list");
        let [message] = messages.as_slice() else {
            panic!("one message: {messages:?}");
        };
        assert_eq!((&message.id, message.kind.as_str()), (&made.id, START));
        assert_eq!(
            (message.board.as_str(), message.to.as_str()),
            ("b_1", "m_mini")
        );
        assert_eq!(message.file.as_deref(), Some("the bundle"));
        let written: StartPayload = serde_json::from_str(&message.payload).expect("read");
        assert_eq!(written, start);
        let moved = item(&store, &board, &key);
        assert_eq!(moved.machine.as_deref(), Some("mini"));
        assert_eq!(moved.base_branch.as_deref(), Some("main"));
        assert!(moved.always_worktree && moved.status == Status::Ready);

        assert_eq!((made.item_id, &made.base), (moved.id, &start.base));
        assert_eq!(
            (made.machine_id.as_str(), made.machine.as_str()),
            ("m_mini", "mini")
        );
        assert!(made.is_starting() && made.reported_at.is_none());
        let open = |store: &Store| store.open_dispatch(moved.id).expect("look up");
        assert_eq!(open(&store), Some(made.clone()));
        let id = made.id.as_str();
        store
            .in_one_transaction(|handling| handling.dispatch_started(id))
            .expect("started");
        let started = open(&store).expect("open");
        assert!(!started.is_starting() && started.reported_at.is_none());
        // A report does not end it, nor does a second one after a Rework.
        for _ in 0..2 {
            store
                .in_one_transaction(|handling| handling.dispatch_reported(id))
                .expect("reported");
        }
        let reported = open(&store).expect("still open");
        assert!(reported.reported_at.is_some() && reported.started_at == started.started_at);
        let all = store.open_dispatches(board.id).expect("list");
        assert_eq!(all, HashMap::from([(moved.id, reported)]));
        let other = item(&store, &board, &other);
        assert_eq!(store.open_dispatch(other.id).expect("look up"), None);
        assert!(!other.always_worktree && other.machine.is_none());
    }

    /// Whatever goes wrong with one part, and whenever the process is killed.
    #[test]
    fn nothing_is_left_of_a_dispatch_that_fails() {
        let (mut store, board, key) = main_machine(store());
        let before = contents(&store);
        let start = start(&key);
        let new = new_dispatch(&board, &start);
        for part in [
            "INSERT ON outgoing_message",
            "INSERT ON dispatch",
            "UPDATE OF machine ON item",
            "UPDATE OF always_worktree ON item",
        ] {
            let trigger = format!(
                "CREATE TEMP TRIGGER fails BEFORE {part} BEGIN SELECT RAISE(ABORT, 'full'); END"
            );
            store.conn.execute_batch(&trigger).expect(part);
            let failed = dispatch(&mut store, new);
            assert!(matches!(failed, Err(StoreError::Sqlite(_))), "{part}");
            store.conn.execute_batch("DROP TRIGGER fails").expect(part);
            assert_eq!(contents(&store), before, "{part}");
        }

        let mut long = start.clone();
        long.item.description = Some("x".repeat(300 * 1024));
        let failed = dispatch(&mut store, new_dispatch(&board, &long));
        assert!(matches!(failed, Err(StoreError::MessageTooLong { .. })));
        assert_eq!(contents(&store), before);
        // What the caller does next belongs to it as well.
        let failed: Result<(), _> = store.in_one_transaction(|handling| {
            handling.dispatch(new)?;
            Err(StoreError::NoItemsToMove)
        });
        assert!(matches!(failed, Err(StoreError::NoItemsToMove)));
        assert_eq!(contents(&store), before);

        dispatch(&mut store, new).expect("dispatch");
        assert_eq!(outcomes(&store), ["open"]);
    }

    #[test]
    fn only_one_of_two_processes_dispatches_an_item() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("scrum.db");
        let (mut store, board, first) = main_machine(Store::open(&path).expect("open"));
        let mut keys = vec![first];
        keys.extend((0..4).map(|_| ready_item(&mut store, board.id)));
        for key in &keys {
            let both = Barrier::new(2);
            let run = || {
                let mut store = Store::open(&path).expect("open again");
                let start = start(key);
                both.wait();
                dispatch(&mut store, new_dispatch(&board, &start))
            };
            let results = thread::scope(|scope| {
                let runs = [scope.spawn(run), scope.spawn(run)];
                runs.map(|run| run.join().expect("run"))
            });
            let refused = results.iter().filter_map(|result| result.as_ref().err());
            let refused: Vec<String> = refused.map(ToString::to_string).collect();
            assert_eq!(refused, [format!("{key} has been dispatched to mini")]);
        }
        assert_eq!(outcomes(&store), ["open"; 5]);
        assert_eq!(store.outgoing_messages().expect("list").len(), 5);

        // The database itself makes sure of it.
        let again = "INSERT INTO dispatch (id, item_id, machine_id, machine, base_branch,
                                           base_commit, dispatched_at)
                     SELECT 'again', item_id, machine_id, machine, base_branch, base_commit,
                            dispatched_at FROM dispatch LIMIT 1";
        let error = store.conn.execute(again, []).expect_err("the second one");
        assert!(error.to_string().contains("UNIQUE"), "{error}");
    }

    #[test]
    fn every_end_is_recorded_and_the_item_can_be_dispatched_again() {
        let (mut store, board, key) = main_machine(store());
        let start = start(&key);
        let new = new_dispatch(&board, &start);
        let ends = [
            DispatchEnd::NotStarted("no space left".to_string()),
            DispatchEnd::Withdrawn,
            DispatchEnd::Stopped(StopReason::TakenBack),
            DispatchEnd::Stopped(StopReason::Done),
            DispatchEnd::Stopped(StopReason::Cancelled),
        ];
        for how in ends {
            let made = dispatch(&mut store, new).expect("dispatch");
            end(&mut store, &made.id, how).expect("end");
            assert_eq!(store.open_dispatch(made.item_id).expect("look up"), None);
            // The Machine would start an agent for nothing.
            assert_eq!(store.outgoing_messages().expect("list"), []);
            let again = end(&mut store, &made.id, DispatchEnd::Withdrawn);
            assert!(matches!(again, Err(StoreError::DispatchOver(id)) if id == made.id));
            let late = store.in_one_transaction(|handling| handling.dispatch_started(&made.id));
            assert!(matches!(late, Err(StoreError::DispatchOver(_))));
            let late = store.in_one_transaction(|handling| handling.dispatch_reported(&made.id));
            assert!(matches!(late, Err(StoreError::DispatchOver(_))));
        }
        let first = dispatch(&mut store, new).expect("dispatch");
        let replacing = NewDispatch {
            replaces: Some(&first.id),
            ..new
        };
        let second = dispatch(&mut store, replacing).expect("replace");
        assert_ne!(first.id, second.id);
        let late = dispatch(&mut store, replacing);
        assert!(matches!(late, Err(StoreError::Dispatched { .. })));
        end(&mut store, &second.id, DispatchEnd::Withdrawn).expect("end");
        let late = dispatch(&mut store, replacing);
        assert!(matches!(late, Err(StoreError::DispatchOver(_))));
        let expected = [
            "not_started: no space left",
            "withdrawn",
            "taken_back",
            "done",
            "cancelled",
            "replaced",
            "withdrawn",
        ];
        assert_eq!(outcomes(&store), expected);
    }

    #[test]
    fn an_item_that_is_done_or_cancelled_is_at_no_machine() {
        let mut store = store();
        let board = board(&mut store);
        for (steps, expected) in [
            (&[Status::Review, Status::Done][..], "done"),
            (&[Status::Cancelled][..], "cancelled"),
        ] {
            let key = dispatched_to_mini(&mut store, &board).key;
            for status in steps {
                assert_eq!(outcomes(&store).last().expect("one"), "open");
                store.move_item(board.id, &key, *status).expect("move");
            }
            assert_eq!(outcomes(&store).last().expect("one"), expected);
            assert_eq!(
                item(&store, &board, &key).machine.as_deref(),
                Some("mini"),
                "the item says where it was done"
            );
            // The Machine cleans up when it hears of it.
            let sent = store.outgoing_messages().expect("list").pop();
            let sent = sent.expect("a message");
            assert_eq!((sent.kind.as_str(), sent.key), (STOP, Some(key)));
            assert!(
                sent.payload.contains(&format!("\"reason\":\"{expected}\"")),
                "{}",
                sent.payload
            );
        }
    }

    #[test]
    fn only_a_ready_item_that_nobody_works_on_is_dispatched() {
        let (mut store, board, key) = main_machine(store());
        let refused = |store: &mut Store, key: &str, machine: &str| {
            let start = start(key);
            let new = NewDispatch {
                machine,
                ..new_dispatch(&board, &start)
            };
            let error = dispatch(store, new).expect_err("refused");
            error.to_string()
        };
        let linked = item_in_review(&mut store, board.id, "linked").key;
        let error = refused(&mut store, &linked, "mini");
        assert!(error.contains("must be Ready"), "{error}");
        assert!(refused(&mut store, "S-9", "mini").contains("not found"));
        let error = refused(&mut store, &key, "attic");
        assert!(error.contains("no machine named attic"), "{error}");

        // An agent that is linked by hand may be at work whatever the status is.
        store
            .link_item(board.id, &key, None, Some("w1:p1"), None, Some("dev"))
            .expect("link");
        let error = refused(&mut store, &key, "mini");
        assert!(error.contains("linked to dev"), "{error}");
        store.unlink_item(board.id, &key).expect("unlink");

        let gone = ready_item(&mut store, board.id);
        store.archive_item(board.id, &gone).expect("archive");
        assert!(refused(&mut store, &gone, "mini").contains("archived"));

        store.unshare_board(board.id).expect("unshare");
        let error = refused(&mut store, &key, "mini");
        assert!(error.contains("is not shared"), "{error}");
        assert_eq!(outcomes(&store), [""; 0]);
    }

    /// The board would say that it waits for its turn, and then start it here.
    #[test]
    fn an_item_leaves_the_start_queue_when_it_is_dispatched() {
        let (mut store, board, key) = main_machine(store());
        let request = NewQueuedStart {
            agent: "claude",
            agent_args: None,
            limit: None,
        };
        let keys = [key.clone()];
        store.queue_starts(board.id, &keys, request).expect("queue");
        let queued = store.queued_start(&item(&store, &board, &key));
        let queued = queued.expect("look up").expect("queued");
        let start = start(&key);
        let at_turn = |turn| NewDispatch {
            turn: Some(turn),
            ..new_dispatch(&board, &start)
        };
        let error = dispatch(&mut store, at_turn(queued.id + 1)).expect_err("another turn");
        assert!(matches!(error, StoreError::LeftStartQueue(_)), "{error}");
        dispatch(&mut store, at_turn(queued.id)).expect("dispatch");
        let queued = store.queued_start(&item(&store, &board, &key));
        assert_eq!(queued.expect("look up"), None);
    }

    #[test]
    fn an_item_that_is_dispatched_stays_with_its_machine_and_on_its_board() {
        let mut store = store();
        let board = board(&mut store);
        let target = store.get_or_create_board("target", "Target", None);
        let target = target.expect("board");
        let dispatched = dispatched_to_mini(&mut store, &board);
        let key = dispatched.key.as_str();
        let one = [key.to_string()];
        let before = contents(&store);
        for refused in [
            store.assign_items(board.id, &one, Some("mac")),
            store.assign_items(board.id, &one, None),
            store.archive_item(board.id, key).map(|_| ()),
            store
                .transfer_item(board.id, target.id, key, false)
                .map(|_| ()),
        ] {
            let error = refused.expect_err("refused").to_string();
            assert_eq!(error, format!("{key} has been dispatched to mini"));
        }
        assert_eq!(contents(&store), before);
        // A copy is another item.
        let copy = store.transfer_item(board.id, target.id, key, true);
        let copy = copy.expect("copy");
        assert_eq!(store.open_dispatch(copy.id).expect("look up"), None);
        assert_eq!(store.open_dispatches(target.id).expect("list").len(), 0);
        assert_eq!(copy.machine.as_deref(), Some("mini"));

        end(
            &mut store,
            &dispatched.id,
            DispatchEnd::Stopped(StopReason::TakenBack),
        )
        .expect("take back");
        store.unlink_item(board.id, key).expect("unlink");
        store.assign_items(board.id, &one, None).expect("unassign");
        store
            .transfer_item(board.id, target.id, key, false)
            .expect("move");
        assert_eq!(outcomes(&store), ["taken_back"], "the history stays");
    }

    /// Before the other Machine has said that its agent started, one could start here.
    #[test]
    fn an_item_that_is_dispatched_is_not_started_here() {
        let (mut store, board, key) = main_machine(store());
        dispatch(&mut store, new_dispatch(&board, &start(&key))).expect("dispatch");
        let started = store.start_item_link(board.id, &key, "w1", "w1:p1", None, "dev");
        assert!(matches!(started, Err(StoreError::Dispatched { .. })));
        assert_eq!(item(&store, &board, &key).status, Status::Ready);
    }

    #[test]
    fn a_start_that_comes_twice_is_one_dispatch_and_a_new_one_takes_its_place() {
        let mut store = store();
        connect_as(&mut store, "mini");
        let board = board(&mut store);
        let key = ready_item(&mut store, board.id);
        let local = item(&store, &board, &key).id;
        assert!(!store.is_received(local).expect("look up"));

        let first = start_message("first", &key);
        let made = receive(&mut store, &first).expect("understood");
        assert_eq!(made.start, start(&key));
        assert_eq!(
            serde_json::to_value(&made.start).expect("write"),
            first.payload
        );
        assert_eq!(
            (
                made.id.as_str(),
                made.main_machine.as_str(),
                made.board.as_str()
            ),
            ("first", "m_mac", "b_1")
        );
        assert_eq!(made.file.as_deref(), Some("the bundle"));
        assert_eq!((made.step, made.item_id), (ReceivedStep::Waiting, None));
        store
            .in_one_transaction(|handling| {
                handling.set_received_item("first", local)?;
                handling.set_received_step("first", ReceivedStep::Started)
            })
            .expect("start");
        let started = ReceivedDispatch {
            step: ReceivedStep::Started,
            item_id: Some(local),
            ..made
        };
        assert_eq!(receive(&mut store, &first), Some(started.clone()));
        assert_eq!(
            store.received_dispatch(local).expect("look up"),
            Some(started)
        );
        assert!(waiting(&store).is_empty());

        // Another item, and the same one of another board, have nothing to do with it.
        receive(&mut store, &start_message("other", "S-9"));
        let elsewhere = Incoming {
            board: "b_2".to_string(),
            ..start_message("elsewhere", &key)
        };
        receive(&mut store, &elsewhere);
        let second = receive(&mut store, &start_message("second", &key)).expect("understood");
        assert_eq!(
            (second.step, second.item_id),
            (ReceivedStep::Waiting, Some(local))
        );
        assert_eq!(
            store.received_dispatch(local).expect("look up"),
            Some(second)
        );
        assert_eq!(waiting(&store), ["other", "elsewhere", "second"]);

        // The first one is void, also if it comes once more.
        assert!(receive(&mut store, &first).is_some());
        let step = |store: &mut Store, id: &str, step| {
            store.in_one_transaction(|handling| handling.set_received_step(id, step))
        };
        let late = step(&mut store, "first", ReceivedStep::Reported);
        assert!(matches!(late, Err(StoreError::DispatchOver(id)) if id == "first"));
        let current = |store: &Store| store.received_dispatch(local).expect("look up");
        for next in [
            ReceivedStep::Started,
            ReceivedStep::Reported,
            // Because of a Rework.
            ReceivedStep::Started,
            ReceivedStep::Ended(StopReason::TakenBack),
        ] {
            step(&mut store, "second", next).expect("the next step");
            assert_eq!(current(&store).map(|it| it.step), Some(next));
        }
        let late = step(&mut store, "second", ReceivedStep::Started);
        assert!(matches!(late, Err(StoreError::DispatchOver(_))));
        step(&mut store, "other", ReceivedStep::NotStarted).expect("the next step");
        assert!(
            store.is_received(local).expect("look up"),
            "whatever became of it"
        );

        let mut broken = start_message("broken", &key);
        broken.payload["branch"] = json!(null);
        assert_eq!(receive(&mut store, &broken), None);
        assert_eq!(current(&store).map(|it| it.id), Some("second".to_string()));
    }

    #[test]
    fn the_main_machine_only_listens_to_the_dispatch_that_is_open() {
        let mut store = store();
        let board = board(&mut store);
        let first = dispatched_to_mini(&mut store, &board);
        let about = |dispatch: &TestDispatch| message("agent", "m_mini", dispatch.payload());
        let from_it = about(&first);
        assert!(is_current(&mut store, &from_it));
        let found = store.in_one_transaction(|handling| handling.current_dispatch(&from_it));
        assert_eq!(
            found.expect("look up").map(|it| it.id),
            Some(first.id.clone())
        );
        // Which commits a Machine lacks for a Dispatch does not say the item.
        let has = |dispatch: Value| {
            let payload = json!({ "format": 1, "commits": [], "dispatch": dispatch });
            message("has", "m_mini", payload)
        };
        assert!(is_current(&mut store, &has(json!(first.id))));

        let other_item = dispatched_to_mini(&mut store, &board);
        let mut mixed_up = about(&first);
        mixed_up.payload["key"] = json!(other_item.key);
        let mut unknown = about(&first);
        unknown.payload["dispatch"] = json!("another one");
        let mut unsaid = about(&first);
        unsaid.payload["dispatch"] = json!(null);
        let elsewhere = Incoming {
            board: "b_2".to_string(),
            ..about(&first)
        };
        let by_another = message("agent", "m_air", first.payload());
        for wrong in [&mixed_up, &unknown, &unsaid, &elsewhere, &by_another] {
            assert!(!is_current(&mut store, wrong), "{wrong:?}");
        }
        // Nobody dispatches anything to the Main Machine.
        assert!(!is_current(&mut store, &start_message("start", "S-1")));
        // These belong to none.
        assert!(is_current(&mut store, &has(json!(null))));
        let about_none = Incoming {
            kind: NOT_UNDERSTOOD.to_string(),
            ..unsaid.clone()
        };
        assert!(is_current(&mut store, &about_none));

        end(&mut store, &first.id, DispatchEnd::Withdrawn).expect("end");
        assert!(!is_current(&mut store, &from_it) && is_current(&mut store, &about(&other_item)));
        store.unlink_item(board.id, &first.key).expect("unlink");
        let ready = store.move_item(board.id, &first.key, Status::Ready);
        ready.expect("ready");
        let second = dispatch(&mut store, new_dispatch(&board, &start(&first.key)));
        let second = TestDispatch {
            id: second.expect("dispatch").id,
            ..first.clone()
        };
        assert!(!is_current(&mut store, &from_it) && is_current(&mut store, &about(&second)));
    }

    #[test]
    fn the_other_machine_only_listens_to_the_last_dispatch_of_an_item() {
        let mut store = store();
        connect_as(&mut store, "mini");
        let board = board(&mut store);
        let shop = NewJoin {
            hub_id: "b_1",
            slug: "shop",
            name: "Shop",
            main_machine_id: "m_mac",
            main_machine: "mac",
        };
        store
            .join_board(Some(board.id), Path::new("/code/shop"), shop)
            .expect("join");
        let about = |id: &str| {
            let payload = json!({ "format": 1, "key": "S-1", "dispatch": id });
            message("prompt", "m_mac", payload)
        };
        let [first, second] = ["first", "second"].map(|id| start_message(id, "S-1"));
        assert!(!is_current(&mut store, &about("first")), "it never came");
        assert!(is_current(&mut store, &first), "it is new");
        for wrong in [("b_2", "m_mac"), ("b_1", "m_air")] {
            let unasked = Incoming {
                board: wrong.0.to_string(),
                from: wrong.1.to_string(),
                ..first.clone()
            };
            assert!(!is_current(&mut store, &unasked), "{wrong:?}");
        }
        receive(&mut store, &first);
        assert!(is_current(&mut store, &about("first")) && is_current(&mut store, &first));

        let mut mixed_up = about("first");
        mixed_up.payload["key"] = json!("S-2");
        let elsewhere = Incoming {
            board: "b_2".to_string(),
            ..about("first")
        };
        let by_another = Incoming {
            from: "m_air".to_string(),
            ..about("first")
        };
        for wrong in [mixed_up, elsewhere, by_another] {
            assert!(!is_current(&mut store, &wrong), "{wrong:?}");
        }

        receive(&mut store, &second);
        assert!(!is_current(&mut store, &about("first")) && !is_current(&mut store, &first));
        assert!(is_current(&mut store, &about("second")));
        for over in [
            ReceivedStep::NotStarted,
            ReceivedStep::Ended(StopReason::Done),
        ] {
            let id = format!("{over:?}");
            receive(&mut store, &start_message(&id, "S-1"));
            assert!(is_current(&mut store, &about(&id)));
            store
                .in_one_transaction(|handling| handling.set_received_step(&id, over))
                .expect("end");
            assert!(!is_current(&mut store, &about(&id)), "{id}");
        }
    }

    /// Its agent is not among those that Herdr lists here, which says nothing about it.
    #[test]
    fn a_sync_leaves_an_item_alone_while_it_is_at_another_machine() {
        let mut store = store();
        let board = board(&mut store);
        let dispatched = dispatched_to_mini(&mut store, &board);
        let away = item(&store, &board, &dispatched.key);
        assert_eq!(away.agent_name.as_deref(), Some(test_dispatch::AGENT));
        // A sync leaves every link alone for the first seconds.
        let age = "UPDATE item SET updated_at = '2026-12-01T00:00:00Z'";
        store.conn.execute(age, []).expect("age");
        // An agent of this computer may have the same name.
        let same_name = AgentStateUpdate {
            pane_id: Some("w5:p1".to_string()),
            agent_name: Some(test_dispatch::AGENT.to_string()),
            status: AgentStatus::Blocked,
        };
        let before = contents(&store);
        for agents in [&[][..], &[same_name][..]] {
            let changes = store.apply_agent_states(board.id, agents).expect("sync");
            assert_eq!(changes.len(), 0);
        }
        link_in_session(&store, away.id, ELSEWHERE);
        assert_eq!(store.awaited_sessions().expect("list"), [""; 0]);
        let elsewhere = ELSEWHERE.expect("a session");
        let changes = store
            .apply_gone_session(board.id, elsewhere, crate::domain::DEFAULT_TEST_LIMIT)
            .expect("sync");
        assert_eq!(changes.len(), 0);
        link_in_session(&store, away.id, None);
        assert_eq!(contents(&store), before);

        // Without a Dispatch, a link is about an agent of this computer, as ever.
        end(&mut store, &dispatched.id, DispatchEnd::Withdrawn).expect("end");
        let changes = store.apply_agent_states(board.id, &[]).expect("sync");
        assert_eq!(changes.len(), 1);
        assert_eq!(item(&store, &board, &dispatched.key).status, Status::Review);
    }

    #[test]
    fn a_dispatch_is_in_a_copy_and_keeps_the_board_from_being_deleted() {
        let temp = tempfile::tempdir().expect("tempdir");
        let mut store = store();
        let board = board(&mut store);
        let dispatched = dispatched_to_mini(&mut store, &board);
        let copy = store.copy_of_board(board.id).expect("copy");
        let path = temp.path().join("copy.db");
        std::fs::write(&path, &copy.database).expect("write");
        let copied = Store::open(&path).expect("open the copy");
        let open = |store: &Store| store.open_dispatches(board.id).expect("list");
        assert_eq!((open(&copied).len(), open(&copied)), (1, open(&store)));

        // An item can lose its link while its agent goes on elsewhere.
        store
            .unlink_item(board.id, &dispatched.key)
            .expect("unlink");
        store.unshare_board(board.id).expect("unshare");
        let error = store.guard_board_unused(&board).expect_err("in use");
        assert!(
            error.to_string().contains("S-1: dispatched to mini"),
            "{error}"
        );
        end(&mut store, &dispatched.id, DispatchEnd::Withdrawn).expect("end");
        let version = store.data_version().expect("version");
        assert!(store.delete_board(&board, version).expect("delete"));
        assert_eq!(outcomes(&store), [""; 0]);
    }

    #[test]
    fn an_item_from_another_machine_stays_on_its_board_until_the_dispatch_is_over() {
        let mut store = store();
        let board = board(&mut store);
        let target = store.get_or_create_board("target", "Target", None);
        let target = target.expect("board");
        let received = received_from_mac(&mut store, &board);
        let key = received.key.as_str();
        store.unlink_item(board.id, key).expect("unlink");
        for refused in [
            store.archive_item(board.id, key).map(|_| ()),
            store
                .transfer_item(board.id, target.id, key, false)
                .map(|_| ()),
        ] {
            assert!(matches!(refused, Err(StoreError::DecidedElsewhere(it)) if it == key));
        }
        let error = store.guard_board_unused(&board).expect_err("in use");
        assert!(
            error
                .to_string()
                .contains("S-1: dispatched to this computer"),
            "{error}"
        );
        let copy = store.transfer_item(board.id, target.id, key, true);
        assert!(!store.is_received(copy.expect("copy").id).expect("look up"));

        let over = ReceivedStep::Ended(StopReason::Done);
        store
            .in_one_transaction(|handling| handling.set_received_step(&received.id, over))
            .expect("end");
        store.archive_item(board.id, key).expect("archive");
        let version = store.data_version().expect("version");
        assert!(store.delete_board(&board, version).expect("delete"));
        let left = &contents(&store)["received_dispatch"];
        assert_eq!(left, &[""; 0]);
    }

    /// The items that the tests of others begin with are what the methods here make.
    #[test]
    fn the_fixtures_are_what_a_real_dispatch_leaves() {
        // What does not depend on the time, on the id or on who made the item.
        let rows = |store: &Store, table: &str| -> Vec<String> {
            let ids = |text: String, id: &str| text.replace(id, "ID");
            let id: String = store
                .conn
                .query_row(&format!("SELECT id FROM {table}"), [], |row| row.get(0))
                .expect("one dispatch");
            let columns = match table {
                "dispatch" => {
                    "id, item_id, machine_id, machine, base_branch, base_commit,
                     started_at IS NULL, reported_at, outcome, reason"
                }
                _ => {
                    "id, hub_board_id, main_machine, key, payload, file, item_id, step,
                     stop_reason, superseded_at"
                }
            };
            let select = format!(
                "SELECT json_array({columns}) FROM {table}
                 UNION ALL
                 SELECT json_array(machine, always_worktree, base_branch) FROM item
                 UNION ALL
                 SELECT json_array(status, agent_name, from_status, to_status, note)
                 FROM item JOIN item_event ON item_id = item.id
                 WHERE '{table}' = 'dispatch' AND item_event.kind = 'started'"
            );
            let mut stmt = store.conn.prepare(&select).expect(table);
            let rows = stmt.query_map([], |row| row.get(0)).expect(table);
            rows.map(|row| ids(row.expect(table), &id)).collect()
        };

        let mut fixture = store();
        let demo = board(&mut fixture);
        let sent = dispatched_to_mini(&mut fixture, &demo);
        let (mut real, demo, _) = main_machine(store());
        let start: StartPayload = serde_json::from_value(sent.start()).expect("a start");
        let made = dispatch(&mut real, new_dispatch(&demo, &start)).expect("dispatch");
        real.in_one_transaction(|handling| handling.agent_has_started(&made, test_dispatch::AGENT))
            .expect("started");
        assert_eq!(rows(&fixture, "dispatch"), rows(&real, "dispatch"));

        let mut fixture = store();
        let demo = board(&mut fixture);
        let came = received_from_mac(&mut fixture, &demo);
        let mut real = store();
        connect_as(&mut real, "mini");
        let demo = board(&mut real);
        let key = ready_item(&mut real, demo.id);
        let local = item(&real, &demo, &key).id;
        let message = Incoming {
            id: came.id.clone(),
            ..message(START, "m_mac", came.start())
        };
        real.in_one_transaction(|handling| {
            handling.receive_start(&message)?;
            handling.set_received_item(&message.id, local)?;
            handling.set_received_step(&message.id, ReceivedStep::Started)
        })
        .expect("receive");
        real.set_always_worktree(demo.id, &key, true).expect("mark");
        real.record_base_branch(demo.id, &key, "main")
            .expect("record");
        assert_eq!(
            rows(&fixture, "received_dispatch"),
            rows(&real, "received_dispatch")
        );
    }

    /// An example of both fixtures: the two computers agree on the item.
    #[test]
    fn both_machines_know_the_same_dispatch() {
        let (mut mac, mut mini) = (store(), store());
        let shared = board(&mut mac);
        let sent = dispatched_to_mini(&mut mac, &shared);
        let local = board(&mut mini);
        let came = received_from_mac(&mut mini, &local);
        assert_eq!(sent, came);
        let there = item(&mini, &local, &came.key);
        let here = item(&mac, &shared, &sent.key);
        assert_eq!(
            (there.status, here.status),
            (Status::InProgress, Status::InProgress)
        );
        assert_eq!(there.pane_id.as_deref(), Some(test_dispatch::PANE));
        let open = mac.open_dispatch(here.id).expect("look up").expect("open");
        let received = mini.received_dispatch(there.id).expect("look up");
        let received = received.expect("received");
        assert!(!open.is_starting() && received.step == ReceivedStep::Started);
        assert_eq!((open.id, open.base), (received.id, received.start.base));
    }
}
