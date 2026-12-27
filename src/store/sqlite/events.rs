//! The item event log.

use std::collections::HashMap;
use std::str::FromStr;

use rusqlite::{Connection, Row, params};

use super::error::StoreError;
use super::{Store, now_rfc3339};
use crate::domain::{EventKind, ItemEvent, Status};

fn map_event(row: &Row<'_>) -> rusqlite::Result<ItemEvent> {
    let from_status = row
        .get::<_, Option<String>>("from_status")?
        .and_then(|value| Status::from_str(&value).ok());
    let to_status = row
        .get::<_, Option<String>>("to_status")?
        .and_then(|value| Status::from_str(&value).ok());

    Ok(ItemEvent {
        id: row.get("id")?,
        item_id: row.get("item_id")?,
        at: row.get("at")?,
        kind: row.get("kind")?,
        from_status,
        to_status,
        note: row.get("note")?,
    })
}

/// Every event of an item, oldest first.
pub(super) fn events_of(conn: &Connection, item_id: i64) -> Result<Vec<ItemEvent>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, item_id, at, kind, from_status, to_status, note
         FROM item_event WHERE item_id = ?1 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map([item_id], map_event)?;
    let mut events = Vec::new();
    for row in rows {
        events.push(row?);
    }
    Ok(events)
}

impl Store {
    /// Append an informational event that does not change the item's status.
    ///
    /// Used for actions such as sending a prompt to a linked agent. The note
    /// is stored verbatim; callers are responsible for truncating long text.
    pub fn record_item_event(
        &mut self,
        board_id: i64,
        key: &str,
        kind: EventKind,
        note: Option<&str>,
    ) -> Result<ItemEvent, StoreError> {
        let kind = kind.as_str();
        let item = self
            .get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let at = now_rfc3339();
        self.conn.execute(
            "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, ?3, ?4)",
            params![item.id, at, kind, note],
        )?;
        Ok(ItemEvent {
            id: self.conn.last_insert_rowid(),
            item_id: item.id,
            at,
            kind: kind.to_string(),
            from_status: None,
            to_status: None,
            note: note.map(str::to_string),
        })
    }

    pub fn events_for_item(&self, item_id: i64) -> Result<Vec<ItemEvent>, StoreError> {
        events_of(&self.conn, item_id)
    }

    pub fn events_for_board(
        &self,
        board_id: i64,
    ) -> Result<HashMap<i64, Vec<ItemEvent>>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT e.id, e.item_id, e.at, e.kind, e.from_status, e.to_status, e.note
             FROM item_event e
             JOIN item i ON i.id = e.item_id
             WHERE i.board_id = ?1
             ORDER BY e.id ASC",
        )?;
        let rows = stmt.query_map([board_id], map_event)?;
        let mut events: HashMap<i64, Vec<ItemEvent>> = HashMap::new();
        for row in rows {
            let event = row?;
            events.entry(event.item_id).or_default().push(event);
        }
        Ok(events)
    }

    /// Test helper: move a sprint's dates (and its scope events) into the past.
    #[cfg(test)]
    pub fn backdate_sprint(
        &mut self,
        sprint_id: i64,
        starts_on: &str,
        ends_on: &str,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE sprint SET starts_on = ?1, ends_on = ?2 WHERE id = ?3",
            params![starts_on, ends_on, sprint_id],
        )?;
        self.conn.execute(
            "UPDATE item_event SET at = ?1
             WHERE kind = 'added_to_sprint'
               AND json_extract(payload_json, '$.sprint_id') = ?2",
            params![format!("{starts_on}T09:00:00Z"), sprint_id],
        )?;
        Ok(())
    }

    /// Test helper: backdate `updated_at` so the settle grace has elapsed
    /// without sleeping in tests.
    #[cfg(test)]
    pub(super) fn backdate_item(
        &mut self,
        board_id: i64,
        key: &str,
        at: &str,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE item SET updated_at = ?1 WHERE board_id = ?2 AND key = ?3",
            params![at, board_id, key],
        )?;
        Ok(())
    }
}
