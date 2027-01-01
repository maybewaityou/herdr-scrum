//! Definition of Done checks and the Product Goal.

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::error::StoreError;
use super::{Store, clean_text, now_rfc3339};
use crate::domain::{
    DodCheckResult, DomainError, EventKind, EventPayload, Message, ProductGoal, ProductGoalState,
    Value, event_note, short_commit,
};

fn map_product_goal(row: &Row<'_>) -> rusqlite::Result<ProductGoal> {
    let state: String = row.get("state")?;
    Ok(ProductGoal {
        id: row.get("id")?,
        board_id: row.get("board_id")?,
        text: row.get("text")?,
        state: ProductGoalState::parse(&state).unwrap_or(ProductGoalState::Abandoned),
        created_at: row.get("created_at")?,
        closed_at: row.get("closed_at")?,
        note: row.get("note")?,
    })
}

/// Write a `dod_checked` event.
///
/// The full results are kept in the event payload so later views can show
/// which entries passed; the note is a one-line summary for the history. `not_run` are the
/// checks that did not run because an earlier one failed: the total counts them and the note
/// says how many there are, but the payload holds only the results that ran.
pub(super) fn insert_dod_check(
    conn: &Connection,
    item_id: i64,
    results: &[DodCheckResult],
    not_run: usize,
) -> Result<(), StoreError> {
    let passed = results.iter().filter(|result| result.passed).count();
    let commit = results.iter().find_map(|result| result.commit.as_deref());
    let failed: Vec<&str> = results
        .iter()
        .filter(|result| !result.passed)
        .map(|result| result.text.as_str())
        .collect();
    let template = match (commit, failed.is_empty(), not_run > 0) {
        (Some(_), true, true) => event_note::CHECKED_COMMIT_NOT_RUN,
        (Some(_), false, true) => event_note::CHECKED_COMMIT_WITH_FAILURES_NOT_RUN,
        (Some(_), true, false) => event_note::CHECKED_COMMIT,
        (Some(_), false, false) => event_note::CHECKED_COMMIT_WITH_FAILURES,
        (None, true, true) => event_note::CHECKED_NOT_RUN,
        (None, false, true) => event_note::CHECKED_WITH_FAILURES_NOT_RUN,
        (None, true, false) => event_note::CHECKED,
        (None, false, false) => event_note::CHECKED_WITH_FAILURES,
    };
    let total = results.len() + not_run;
    let mut values = vec![passed.to_string(), total.to_string()];
    values.extend(commit.map(|commit| short_commit(commit).to_string()));
    values.extend((!failed.is_empty()).then(|| failed.join(", ")));
    values.extend((not_run > 0).then(|| not_run.to_string()));
    let values = values.into_iter().map(Value::Text).collect();
    let note = Message::parts(template, values).to_string();
    conn.execute(
        "INSERT INTO item_event (item_id, at, kind, note, payload_json)
         VALUES (?1, ?2, 'dod_checked', ?3, ?4)",
        params![
            item_id,
            now_rfc3339(),
            note,
            EventPayload::DodChecked(results.to_vec()).to_json_for(EventKind::DodChecked)
        ],
    )?;
    Ok(())
}

impl Store {
    /// Record a Definition of Done check run as a `dod_checked` event.
    pub fn record_dod_check(
        &mut self,
        board_id: i64,
        key: &str,
        results: &[DodCheckResult],
    ) -> Result<(), StoreError> {
        let item = self
            .get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        insert_dod_check(&self.conn, item.id, results, 0)
    }

    /// The latest DoD check run during the item's current Review visit.
    ///
    /// A run from an earlier visit describes code that has since been
    /// reworked, so only runs after the item last entered Review count. Done
    /// items keep the run that gated their acceptance.
    pub fn latest_dod_check(
        &self,
        item_id: i64,
    ) -> Result<Option<(String, Vec<DodCheckResult>)>, StoreError> {
        let entered =
            "to_status = 'review' AND from_status IS NOT NULL AND from_status <> 'review'";
        self.latest_dod_check_since(item_id, entered)
    }

    /// The results of the latest run since the item last left Review, if it ever did. That can
    /// also be one from before it came there again, such as the one of its agent.
    pub fn latest_dod_check_since_rework(
        &self,
        item_id: i64,
    ) -> Result<Option<Vec<DodCheckResult>>, StoreError> {
        let left = "from_status = 'review' AND to_status <> 'review'";
        let latest = self.latest_dod_check_since(item_id, left)?;
        Ok(latest.map(|(_, results)| results))
    }

    /// The latest one after the last event for which the SQL condition `since` holds, with the
    /// time at which it ended.
    fn latest_dod_check_since(
        &self,
        item_id: i64,
        since: &str,
    ) -> Result<Option<(String, Vec<DodCheckResult>)>, StoreError> {
        let row: Option<(String, Option<String>)> = self
            .conn
            .query_row(
                &format!(
                    "SELECT at, payload_json FROM item_event
                     WHERE item_id = ?1 AND kind = 'dod_checked'
                       AND id > COALESCE((
                         SELECT MAX(id) FROM item_event WHERE item_id = ?1 AND {since}
                       ), 0)
                     ORDER BY id DESC LIMIT 1"
                ),
                [item_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(row.map(|(at, payload)| {
            let results = payload
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or_default();
            (at, results)
        }))
    }

    /// The board's active Product Goal, if any.
    pub fn active_product_goal(&self, board_id: i64) -> Result<Option<ProductGoal>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, board_id, text, state, created_at, closed_at, note
                 FROM product_goal WHERE board_id = ?1 AND state = 'active'",
                [board_id],
                map_product_goal,
            )
            .optional()?)
    }

    /// Every Product Goal of the board, newest first.
    pub fn product_goals(&self, board_id: i64) -> Result<Vec<ProductGoal>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, board_id, text, state, created_at, closed_at, note
             FROM product_goal WHERE board_id = ?1 ORDER BY id DESC",
        )?;
        let rows = stmt.query_map([board_id], map_product_goal)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Set a new Product Goal. Only one goal may be active at a time.
    pub fn set_product_goal(
        &mut self,
        board_id: i64,
        text: &str,
    ) -> Result<ProductGoal, StoreError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(StoreError::Domain(DomainError::EmptyTitle));
        }
        if let Some(active) = self.active_product_goal(board_id)? {
            return Err(StoreError::ActiveProductGoalExists(active.text));
        }
        let tx = self.write_tx()?;
        tx.execute(
            "INSERT INTO product_goal (board_id, text, state, created_at)
             VALUES (?1, ?2, 'active', ?3)",
            params![board_id, text, now_rfc3339()],
        )?;
        tx.commit()?;
        self.active_product_goal(board_id)?
            .ok_or(StoreError::NoActiveProductGoal)
    }

    /// Close the active Product Goal as achieved or abandoned.
    pub fn close_product_goal(
        &mut self,
        board_id: i64,
        state: ProductGoalState,
        note: Option<&str>,
    ) -> Result<ProductGoal, StoreError> {
        let active = self
            .active_product_goal(board_id)?
            .ok_or(StoreError::NoActiveProductGoal)?;
        let tx = self.write_tx()?;
        tx.execute(
            "UPDATE product_goal SET state = ?1, closed_at = ?2, note = ?3 WHERE id = ?4",
            params![state.as_str(), now_rfc3339(), clean_text(note), active.id],
        )?;
        tx.commit()?;
        Ok(self.conn.query_row(
            "SELECT id, board_id, text, state, created_at, closed_at, note
                 FROM product_goal WHERE id = ?1",
            [active.id],
            map_product_goal,
        )?)
    }
}
