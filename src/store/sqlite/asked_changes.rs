//! Change Requests that this computer has sent for the Joined Boards, and what has become of them.
//! Those that have arrived here are in [`super::change_requests`].

use jiff::Timestamp;
use rusqlite::types::Type;
use rusqlite::{Connection, Error, OptionalExtension, Row, Transaction, params};

use super::error::StoreError;
use super::focus_requests::hub_time;
use super::hub::code_name;
use super::messages::{Handling, REMEMBERED_FOR, send_in_tx};
use super::{Store, parse_rfc3339};
use crate::domain::{
    ANSWER_MAY_TAKE, AskedChange, AskedState, CHANGE, ChangeAction, ChangeEnd, JoinedBoard,
    NewMessage,
};

fn map_asked(row: &Row<'_>) -> rusqlite::Result<AskedChange> {
    let state: String = row.get("state")?;
    let state = match state.as_str() {
        "open" => AskedState::Open,
        "late" => AskedState::Late,
        "answered" => {
            let answer: String = row.get("answer")?;
            let answer = serde_json::from_str(&answer)
                .map_err(|error| Error::FromSqlConversionFailure(7, Type::Text, error.into()))?;
            AskedState::Over(ChangeEnd::Answered(answer))
        }
        "not_understood" => AskedState::Over(ChangeEnd::NotUnderstood),
        "not_sent" => AskedState::Over(ChangeEnd::NotSent),
        "not_picked_up" => AskedState::Over(ChangeEnd::NotPickedUp),
        // The table allows no other.
        _ => {
            let reason: Option<String> = row.get("reason")?;
            AskedState::Over(ChangeEnd::Refused(reason.unwrap_or_default()))
        }
    };
    let expires_at: String = row.get("expires_at")?;
    Ok(AskedChange {
        to: row.get("to_machine")?,
        // One that cannot be read is long over.
        expires_at: parse_rfc3339(&expires_at).unwrap_or_default(),
        state,
    })
}

fn asked(conn: &Connection, id: &str) -> Result<Option<AskedChange>, StoreError> {
    let mut stmt = conn.prepare_cached("SELECT * FROM asked_change WHERE id = ?1")?;
    Ok(stmt.query_row([id], map_asked).optional()?)
}

pub(super) fn is_open(conn: &Connection, id: &str) -> Result<bool, StoreError> {
    Ok(asked(conn, id)?.is_some_and(|asked| asked.state == AskedState::Open))
}

/// Record how a request from here has ended.
pub(super) fn end(conn: &Connection, id: &str, end: &ChangeEnd) -> Result<(), StoreError> {
    let (state, answer, reason) = match end {
        ChangeEnd::Answered(answer) => ("answered", Some(serde_json::to_string(answer)?), None),
        ChangeEnd::NotUnderstood => ("not_understood", None, None),
        ChangeEnd::NotSent => ("not_sent", None, None),
        ChangeEnd::NotPickedUp => ("not_picked_up", None, None),
        ChangeEnd::Refused(why) => ("refused", None, Some(why)),
    };
    conn.execute(
        "UPDATE asked_change SET state = ?2, answer = ?3, reason = ?4 WHERE id = ?1",
        params![id, state, answer, reason],
    )?;
    Ok(())
}

/// Whether the Main Machine can still do what it was asked for about this item, so that nobody
/// knows how that is in the end. Another window may have asked as well.
fn is_awaited(tx: &Transaction<'_>, board: &str, key: &str) -> Result<bool, StoreError> {
    // Its expiry is written with more or fewer digits, so that the texts do not say which is later.
    let mut stmt = tx.prepare_cached(
        "SELECT expires_at FROM asked_change
         WHERE hub_board_id = ?1 AND key = ?2 AND state IN ('open', 'late')",
    )?;
    let now = hub_time(tx)?;
    for expires_at in stmt.query_map([board, key], |row| row.get::<_, String>(0))? {
        let expires_at = parse_rfc3339(&expires_at?).unwrap_or_default();
        if now < expires_at + ANSWER_MAY_TAKE {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Handling<'_> {
    /// Ask the Main Machine of a Joined Board to change the item `key`, until `expires_at`; `None`
    /// is for a new item. Returns the id of the message, or `None` if an earlier request about the
    /// same item has no answer yet.
    pub fn ask_for_change(
        &self,
        joined: &JoinedBoard,
        key: Option<&str>,
        action: &ChangeAction,
        expires_at: Timestamp,
    ) -> Result<Option<String>, StoreError> {
        let tx = &self.0;
        if let Some(key) = key
            && is_awaited(tx, &joined.hub_id, key)?
        {
            return Ok(None);
        }
        let machine = code_name(tx)?.unwrap_or_default();
        let message = NewMessage {
            board: &joined.hub_id,
            to: &joined.main_machine_id,
            kind: CHANGE,
            payload: action.payload(key, &machine, expires_at)?,
            file: None,
        };
        let id = send_in_tx(tx, &message)?;
        tx.execute(
            "INSERT INTO asked_change (id, hub_board_id, to_machine, key, expires_at, state)
             VALUES (?1, ?2, ?3, ?4, ?5, 'open')",
            params![
                id,
                joined.hub_id,
                joined.main_machine_id,
                key,
                expires_at.to_string(),
            ],
        )?;
        // No answer to one of these can come any more.
        let before = Timestamp::now() - REMEMBERED_FOR;
        tx.execute(
            "DELETE FROM asked_change WHERE expires_at < ?1",
            [before.to_string()],
        )?;
        Ok(Some(id))
    }

    /// The Machine `from` has said how the request with this id has ended. However late that is,
    /// it says more than what the human knows. `false` if it was answered before.
    pub fn change_is_answered(
        &self,
        id: &str,
        from: &str,
        how: &ChangeEnd,
    ) -> Result<bool, StoreError> {
        let Some(asked) = asked(&self.0, id)?.filter(|asked| asked.to == from) else {
            return Ok(false);
        };
        let is_known = matches!(
            asked.state,
            AskedState::Over(ChangeEnd::Answered(_) | ChangeEnd::NotUnderstood)
        );
        if !is_known {
            end(&self.0, id, how)?;
        }
        Ok(!is_known)
    }

    /// Whether the message with this id was a Change Request to the Machine `to`.
    pub fn is_change_request(&self, id: &str, to: &str) -> Result<bool, StoreError> {
        Ok(asked(&self.0, id)?.is_some_and(|asked| asked.to == to))
    }
}

impl Store {
    /// A request from here. `None` if it was never sent, or if this computer has left its board.
    pub fn asked_change(&self, id: &str) -> Result<Option<AskedChange>, StoreError> {
        asked(&self.conn, id)
    }
}
