//! The requests from here for which a human waits, whatever they ask for: what becomes of one that
//! the other Machine has not answered.
//!
//! A Focus Request and a Change Request each have a table of their own, with the same `id`,
//! `expires_at` and `state`.

use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, Transaction};

use super::error::StoreError;
use super::{Store, asked_changes, focus_requests, parse_rfc3339};
use crate::domain::{ChangeEnd, FocusEnd};

/// A request that has no answer yet and could still have an effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequest {
    /// The id of its message.
    pub id: String,
    pub expires_at: Timestamp,
}

/// Why no answer comes to a request.
#[derive(Debug, Clone, Copy)]
enum Unanswered<'a> {
    NotSent,
    NotPickedUp,
    /// The Hub does not take it, for this reason.
    Refused(&'a str),
}

/// Record how a request has ended that has no answer yet.
fn end(tx: &Transaction<'_>, id: &str, why: Unanswered<'_>) -> Result<(), StoreError> {
    if focus_requests::is_open(tx, id)? {
        let end = match why {
            Unanswered::NotSent => FocusEnd::NotSent,
            Unanswered::NotPickedUp => FocusEnd::NotPickedUp,
            Unanswered::Refused(why) => FocusEnd::Refused(why.to_string()),
        };
        return focus_requests::end(tx, id, &end);
    }
    if asked_changes::is_open(tx, id)? {
        let end = match why {
            Unanswered::NotSent => ChangeEnd::NotSent,
            Unanswered::NotPickedUp => ChangeEnd::NotPickedUp,
            Unanswered::Refused(why) => ChangeEnd::Refused(why.to_string()),
        };
        return asked_changes::end(tx, id, &end);
    }
    // An answer that has come meanwhile says more.
    Ok(())
}

impl Store {
    /// Those from here that have no answer yet and could still have an effect, as far as anybody
    /// has looked.
    pub fn open_requests(&self) -> Result<Vec<OpenRequest>, StoreError> {
        let select = "SELECT id, expires_at FROM asked_focus WHERE state = 'open'
                      UNION ALL
                      SELECT id, expires_at FROM asked_change WHERE state = 'open'";
        let mut stmt = self.conn.prepare_cached(select)?;
        let open = stmt.query_map([], |row| {
            Ok(OpenRequest {
                id: row.get(0)?,
                // One that cannot be read is long over.
                expires_at: parse_rfc3339(&row.get::<_, String>(1)?).unwrap_or_default(),
            })
        })?;
        Ok(open.collect::<rusqlite::Result<_>>()?)
    }

    /// It is too late for this request, so it is not sent any more. Returns whether the Hub can
    /// have it all the same: it has taken it, or nobody knows how an attempt to send it has
    /// ended. If it cannot, the request is over.
    pub fn stop_asking(&mut self, id: &str) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let unsent = "DELETE FROM outgoing_message WHERE id = ?1 RETURNING problem IS NOT NULL";
        let was_tried = tx.query_row(unsent, [id], |row| row.get(0)).optional()?;
        let can_be_there = was_tried.unwrap_or(true);
        if !can_be_there {
            end(&tx, id, Unanswered::NotSent)?;
        }
        tx.commit()?;
        Ok(can_be_there)
    }

    /// The Hub cannot be reached, so this request is not sent any more if nobody has tried that
    /// yet. Returns whether it is over now.
    pub fn take_back_untried(&mut self, id: &str) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let untried = "DELETE FROM outgoing_message WHERE id = ?1 AND problem IS NULL";
        let is_untried = tx.execute(untried, [id])? > 0;
        if is_untried {
            end(&tx, id, Unanswered::NotSent)?;
        }
        tx.commit()?;
        Ok(is_untried)
    }

    /// The Hub has been asked to withdraw this request, for which it is too late. If it could
    /// not, the other Machine has it, and may be about to answer.
    pub fn request_is_withdrawn(&mut self, id: &str, is_withdrawn: bool) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        match is_withdrawn {
            true => end(&tx, id, Unanswered::NotPickedUp)?,
            false => is_late(&tx, id)?,
        }
        tx.commit()?;
        Ok(())
    }

    /// The Hub will never take this message that a human waits for, and nobody tries again. If it
    /// was a request, whoever has asked hears of it. An answer is of no use to anybody then.
    pub fn awaited_message_is_refused(&mut self, id: &str, why: &str) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        tx.execute("DELETE FROM outgoing_message WHERE id = ?1", [id])?;
        end(&tx, id, Unanswered::Refused(why))?;
        tx.commit()?;
        Ok(())
    }
}

/// It has no effect any more if the other Machine has not picked it up, but that may have.
fn is_late(conn: &Connection, id: &str) -> Result<(), StoreError> {
    for table in ["asked_focus", "asked_change"] {
        let late = format!("UPDATE {table} SET state = 'late' WHERE id = ?1 AND state = 'open'");
        conn.execute(&late, [id])?;
    }
    Ok(())
}
