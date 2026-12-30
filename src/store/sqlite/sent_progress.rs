//! What this computer tells the Main Machines about how far the work on their items has come.
//!
//! There is one message at a time for each Dispatch: until the Hub has it, nobody looks for a
//! newer state. Once the Hub has the next one, the one before it is withdrawn there, unless the
//! Main Machine has got it already. The other way round it could end up with neither.
//!
//! When the Main Machine takes an item back, it can ask for a last one. That is written once the
//! agent is gone, also if nothing has changed.

use jiff::{SignedDuration, Timestamp};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use super::dispatches::map_received;
use super::error::StoreError;
use super::messages::{Handling, send_in_tx};
use super::take_back::UNSETTLED;
use super::{Store, now_rfc3339, rfc3339};
use crate::domain::NewMessage;
use crate::domain::dispatch::{ReceivedDispatch, ReceivedStep};

/// The next message about the same Dispatch follows no sooner than this.
const BETWEEN_TWO: SignedDuration = SignedDuration::from_mins(2);

/// For so many messages of a Dispatch it is known that they were about its progress. The Main
/// Machine may answer to one after the next was sent.
const REMEMBERED: i64 = 20;

/// SQL condition: the Hub does not have the last message about the progress of `r` yet.
const UNSENT: &str = "EXISTS (SELECT 1 FROM progress_message m
      JOIN outgoing_message o ON o.id = m.id AND NOT o.refused WHERE m.dispatch = r.id)";

/// SQL condition: the Main Machine wants the last progress of `r`, which is still to be written
/// here.
pub(super) const LAST_IS_WANTED: &str = "EXISTS (SELECT 1 FROM sent_progress s
      WHERE s.dispatch = r.id AND s.last = 'wanted')";

/// What of an item its Main Machine knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownProgress {
    /// Where the branch was.
    pub commit: String,
    /// The tree with what was not committed. `None` if there was nothing, or if it was left out.
    pub tree: Option<String>,
    /// Whether something was not committed and too large to be sent.
    pub left_out: bool,
}

/// A Dispatch whose worktree is to be looked at now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueProgress {
    pub received: ReceivedDispatch,
    /// `None` if it was told nothing yet: then it knows the item as its `start` message has it.
    pub known: Option<KnownProgress>,
    /// Whether the Main Machine wants the last one, because it has taken the item back.
    pub is_last: bool,
    /// Whether this computer is about to be disconnected although the agent is at work.
    pub is_leaving: bool,
    /// Whether the agent had not started by then. The item is as the `start` message has it.
    pub not_begun: bool,
    /// How often it has failed.
    pub attempts: u32,
}

fn map_due(row: &Row<'_>) -> Result<DueProgress, StoreError> {
    let known = match row.get("known_commit")? {
        Some(commit) => Some(KnownProgress {
            commit,
            tree: row.get("known_tree")?,
            left_out: row.get("known_left_out")?,
        }),
        None => None,
    };
    Ok(DueProgress {
        received: map_received(row)?,
        known,
        is_last: row.get("is_last")?,
        is_leaving: row.get("is_leaving")?,
        not_begun: row.get("not_begun")?,
        attempts: row.get("attempts")?,
    })
}

/// Drop what the Hub does not have yet. The Hub may just be getting it all the same, so it stays
/// among those to withdraw.
fn drop_unsent(tx: &Transaction<'_>, dispatch: &str) -> Result<(), StoreError> {
    tx.execute(
        "DELETE FROM outgoing_message WHERE NOT refused
           AND id IN (SELECT id FROM progress_message WHERE dispatch = ?1)",
        [dispatch],
    )?;
    Ok(())
}

/// The Main Machine gets a Completion Report about `commit`, which has all that was told before.
pub(super) fn progress_is_reported(
    tx: &Transaction<'_>,
    dispatch: &str,
    commit: Option<&str>,
) -> Result<(), StoreError> {
    drop_unsent(tx, dispatch)?;
    tx.execute(
        "UPDATE sent_progress SET commit_id = ?2, tree = NULL, left_out = 0, problem = NULL,
                                  attempts = 0
         WHERE dispatch = ?1",
        params![dispatch, commit],
    )?;
    Ok(())
}

/// The Hub has a message, which may be about the progress of an item.
pub(super) fn progress_is_sent(tx: &Transaction<'_>, message_id: &str) -> Result<(), StoreError> {
    let sent = "UPDATE progress_message SET is_sent = 1 WHERE id = ?1";
    if tx.execute(sent, [message_id])? == 0 {
        return Ok(());
    }
    tx.execute(
        "UPDATE sent_progress SET sent_at = ?2
         WHERE dispatch = (SELECT dispatch FROM progress_message WHERE id = ?1)",
        params![message_id, now_rfc3339()],
    )?;
    Ok(())
}

fn is_understood(conn: &Connection, dispatch: &str) -> Result<bool, StoreError> {
    let not = "SELECT 1 FROM sent_progress WHERE dispatch = ?1 AND not_understood";
    Ok(!conn.prepare_cached(not)?.exists([dispatch])?)
}

impl Handling<'_> {
    /// The Main Machine ends this Dispatch, and wants to know how far the work has come by the
    /// time when the agent is gone.
    pub fn last_progress_is_wanted(&self, dispatch: &ReceivedDispatch) -> Result<(), StoreError> {
        if !is_understood(&self.0, &dispatch.id)? {
            return Ok(());
        }
        self.0.execute(
            "INSERT INTO sent_progress (dispatch, last, not_begun) VALUES (?1, 'wanted', ?2)
             ON CONFLICT (dispatch) DO UPDATE SET last = 'wanted', attempts = 0,
                                                  look_again_at = NULL, not_begun = ?2",
            params![dispatch.id, dispatch.step == ReceivedStep::Waiting],
        )?;
        Ok(())
    }

    /// The Main Machine does not know what the message `id` means. If that was about the progress
    /// of an item, it gets none about this Dispatch any more. `false` if it was not.
    pub fn progress_is_not_understood(&self, id: &str) -> Result<bool, StoreError> {
        let of = "SELECT dispatch FROM progress_message WHERE id = ?1";
        let dispatch: Option<String> = self.0.query_row(of, [id], |row| row.get(0)).optional()?;
        let Some(dispatch) = dispatch else {
            return Ok(false);
        };
        drop_unsent(&self.0, &dispatch)?;
        self.0.execute(
            "UPDATE sent_progress SET not_understood = 1, last = NULL, problem = NULL
             WHERE dispatch = ?1",
            [&dispatch],
        )?;
        Ok(true)
    }
}

impl Store {
    /// Those whose agents are at work and about which the Main Machine has heard nothing for a
    /// while, and those whose last progress it wants. The agents of the latter are gone, and
    /// somebody may be about to go on with the item, so they come first.
    pub fn due_progress(&self) -> Result<Vec<DueProgress>, StoreError> {
        self.progress_to_look_at(false)
    }

    /// All whose agents are at work, however lately the Main Machine has heard of them, because
    /// this computer is about to be disconnected.
    pub fn progress_before_leaving(&self) -> Result<Vec<DueProgress>, StoreError> {
        self.progress_to_look_at(true)
    }

    fn progress_to_look_at(&self, is_leaving: bool) -> Result<Vec<DueProgress>, StoreError> {
        let now = Timestamp::now();
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT r.*, s.commit_id AS known_commit, s.tree AS known_tree,
                    COALESCE(s.left_out, 0) AS known_left_out,
                    COALESCE(s.not_begun, 0) AS not_begun,
                    COALESCE(s.attempts, 0) AS attempts, r.step = 'ended' AS is_last,
                    ?3 AS is_leaving
             FROM received_dispatch r LEFT JOIN sent_progress s ON s.dispatch = r.id
             LEFT JOIN item ON item.id = r.item_id
             WHERE r.superseded_at IS NULL
               AND (?3 OR s.look_again_at IS NULL OR s.look_again_at <= ?1)
               AND CASE r.step
                     WHEN 'started' THEN NOT COALESCE(s.not_understood, 0)
                       AND (?3 OR ((s.sent_at IS NULL OR s.sent_at <= ?2) AND NOT {UNSENT}))
                     WHEN 'ended' THEN NOT ?3 AND {LAST_IS_WANTED}
                       AND NOT COALESCE({UNSETTLED}, 0)
                     ELSE 0
                   END
             ORDER BY is_last DESC, r.seq"
        ))?;
        let until = rfc3339(now - BETWEEN_TWO);
        let mut rows = stmt.query(params![rfc3339(now), until, is_leaving])?;
        let mut due = Vec::new();
        while let Some(row) = rows.next()? {
            due.push(map_due(row)?);
        }
        Ok(due)
    }

    /// Record that there is nothing to tell the Main Machine, and when to look again. `problem`
    /// is why something is left out, for the human.
    pub fn progress_is_known(
        &mut self,
        due: &DueProgress,
        look_again_at: Timestamp,
        problem: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO sent_progress (dispatch, look_again_at, problem) VALUES (?1, ?2, ?3)
             ON CONFLICT (dispatch) DO UPDATE SET look_again_at = excluded.look_again_at,
                                                  problem = excluded.problem, attempts = 0",
            params![due.received.id, rfc3339(look_again_at), problem],
        )?;
        Ok(())
    }

    /// Record that nobody could find out how far the work has come, and when to try again. `None`
    /// for never: then the Main Machine waits in vain, and the item can be dispatched again.
    pub fn progress_has_failed(
        &mut self,
        due: &DueProgress,
        try_again_at: Option<Timestamp>,
        problem: &str,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO sent_progress (dispatch, look_again_at, problem, attempts)
             VALUES (?1, ?2, ?3, 1)
             ON CONFLICT (dispatch) DO UPDATE SET
               look_again_at = excluded.look_again_at, problem = excluded.problem,
               attempts = attempts + 1,
               last = CASE WHEN excluded.look_again_at IS NULL AND last = 'wanted'
                           THEN 'given_up' ELSE last END",
            params![due.received.id, try_again_at.map(rfc3339), problem],
        )?;
        Ok(())
    }

    /// Write the message that tells the Main Machine how far the work has come, which is `now`
    /// from now on, instead of any that the Hub does not have yet. `problem` is why something is
    /// left out.
    ///
    /// `false` if that is not to be told any more: the agent has reported, or its Dispatch has
    /// ended. Whoever calls this has to call `live_connection::wake` afterwards.
    pub fn send_progress(
        &mut self,
        due: &DueProgress,
        now: &KnownProgress,
        message: &NewMessage<'_>,
        look_again_at: Timestamp,
        problem: Option<&str>,
    ) -> Result<bool, StoreError> {
        let dispatch = &due.received.id;
        let tx = self.write_tx()?;
        let still = format!(
            "SELECT 1 FROM received_dispatch r
             WHERE r.id = ?1 AND r.superseded_at IS NULL
               AND CASE WHEN ?2 THEN {LAST_IS_WANTED} ELSE r.step = 'started' END"
        );
        if !tx
            .prepare_cached(&still)?
            .exists(params![dispatch, due.is_last])?
            || !is_understood(&tx, dispatch)?
        {
            return Ok(false);
        }
        drop_unsent(&tx, dispatch)?;
        let id = send_in_tx(&tx, message)?;
        tx.execute(
            "INSERT INTO progress_message (id, dispatch, file, at) VALUES (?1, ?2, ?3, ?4)",
            params![id, dispatch, message.file, message.payload["at"].as_str()],
        )?;
        tx.execute(
            "DELETE FROM progress_message WHERE dispatch = ?1 AND is_gone AND seq <= (
               SELECT MAX(seq) FROM progress_message WHERE dispatch = ?1) - ?2",
            params![dispatch, REMEMBERED],
        )?;
        tx.execute(
            "INSERT INTO sent_progress
               (dispatch, commit_id, tree, sent_at, look_again_at, last, problem, left_out)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT (dispatch) DO UPDATE SET
               commit_id = excluded.commit_id, tree = excluded.tree, sent_at = excluded.sent_at,
               left_out = excluded.left_out,
               look_again_at = excluded.look_again_at, last = excluded.last,
               problem = excluded.problem, attempts = 0",
            params![
                dispatch,
                now.commit,
                now.tree,
                now_rfc3339(),
                rfc3339(look_again_at),
                due.is_last.then_some("sent"),
                problem,
                now.left_out
            ],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// The messages that the Hub may still have although it has a newer one about the same
    /// Dispatch.
    pub fn replaced_progress(&self) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT m.id FROM progress_message m
             WHERE NOT m.is_gone AND EXISTS (
               SELECT 1 FROM progress_message newer
               WHERE newer.dispatch = m.dispatch AND newer.seq > m.seq AND newer.is_sent)
             ORDER BY m.seq",
        )?;
        let replaced = stmt.query_map([], |row| row.get(0))?;
        Ok(replaced.collect::<rusqlite::Result<_>>()?)
    }

    /// Record that a message was withdrawn, or that the Main Machine has got it.
    pub fn progress_message_is_gone(&mut self, id: &str) -> Result<(), StoreError> {
        let gone = "UPDATE progress_message SET is_gone = 1 WHERE id = ?1";
        self.conn.execute(gone, [id])?;
        Ok(())
    }

    /// The files of the messages about progress that are not needed here any more. Whoever has
    /// removed them calls [`Self::progress_files_are_removed`].
    pub fn used_progress_files(&self) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT file FROM progress_message
             WHERE file IS NOT NULL AND file NOT IN (
               SELECT file FROM outgoing_message WHERE NOT refused AND file IS NOT NULL)",
        )?;
        let files = stmt.query_map([], |row| row.get(0))?;
        Ok(files.collect::<rusqlite::Result<_>>()?)
    }

    pub fn progress_files_are_removed(&mut self, files: &[String]) -> Result<(), StoreError> {
        for file in files {
            let forget = "UPDATE progress_message SET file = NULL WHERE file = ?1";
            self.conn.execute(forget, [file])?;
        }
        Ok(())
    }

    /// Why the Main Machine does not have all of what was done here, one text for each item.
    pub fn progress_not_sent(&self) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT r.key || ': ' || s.problem FROM sent_progress s
             JOIN received_dispatch r ON r.id = s.dispatch
             WHERE s.problem IS NOT NULL AND r.superseded_at IS NULL
               AND (r.step = 'started' OR (r.step = 'ended' AND s.last IS NOT NULL))
             ORDER BY r.seq",
        )?;
        let texts = stmt.query_map([], |row| row.get(0))?;
        Ok(texts.collect::<rusqlite::Result<_>>()?)
    }
}
