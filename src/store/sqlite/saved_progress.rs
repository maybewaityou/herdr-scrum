//! The Saved Progress of the items that this computer, the Main Machine, has given to others:
//! how far their work had come when it heard of it the last time.
//!
//! A message only records here what it says. Another process takes the commits out of its file
//! and keeps them at the ref of the item, so for a moment there can be both: one that has
//! arrived, and the one before it that is saved.
//!
//! It counts while the item is at that Machine, and after it was taken back until somebody
//! starts it again. A Completion Report has everything that the messages before it had, and an
//! item that is Done or cancelled needs none. Both end it, and then the ref has to go as well.

use std::collections::HashMap;

use jiff::{SignedDuration, Timestamp};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use super::error::StoreError;
use super::items::{ITEM_COLUMNS_QUALIFIED, map_item};
use super::messages::{Handling, failure, time};
use super::{Store, now_rfc3339, rfc3339};
use crate::domain::dispatch::{PROGRESS, ProgressPayload, SavedProgress};
use crate::domain::{EventKind, Failure, Incoming, Item, Message};

/// SQL condition: nobody has gone on with the item `i` since the Dispatch `d` has ended, so what
/// its Machine has done last still counts.
const NOT_RESTARTED: &str = "(i.status IN ('backlog', 'ready')
      AND NOT EXISTS (SELECT 1 FROM dispatch later
                      WHERE later.item_id = d.item_id AND later.seq > d.seq)
      AND NOT EXISTS (SELECT 1 FROM queued_start q
                      WHERE q.item_id = d.item_id AND q.state = 'queued' AND q.opened_at IS NOT NULL)
      AND NOT EXISTS (SELECT 1 FROM item_event e
                      WHERE e.item_id = d.item_id AND e.kind IN ('started', 'linked')
                        AND e.id > (SELECT COALESCE(MAX(t.id), 0) FROM item_event t
                                    WHERE t.item_id = d.item_id AND t.kind = 'taken_back')))";

/// The human is told for so long that the Machine was asked for its last state. It may never come:
/// the Machine can have gone offline just then, and an older version does not know of it.
const EXPECTED_FOR: SignedDuration = SignedDuration::from_mins(5);

/// One whose commits are not at the ref of its item yet.
#[derive(Debug, Clone)]
pub struct ArrivedProgress {
    pub item: Item,
    pub progress: SavedProgress,
    /// The SHA-256 of the Bundle. `None` if this computer has all commits.
    pub file: Option<String>,
    /// What went wrong the last time.
    pub problem: Option<Failure>,
    /// Whether that will always be so.
    pub is_unusable: bool,
}

/// How far the work on an item has come at another Machine, as this computer knows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProgressElsewhere {
    pub saved: Option<SavedProgress>,
    /// The Machine that the item was just taken back from, and which was asked how far the work
    /// has come in the end. Nothing waits for that, because it may never come.
    pub awaited_from: Option<String>,
}

fn map_progress(row: &Row<'_>) -> rusqlite::Result<SavedProgress> {
    Ok(SavedProgress {
        item_id: row.get("item_id")?,
        dispatch: row.get("dispatch")?,
        machine: row.get("machine")?,
        at: time(row, "at")?.unwrap_or_default(),
        commit: row.get("commit_id")?,
        changes: row.get("changes")?,
        changes_left_out: row.get("left_out")?,
        last: row.get("last")?,
    })
}

/// The Dispatch that `message` says something new about, if that still counts: the one that the
/// item is at a Machine with now, or the one that was taken back and whose last message this is.
/// Returns the item as well.
fn wanted_by(conn: &Connection, message: &Incoming) -> Result<Option<(String, i64)>, StoreError> {
    let is_last = message.payload["last"].as_bool().unwrap_or_default();
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT d.id, d.item_id FROM dispatch d JOIN item i ON i.id = d.item_id
         WHERE d.id = ?1 AND d.machine_id = ?2 AND i.key = ?3
           AND i.board_id = (SELECT board_id FROM shared_board WHERE hub_board_id = ?4)
           AND (d.ended_at IS NULL OR (d.awaits_last AND ?5 AND {NOT_RESTARTED}))"
    ))?;
    let values = params![
        message.dispatch(),
        message.from,
        message.key(),
        message.board,
        is_last
    ];
    let found = stmt.query_row(values, |row| Ok((row.get(0)?, row.get(1)?)));
    Ok(found.optional()?)
}

/// What was saved for an item does not matter any more. Its ref has to go, which other processes
/// see to.
pub(super) fn progress_is_over(tx: &Transaction<'_>, item_id: i64) -> Result<(), StoreError> {
    // The process that was about to save one may have written the ref already.
    let newest = "item_id = ?1 AND state <> 'over' ORDER BY state = 'saved' LIMIT 1";
    tx.execute(
        &format!(
            "INSERT INTO saved_progress
               (item_id, state, dispatch, commit_id, changes, left_out, at, last)
             SELECT item_id, 'over', dispatch, commit_id, changes, left_out, at, last
             FROM saved_progress WHERE {newest}
             ON CONFLICT DO NOTHING"
        ),
        [item_id],
    )?;
    let delete = "DELETE FROM saved_progress WHERE item_id = ?1 AND state <> 'over'";
    tx.execute(delete, [item_id])?;
    let await_none = "UPDATE dispatch SET awaits_last = 0 WHERE item_id = ?1 AND awaits_last";
    tx.execute(await_none, [item_id])?;
    Ok(())
}

/// The report in `message` has all that its Machine has told before it: also what has yet to
/// take effect, because its file is still on its way.
pub(super) fn report_replaces_progress(
    tx: &Transaction<'_>,
    item_id: i64,
    message: &str,
) -> Result<(), StoreError> {
    progress_is_over(tx, item_id)?;
    tx.execute(
        "UPDATE incoming_message
         SET state = 'ignored', payload = NULL, retry_at = NULL, at = ?3,
             note = 'the completion report that came after it has all of it'
         WHERE state = 'waiting' AND kind = ?2
           AND EXISTS (
             SELECT 1 FROM incoming_message report
             WHERE report.id = ?1 AND report.seq > incoming_message.seq
               AND report.hub_board_id = incoming_message.hub_board_id
               AND report.from_machine = incoming_message.from_machine
               AND report.key = incoming_message.key)",
        params![message, PROGRESS, Timestamp::now().to_string()],
    )?;
    Ok(())
}

impl Handling<'_> {
    /// Record how far the work on an item has come, in place of what has arrived before. `false`
    /// if that does not count (any more).
    pub fn progress_has_come(
        &self,
        message: &Incoming,
        progress: &ProgressPayload,
    ) -> Result<bool, StoreError> {
        let Some((dispatch, item_id)) = wanted_by(&self.0, message)? else {
            return Ok(false);
        };
        self.0.execute(
            "INSERT OR REPLACE INTO saved_progress
               (item_id, state, dispatch, commit_id, changes, left_out, at, last, file)
             VALUES (?1, 'arrived', ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                item_id,
                dispatch,
                progress.commit,
                progress.changes,
                progress.changes_left_out,
                progress.at.to_string(),
                progress.last,
                message.file,
            ],
        )?;
        if progress.last {
            let came = "UPDATE dispatch SET awaits_last = 0 WHERE id = ?1";
            self.0.execute(came, [dispatch])?;
        }
        Ok(true)
    }
}

const PROGRESS_OF_ITEMS: &str = "SELECT p.*, d.machine FROM saved_progress p
     JOIN dispatch d ON d.id = p.dispatch JOIN item i ON i.id = p.item_id";

impl Store {
    /// Whether [`Handling::progress_has_come`] would have an effect now. If not, its file need
    /// not come.
    pub fn is_progress_wanted(&self, message: &Incoming) -> Result<bool, StoreError> {
        Ok(wanted_by(&self.conn, message)?.is_some())
    }

    /// What is at the ref of an item, for as long as nobody has gone on with the item after it
    /// was taken back.
    pub fn saved_progress(&self, item_id: i64) -> Result<Option<SavedProgress>, StoreError> {
        Ok(self.progress_elsewhere_of(item_id)?.saved)
    }

    /// The same with whether another one is still to come.
    pub fn progress_elsewhere_of(&self, item_id: i64) -> Result<ProgressElsewhere, StoreError> {
        let mut all = self.progress_where("i.id = ?1", item_id)?;
        Ok(all.remove(&item_id).unwrap_or_default())
    }

    /// The same for the items of a board, by their ids.
    pub fn progress_elsewhere(
        &self,
        board_id: i64,
    ) -> Result<HashMap<i64, ProgressElsewhere>, StoreError> {
        self.progress_where("i.board_id = ?1", board_id)
    }

    fn progress_where(
        &self,
        condition: &str,
        value: i64,
    ) -> Result<HashMap<i64, ProgressElsewhere>, StoreError> {
        let mut found: HashMap<i64, ProgressElsewhere> = HashMap::new();
        let mut saved = self.conn.prepare_cached(&format!(
            "{PROGRESS_OF_ITEMS}
             WHERE p.state = 'saved' AND {condition} AND (d.ended_at IS NULL OR {NOT_RESTARTED})"
        ))?;
        for progress in saved.query_map([value], map_progress)? {
            let progress = progress?;
            let of_item = found.entry(progress.item_id).or_default();
            of_item.saved = Some(progress);
        }
        let mut awaited = self.conn.prepare_cached(&format!(
            "SELECT d.item_id, d.machine FROM dispatch d JOIN item i ON i.id = d.item_id
             WHERE d.awaits_last AND {condition} AND d.ended_at >= ?2 AND {NOT_RESTARTED}"
        ))?;
        let since = rfc3339(Timestamp::now() - EXPECTED_FOR);
        let awaited =
            awaited.query_map(params![value, since], |row| Ok((row.get(0)?, row.get(1)?)))?;
        for row in awaited {
            let (item_id, machine) = row?;
            found.entry(item_id).or_default().awaited_from = Some(machine);
        }
        Ok(found)
    }

    /// Those whose commits still have to be taken out of their files, for one item or for all.
    /// If somebody has gone on with an item that was taken back, it is not among them any more.
    pub fn arrived_progress(
        &self,
        item_id: Option<i64>,
    ) -> Result<Vec<ArrivedProgress>, StoreError> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "{PROGRESS_OF_ITEMS}
             WHERE p.state = 'arrived' AND (?1 IS NULL OR p.item_id = ?1)
               AND (d.ended_at IS NULL OR {NOT_RESTARTED})
             ORDER BY p.at"
        ))?;
        let rows = stmt.query_map([item_id], |row| {
            let problem = failure(row, "problem", "failed_at")?;
            let is_unusable = row.get("is_unusable")?;
            Ok((map_progress(row)?, row.get("file")?, problem, is_unusable))
        })?;
        let mut arrived = Vec::new();
        for row in rows {
            let (progress, file, problem, is_unusable) = row?;
            arrived.push(ArrivedProgress {
                item: self.item_by_id(progress.item_id)?,
                progress,
                file,
                problem,
                is_unusable,
            });
        }
        Ok(arrived)
    }

    fn item_by_id(&self, id: i64) -> Result<Item, StoreError> {
        let select = format!("SELECT {ITEM_COLUMNS_QUALIFIED} FROM item WHERE item.id = ?1");
        Ok(self.conn.query_row(&select, [id], map_item)?)
    }

    /// Record that the commits of what has arrived are at the ref of the item. `false` if that
    /// does not count any more, or if a newer one has arrived meanwhile.
    pub fn progress_is_saved(&mut self, progress: &SavedProgress) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let there = "item_id = ?1 AND state = 'arrived' AND dispatch = ?2 AND at = ?3";
        let values = params![progress.item_id, progress.dispatch, progress.at.to_string()];
        let is_there = format!("SELECT 1 FROM saved_progress WHERE {there}");
        if !tx.prepare_cached(&is_there)?.exists(values)? {
            return Ok(false);
        }
        // The ref that was to be removed is in use again.
        let others = "DELETE FROM saved_progress WHERE item_id = ?1 AND state <> 'arrived'";
        tx.execute(others, [progress.item_id])?;
        tx.execute(
            &format!(
                "UPDATE saved_progress SET state = 'saved', file = NULL, problem = NULL,
                        failed_at = NULL, retry_at = NULL
                 WHERE {there}"
            ),
            values,
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Record why the commits could not be taken out of the file yet, or never can be.
    pub fn progress_is_not_saved(
        &mut self,
        progress: &SavedProgress,
        problem: &Failure,
        is_unusable: bool,
    ) -> Result<(), StoreError> {
        let Failure { text, at, retry_at } = problem;
        self.conn.execute(
            "UPDATE saved_progress SET problem = ?5, failed_at = ?6, retry_at = ?7,
                                       is_unusable = ?8
             WHERE item_id = ?1 AND state = 'arrived' AND dispatch = ?2 AND at = ?3 AND last = ?4",
            params![
                progress.item_id,
                progress.dispatch,
                progress.at.to_string(),
                progress.last,
                text,
                at.to_string(),
                retry_at.to_string(),
                is_unusable
            ],
        )?;
        Ok(())
    }

    /// The items that were taken back, and what of them is saved but not on their branches yet.
    pub fn unsettled_progress(&self) -> Result<Vec<(Item, SavedProgress)>, StoreError> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "{PROGRESS_OF_ITEMS}
             WHERE p.state = 'saved' AND NOT p.is_settled AND d.outcome = 'taken_back'
               AND {NOT_RESTARTED}
             ORDER BY p.item_id"
        ))?;
        let rows = stmt.query_map([], map_progress)?;
        let saved: Vec<SavedProgress> = rows.collect::<rusqlite::Result<_>>()?;
        let with_item = saved
            .into_iter()
            .map(|progress| Ok((self.item_by_id(progress.item_id)?, progress)));
        with_item.collect()
    }

    /// Record that nothing is left to do for the Saved Progress of an item that was taken back,
    /// and in its history what has become of it, unless there is nothing to say. If it is on the
    /// branch of the item, that has to be worked on in a worktree again, because the branch is
    /// the one of its worktree.
    ///
    /// `false` if another process has done so, or somebody has gone on with the item since.
    pub fn progress_is_settled(
        &mut self,
        progress: &SavedProgress,
        is_on_branch: bool,
        note: Option<&Message>,
    ) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let settled = tx.execute(
            "UPDATE saved_progress SET is_settled = 1
             WHERE item_id = ?1 AND state = 'saved' AND dispatch = ?2 AND at = ?3
               AND NOT is_settled",
            params![progress.item_id, progress.dispatch, progress.at.to_string()],
        )?;
        if settled == 0 {
            return Ok(false);
        }
        let now = now_rfc3339();
        if is_on_branch {
            tx.execute(
                "UPDATE item SET always_worktree = 1, updated_at = ?2 WHERE id = ?1",
                params![progress.item_id, now],
            )?;
        }
        if let Some(note) = note {
            let kind = EventKind::ProgressSaved.as_str();
            tx.execute(
                "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, ?3, ?4)",
                params![progress.item_id, now, kind, note.to_string()],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// The items whose ref has to be removed.
    pub fn progress_to_remove(&self) -> Result<Vec<Item>, StoreError> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {ITEM_COLUMNS_QUALIFIED} FROM saved_progress p JOIN item ON item.id = p.item_id
             WHERE p.state = 'over' ORDER BY p.item_id"
        ))?;
        let items = stmt.query_map([], map_item)?;
        Ok(items.collect::<rusqlite::Result<_>>()?)
    }

    /// Record that the ref of the item is gone.
    pub fn progress_is_removed(&mut self, item_id: i64) -> Result<(), StoreError> {
        let delete = "DELETE FROM saved_progress WHERE item_id = ?1 AND state = 'over'";
        self.conn.execute(delete, [item_id])?;
        Ok(())
    }

    /// Why something that has arrived is not saved, one text for each item.
    pub fn progress_not_saved(&self) -> Result<Vec<String>, StoreError> {
        let arrived = self.arrived_progress(None)?.into_iter();
        Ok(arrived
            .filter_map(|arrived| {
                let problem = arrived.problem?.text;
                let (key, machine) = (&arrived.item.key, &arrived.progress.machine);
                Some(format!("{key}, from {machine}: {problem}"))
            })
            .collect())
    }
}
