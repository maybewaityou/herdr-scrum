//! Focus Requests: those that have arrived here and are still to be done, and those that this
//! computer has sent, with what has become of them.
//!
//! Whoever does one takes it out first, in a transaction of its own. So the focus moves once at
//! most, wherever a process is killed. None of this changes an item or its history.

use jiff::{SignedDuration, Timestamp};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use super::dispatches::first_received;
use super::error::StoreError;
use super::hand_over::item_by_id;
use super::hub::machine_name;
use super::messages::{Handling, REMEMBERED_FOR, send_in_tx};
use super::{Store, parse_rfc3339};
use crate::domain::dispatch::ReceivedStep;
use crate::domain::{
    ANSWER_MAY_TAKE, AskedFocus, AskedState, FOCUS, FOCUSED, FocusAnswerPayload, FocusEnd,
    FocusPayload, FocusProblem, FocusRequest, Item, MESSAGE_FORMAT, NOT_FOCUSED, NewMessage,
    NotFocused,
};

/// A clock that differs by less from what is on record was measured less exactly than that.
const SAME_CLOCK: SignedDuration = SignedDuration::from_millis(500);

/// What the Main Machine asks another Machine on behalf of the one that has asked it.
type OnBehalfOf<'a> = Option<&'a FocusRequest>;

fn time(row: &Row<'_>, column: &str) -> rusqlite::Result<Timestamp> {
    let text: String = row.get(column)?;
    // One that cannot be read is long over.
    Ok(parse_rfc3339(&text).unwrap_or_default())
}

fn map_request(row: &Row<'_>) -> rusqlite::Result<FocusRequest> {
    Ok(FocusRequest {
        id: row.get("id")?,
        board: row.get("hub_board_id")?,
        from: row.get("from_machine")?,
        key: row.get("key")?,
        dispatch: row.get("dispatch")?,
        expires_at: time(row, "expires_at")?,
    })
}

fn map_asked(row: &Row<'_>) -> rusqlite::Result<AskedFocus> {
    let state: String = row.get("state")?;
    let machine: Option<String> = row.get("machine")?;
    let code: Option<String> = row.get("code")?;
    let reason: Option<String> = row.get("reason")?;
    let reason = reason.unwrap_or_default();
    let state = match state.as_str() {
        "open" => AskedState::Open,
        "late" => AskedState::Late,
        "focused" => AskedState::Over(FocusEnd::Focused(machine.unwrap_or_default())),
        "not_focused" => {
            let why = NotFocused {
                code: code.unwrap_or_default(),
                reason,
            };
            AskedState::Over(FocusEnd::NotFocused(machine, why))
        }
        "not_understood" => AskedState::Over(FocusEnd::NotUnderstood),
        "not_sent" => AskedState::Over(FocusEnd::NotSent),
        "not_picked_up" => AskedState::Over(FocusEnd::NotPickedUp),
        // The table allows no other.
        _ => AskedState::Over(FocusEnd::Refused(reason)),
    };
    Ok(AskedFocus {
        id: row.get("id")?,
        to: row.get("to_machine")?,
        key: row.get("key")?,
        expires_at: time(row, "expires_at")?,
        state,
    })
}

fn asked(conn: &Connection, id: &str) -> Result<Option<AskedFocus>, StoreError> {
    let mut stmt = conn.prepare_cached("SELECT * FROM asked_focus WHERE id = ?1")?;
    Ok(stmt.query_row([id], map_asked).optional()?)
}

/// By how much the clock of this computer is ahead of that of the Hub, as far as is known.
fn clock_ahead(conn: &Connection) -> Result<Option<SignedDuration>, StoreError> {
    let mut stmt = conn.prepare_cached("SELECT clock_ahead_ms FROM hub")?;
    let ahead: Option<Option<i64>> = stmt.query_row([], |row| row.get(0)).optional()?;
    Ok(ahead.flatten().map(SignedDuration::from_millis))
}

/// What time it is now by the clock of the Hub. Before that was ever measured, the clock of this
/// computer has to do.
fn hub_time(conn: &Connection) -> Result<Timestamp, StoreError> {
    let ahead = clock_ahead(conn)?.unwrap_or_default();
    let now = Timestamp::now();
    Ok(now.checked_sub(ahead).unwrap_or(now))
}

/// Answer a request that has arrived here.
fn answer(
    tx: &Transaction<'_>,
    request: &FocusRequest,
    machine: Option<&str>,
    not_focused: Option<&NotFocused>,
) -> Result<(), StoreError> {
    let kind = match not_focused {
        None => FOCUSED,
        Some(_) => NOT_FOCUSED,
    };
    let payload = FocusAnswerPayload {
        format: MESSAGE_FORMAT,
        key: request.key.clone(),
        dispatch: request.dispatch.clone(),
        message: request.id.clone(),
        machine: machine.map(str::to_string),
        not_focused: not_focused.cloned(),
    };
    let message = NewMessage {
        board: &request.board,
        to: &request.from,
        kind,
        payload: serde_json::to_value(payload)?,
        file: None,
    };
    send_in_tx(tx, &message)?;
    Ok(())
}

/// Record how a request from here has ended. If the Main Machine has passed it on, the Machine
/// that has asked for it hears the same, unless there is nothing to say.
fn end(tx: &Transaction<'_>, id: &str, end: &FocusEnd) -> Result<(), StoreError> {
    let (state, machine, code, reason) = match end {
        FocusEnd::Focused(machine) => ("focused", Some(machine), None, None),
        FocusEnd::NotFocused(machine, why) => (
            "not_focused",
            machine.as_ref(),
            Some(&why.code),
            Some(&why.reason),
        ),
        FocusEnd::NotUnderstood => ("not_understood", None, None, None),
        FocusEnd::NotSent => ("not_sent", None, None, None),
        FocusEnd::NotPickedUp => ("not_picked_up", None, None, None),
        FocusEnd::Refused(why) => ("refused", None, None, Some(why)),
    };
    tx.execute(
        "UPDATE asked_focus SET state = ?2, machine = ?3, code = ?4, reason = ?5 WHERE id = ?1",
        params![id, state, machine, code, reason],
    )?;

    let passed_on = tx.query_row(
        "SELECT to_machine, hub_board_id, key, expires_at, for_message AS id,
                for_machine AS from_machine, NULL AS dispatch
         FROM asked_focus WHERE id = ?1 AND for_message IS NOT NULL",
        [id],
        |row| Ok((row.get::<_, String>("to_machine")?, map_request(row)?)),
    );
    let Some((asked, request)) = passed_on.optional()? else {
        return Ok(());
    };
    let name = machine_name(tx, &asked)?;
    let name = name.as_deref();
    match end {
        FocusEnd::Focused(machine) => answer(tx, &request, Some(machine), None),
        FocusEnd::NotFocused(machine, why) => answer(tx, &request, machine.as_deref(), Some(why)),
        FocusEnd::NotUnderstood => {
            let why = "herdr-scrum there is too old for that";
            let why = NotFocused::new(FocusProblem::TooOld, why);
            answer(tx, &request, name, Some(&why))
        }
        FocusEnd::Refused(why) => {
            let why = NotFocused::new(FocusProblem::Failed, why);
            answer(tx, &request, name, Some(&why))
        }
        // It is too late for the one that has asked as well, and it knows that.
        FocusEnd::NotSent | FocusEnd::NotPickedUp => Ok(()),
    }
}

/// Whether an answer to it still counts.
fn is_awaited(tx: &Transaction<'_>, asked: &AskedFocus) -> Result<bool, StoreError> {
    Ok(!matches!(asked.state, AskedState::Over(_))
        && hub_time(tx)? < asked.expires_at + ANSWER_MAY_TAKE)
}

/// What this computer knows of the Dispatch that a [`FocusRequest`] is about.
#[derive(Debug)]
pub enum FocusedDispatch {
    /// The message with which it begins has not been handled.
    NotStarted,
    /// It has ended, or the item was dispatched again.
    Ended,
    Item {
        /// Boxed, because it is large.
        item: Box<Item>,
        /// The item was returned for a Rework that has not begun, for which a new agent may start.
        is_returned: bool,
    },
}

impl Handling<'_> {
    /// What time it is now by the clock of the Hub.
    pub fn hub_time(&self) -> Result<Timestamp, StoreError> {
        hub_time(&self.0)
    }

    /// Ask the Machine `to` to show the agent of an item, until `expires_at`. Returns the id of
    /// the message.
    pub fn ask_for_focus(
        &self,
        board: &str,
        to: &str,
        (key, dispatch): (&str, Option<&str>),
        expires_at: Timestamp,
        on_behalf_of: OnBehalfOf<'_>,
    ) -> Result<String, StoreError> {
        let tx = &self.0;
        let payload = FocusPayload {
            format: MESSAGE_FORMAT,
            key: key.to_string(),
            dispatch: dispatch.map(str::to_string),
            expires_at,
        };
        let message = NewMessage {
            board,
            to,
            kind: FOCUS,
            payload: serde_json::to_value(payload)?,
            file: None,
        };
        let id = send_in_tx(tx, &message)?;
        tx.execute(
            "INSERT INTO asked_focus (id, hub_board_id, to_machine, key, expires_at, state,
                                      for_message, for_machine)
             VALUES (?1, ?2, ?3, ?4, ?5, 'open', ?6, ?7)",
            params![
                id,
                board,
                to,
                key,
                expires_at.to_string(),
                on_behalf_of.map(|request| &request.id),
                on_behalf_of.map(|request| &request.from),
            ],
        )?;
        // No answer to one of these can have an effect any more, however late it comes.
        let before = Timestamp::now() - REMEMBERED_FOR;
        tx.execute(
            "DELETE FROM asked_focus WHERE expires_at < ?1",
            [before.to_string()],
        )?;
        Ok(id)
    }

    /// Keep a request that has arrived until somebody [takes](Self::take_focus_request) it.
    pub fn keep_focus_request(&self, request: &FocusRequest) -> Result<(), StoreError> {
        self.0.execute(
            "INSERT OR IGNORE INTO received_focus
               (id, hub_board_id, from_machine, key, dispatch, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                request.id,
                request.board,
                request.from,
                request.key,
                request.dispatch,
                request.expires_at.to_string(),
            ],
        )?;
        Ok(())
    }

    /// Nobody else does anything for this request from now on. `false` if somebody has taken it
    /// before.
    pub fn take_focus_request(&self, request: &FocusRequest) -> Result<bool, StoreError> {
        let taken = "DELETE FROM received_focus WHERE id = ?1";
        Ok(self.0.execute(taken, [&request.id])? > 0)
    }

    /// Say what has become of a request: the agent has the focus on the Machine called `machine`,
    /// or not, and why.
    pub fn answer_focus_request(
        &self,
        request: &FocusRequest,
        machine: Option<&str>,
        not_focused: Option<&NotFocused>,
    ) -> Result<(), StoreError> {
        answer(&self.0, request, machine, not_focused)
    }

    /// The Machine `from` has answered the request with this id. `false` if nobody waits for
    /// that (any more).
    pub fn focus_is_answered(
        &self,
        id: &str,
        from: &str,
        how: &FocusEnd,
    ) -> Result<bool, StoreError> {
        let Some(asked) = asked(&self.0, id)?.filter(|asked| asked.to == from) else {
            return Ok(false);
        };
        let is_awaited = is_awaited(&self.0, &asked)?;
        if is_awaited {
            end(&self.0, id, how)?;
        }
        Ok(is_awaited)
    }

    /// Whether the message with this id was a Focus Request to the Machine `to`.
    pub fn is_focus_request(&self, id: &str, to: &str) -> Result<bool, StoreError> {
        Ok(asked(&self.0, id)?.is_some_and(|asked| asked.to == to))
    }
}

impl Store {
    /// Record by how much the clock of this computer is ahead of that of the Hub. A difference
    /// that is about the same is not written: all open boards would load everything again.
    pub fn record_clock(&mut self, ahead: SignedDuration) -> Result<(), StoreError> {
        let is_known = |known: SignedDuration| (known - ahead).abs() < SAME_CLOCK;
        if clock_ahead(&self.conn)?.is_none_or(|known| !is_known(known)) {
            // A clock that is off by centuries is as wrong as any other.
            let ahead = i64::try_from(ahead.as_millis()).unwrap_or_default();
            let set = "UPDATE hub SET clock_ahead_ms = ?1";
            self.conn.execute(set, [ahead])?;
        }
        Ok(())
    }

    /// What time it is now by the clock of the Hub.
    pub fn hub_time(&self) -> Result<Timestamp, StoreError> {
        hub_time(&self.conn)
    }

    /// The requests that have arrived and that nobody has taken, in the order in which they came.
    pub fn focus_requests(&self) -> Result<Vec<FocusRequest>, StoreError> {
        let select = "SELECT * FROM received_focus ORDER BY seq";
        let mut stmt = self.conn.prepare_cached(select)?;
        let requests = stmt.query_map([], map_request)?;
        Ok(requests.collect::<rusqlite::Result<_>>()?)
    }

    /// What has become here of the Dispatch that the Main Machine asks about.
    pub fn focused_dispatch(&self, request: &FocusRequest) -> Result<FocusedDispatch, StoreError> {
        let id = &request.dispatch;
        let known = first_received(&self.conn, "id = ?1", id)?.filter(|known| {
            (&known.board, &known.main_machine) == (&request.board, &request.from)
                && known.start.key == request.key
        });
        let Some(known) = known else {
            return Ok(FocusedDispatch::NotStarted);
        };
        let is = |condition: &str| {
            let select = format!("SELECT 1 FROM received_dispatch WHERE id = ?1 AND {condition}");
            let mut stmt = self.conn.prepare_cached(&select)?;
            stmt.exists([id])
        };
        if matches!(known.step, ReceivedStep::Ended(_)) || is("superseded_at IS NOT NULL")? {
            return Ok(FocusedDispatch::Ended);
        }
        Ok(match known.item_id {
            // Also if its agent could not be started: that may be because it waits for the human.
            Some(item) => FocusedDispatch::Item {
                item: Box::new(item_by_id(&self.conn, item)?),
                is_returned: is("rework IS NOT NULL")?,
            },
            None => FocusedDispatch::NotStarted,
        })
    }

    /// A request from here. `None` if it was never sent, or if its board is not shared any more.
    pub fn asked_focus(&self, id: &str) -> Result<Option<AskedFocus>, StoreError> {
        asked(&self.conn, id)
    }

    /// Those from here that have no answer yet and could still have an effect, as far as anybody
    /// has looked, in the order in which they were written.
    pub fn open_focus_requests(&self) -> Result<Vec<AskedFocus>, StoreError> {
        let select = "SELECT * FROM asked_focus WHERE state = 'open' ORDER BY seq";
        let mut stmt = self.conn.prepare_cached(select)?;
        let asked = stmt.query_map([], map_asked)?;
        Ok(asked.collect::<rusqlite::Result<_>>()?)
    }

    /// It is too late for this request, so it is not sent any more. Returns whether the Hub can
    /// have it all the same: it has taken it, or nobody knows how an attempt to send it has
    /// ended. If it cannot, the request is over.
    pub fn stop_asking_for_focus(&mut self, id: &str) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let unsent = "DELETE FROM outgoing_message WHERE id = ?1 RETURNING problem IS NOT NULL";
        let was_tried = tx.query_row(unsent, [id], |row| row.get(0)).optional()?;
        let can_be_there = was_tried.unwrap_or(true);
        if !can_be_there {
            end(&tx, id, &FocusEnd::NotSent)?;
        }
        tx.commit()?;
        Ok(can_be_there)
    }

    /// The Hub has been asked to withdraw this request, for which it is too late. If it could
    /// not, the other Machine has it, and may be about to answer.
    pub fn focus_request_is_withdrawn(
        &mut self,
        id: &str,
        is_withdrawn: bool,
    ) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        // An answer that has come meanwhile says more.
        if asked(&tx, id)?.is_some_and(|asked| asked.state == AskedState::Open) {
            match is_withdrawn {
                true => end(&tx, id, &FocusEnd::NotPickedUp)?,
                false => {
                    let late = "UPDATE asked_focus SET state = 'late' WHERE id = ?1";
                    tx.execute(late, [id])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The Hub will never take this message that a human waits for, and nobody tries again. If it
    /// was a Focus Request, whoever has asked hears of it. An answer is of no use to anybody then.
    pub fn awaited_message_is_refused(&mut self, id: &str, why: &str) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        tx.execute("DELETE FROM outgoing_message WHERE id = ?1", [id])?;
        if asked(&tx, id)?.is_some_and(|asked| asked.state == AskedState::Open) {
            end(&tx, id, &FocusEnd::Refused(why.to_string()))?;
        }
        tx.commit()?;
        Ok(())
    }
}
