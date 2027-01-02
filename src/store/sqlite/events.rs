//! The item event log.

use std::collections::HashMap;
use std::str::FromStr;

use jiff::Timestamp;
use rusqlite::{Connection, Row, params};

use super::agents::is_any_agent;
use super::error::StoreError;
use super::turns::mark_own;
use super::{Store, now_rfc3339, parse_rfc3339};
use crate::domain::{
    CurrentRework, EditDetail, EventKind, EventPayload, ExtraChanges, ItemEvent, Message, Rework,
    ReworkDetail, Status, event_note, reworks_since_acceptance,
};

fn map_event(row: &Row<'_>) -> rusqlite::Result<ItemEvent> {
    let from_status = row
        .get::<_, Option<String>>("from_status")?
        .and_then(|value| Status::from_str(&value).ok());
    let to_status = row
        .get::<_, Option<String>>("to_status")?
        .and_then(|value| Status::from_str(&value).ok());
    let kind: String = row.get("kind")?;
    let payload: Option<String> = row.get("payload_json")?;
    let rework = match EventKind::parse(&kind) {
        Some(EventKind::ReworkRequested | EventKind::AutoReworkRequested) => payload
            .as_deref()
            .and_then(|payload| serde_json::from_str::<ReworkDetail>(payload).ok())
            .filter(|detail| {
                detail.kind.is_some() || detail.agent_kind.is_some() || detail.commit.is_some()
            }),
        _ => None,
    };
    let by_human: bool = row.get("by_human")?;
    let edit = match EventKind::parse(&kind) {
        Some(EventKind::Edited) => payload
            .as_deref()
            .and_then(|payload| EditDetail::read(payload, by_human)),
        _ => None,
    };

    let extra_changes = match EventKind::parse(&kind) {
        Some(EventKind::ExtraChanges) => payload
            .as_deref()
            .and_then(|payload| serde_json::from_str(payload).ok()),
        _ => None,
    };

    Ok(ItemEvent {
        id: row.get("id")?,
        item_id: row.get("item_id")?,
        at: row.get("at")?,
        kind,
        from_status,
        to_status,
        note: row.get("note")?,
        rework,
        edit,
        extra_changes,
        from_machine: row.get("from_machine")?,
    })
}

/// Every event of an item, oldest first.
pub(super) fn events_of(conn: &Connection, item_id: i64) -> Result<Vec<ItemEvent>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, item_id, at, kind, from_status, to_status, note, payload_json, by_human,
                from_machine
         FROM item_event WHERE item_id = ?1 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map([item_id], map_event)?;
    let mut events = Vec::new();
    for row in rows {
        events.push(row?);
    }
    Ok(events)
}

/// The number of the last entry in the history of the item `key`. `None` if it has none.
pub(super) fn last_entry(
    conn: &Connection,
    board_id: i64,
    key: &str,
) -> Result<Option<i64>, StoreError> {
    let last = "SELECT MAX(id) FROM item_event
                WHERE item_id = (SELECT id FROM item WHERE board_id = ?1 AND key = ?2)";
    let mut stmt = conn.prepare_cached(last)?;
    Ok(stmt.query_row(params![board_id, key], |row| row.get(0))?)
}

impl Store {
    /// The number of the last entry in the history of the item `key`. In a copy of the board, every
    /// entry has the same number as on the Main Machine.
    pub fn last_entry(&self, board_id: i64, key: &str) -> Result<Option<i64>, StoreError> {
        last_entry(&self.conn, board_id, key)
    }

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
            edit: None,
            extra_changes: None,
            from_machine: None,
            rework: None,
        })
    }

    /// Record the Extra Changes of merge commits in the history of an item, one event for each.
    pub fn record_extra_changes(
        &mut self,
        item_id: i64,
        extra: &[ExtraChanges],
    ) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        let now = now_rfc3339();
        for changes in extra {
            tx.execute(
                "INSERT INTO item_event (item_id, at, kind, note, payload_json)
                 VALUES (?1, ?2, 'extra_changes', ?3, ?4)",
                params![
                    item_id,
                    now,
                    changes.note().to_string(),
                    EventPayload::ExtraChanges(changes.clone())
                        .to_json_for(EventKind::ExtraChanges)
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Record a push in the history of all items whose work it has brought to the remote: `who`
    /// pushed them to which branch (`place`), and up to which commit. `caller_pane` is where the
    /// command ran.
    pub fn record_push(
        &mut self,
        items: &[i64],
        who: &str,
        place: &str,
        commit: &str,
        caller_pane: Option<&str>,
    ) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        let by_agent = is_any_agent(&tx, caller_pane)?;
        let template = if by_agent {
            event_note::PUSHED_BY_AGENT
        } else {
            event_note::PUSHED
        };
        let note = Message::new(template, [who, place, commit].map(str::to_string)).to_string();
        let now = now_rfc3339();
        for item in items {
            // One that was deleted meanwhile has no history any more.
            let recorded = tx.execute(
                "INSERT INTO item_event (item_id, at, kind, note)
                 SELECT id, ?2, 'pushed', ?3 FROM item WHERE id = ?1",
                params![item, now, note],
            )?;
            if recorded > 0 && !by_agent {
                mark_own(&tx, tx.last_insert_rowid())?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn events_for_item(&self, item_id: i64) -> Result<Vec<ItemEvent>, StoreError> {
        events_of(&self.conn, item_id)
    }

    pub fn events_for_board(
        &self,
        board_id: i64,
    ) -> Result<HashMap<i64, Vec<ItemEvent>>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT e.id, e.item_id, e.at, e.kind, e.from_status, e.to_status, e.note,
                    e.payload_json, e.by_human, e.from_machine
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

    /// Why the items of a board that are in Blocked are blocked, by item id: the last event
    /// that blocked an item or gave a reason while it is blocked. Items without a reason are
    /// left out. One query for the whole board.
    pub fn blocked_reasons(&self, board_id: i64) -> Result<HashMap<i64, ItemEvent>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT e.id, e.item_id, e.at, e.kind, e.from_status, e.to_status, e.note,
                    e.payload_json, e.by_human, e.from_machine
             FROM item i
             JOIN item_event e ON e.id = (
                 SELECT MAX(t.id) FROM item_event t
                 WHERE t.item_id = i.id
                   AND (t.kind = 'blocked' OR t.to_status = 'blocked')
             )
             WHERE i.board_id = ?1 AND i.status = 'blocked' AND i.archived_at IS NULL",
        )?;
        let rows = stmt.query_map([board_id], map_event)?;
        let mut reasons = HashMap::new();
        for row in rows {
            let event: ItemEvent = row?;
            let has_note = event
                .note
                .as_deref()
                .is_some_and(|note| !note.trim().is_empty());
            if has_note {
                reasons.insert(event.item_id, event);
            }
        }
        Ok(reasons)
    }

    /// The latest Rework since each item of the board was last accepted, and how many
    /// there were, by item id, for cards that say that the item is being worked on
    /// again. An item that has been in Review since its latest Rework is left out:
    /// that round is over, also if it was moved back with `item move`. One query for
    /// the whole board, since the cards read it on every refresh.
    pub fn current_reworks(
        &self,
        board_id: i64,
    ) -> Result<HashMap<i64, CurrentRework>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT e.id, e.item_id, e.at, e.kind, e.from_status, e.to_status, e.note,
                    e.payload_json, e.by_human, e.from_machine
             FROM item i
             JOIN item_event e ON e.item_id = i.id
             WHERE i.board_id = ?1
               AND (e.kind IN ('rework_requested', 'auto_rework_requested')
                    OR e.to_status IN ('done', 'review'))
             ORDER BY e.id ASC",
        )?;
        let rows = stmt.query_map([board_id], map_event)?;
        let mut events: HashMap<i64, Vec<ItemEvent>> = HashMap::new();
        for row in rows {
            let event = row?;
            events.entry(event.item_id).or_default().push(event);
        }
        let mut current = HashMap::new();
        for (item_id, events) in events {
            let reworks: Vec<Rework> = reworks_since_acceptance(&events);
            let Some(rework) = CurrentRework::of(&reworks) else {
                continue;
            };
            let latest = events
                .iter()
                .rev()
                .find(|event| Rework::from_event(event).is_some());
            let back_in_review = latest.is_some_and(|latest| {
                let later = events.iter().filter(|event| event.id > latest.id);
                later
                    .into_iter()
                    .any(|event| event.to_status == Some(Status::Review))
            });
            if !back_in_review {
                current.insert(item_id, rework);
            }
        }
        Ok(current)
    }

    /// Since when every item that is In Progress, Blocked or in Review has had that
    /// status, by item id. Like in the report on aging work, that is the last event
    /// that moved it there, or else its last update. One query for the whole board:
    /// each refresh needs all of them.
    pub fn status_since(&self, board_id: i64) -> Result<HashMap<i64, Timestamp>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT i.id, COALESCE((
               SELECT e.at FROM item_event e
               WHERE e.item_id = i.id AND e.to_status = i.status AND e.from_status <> i.status
               ORDER BY e.id DESC LIMIT 1
             ), i.updated_at)
             FROM item i
             WHERE i.board_id = ?1 AND i.archived_at IS NULL
               AND i.status IN ('in_progress', 'blocked', 'review')",
        )?;
        let rows = stmt.query_map([board_id], |row| {
            Ok((row.get(0)?, parse_rfc3339(&row.get::<_, String>(1)?)))
        })?;
        let mut since = HashMap::new();
        for row in rows {
            if let (id, Some(at)) = row? {
                since.insert(id, at);
            }
        }
        Ok(since)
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
    pub fn backdate_item(&mut self, board_id: i64, key: &str, at: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE item SET updated_at = ?1 WHERE board_id = ?2 AND key = ?3",
            params![at, board_id, key],
        )?;
        Ok(())
    }

    /// Test helper: have the last event of an item be from `at`.
    #[cfg(test)]
    pub fn backdate_last_event(&self, item_id: i64, at: &str) {
        let update = "UPDATE item_event SET at = ?2
                      WHERE id = (SELECT MAX(id) FROM item_event WHERE item_id = ?1)";
        let updated = self.conn.execute(update, params![item_id, at]);
        assert_eq!(updated.expect("backdate"), 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::store::sqlite::test_support::*;

    #[test]
    fn a_status_counts_from_the_last_event_that_changed_it() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "work");
        store.backdate_last_event(item.id, "2026-12-01T08:00:00Z");
        let since = |store: &Store| {
            let since = store.status_since(board.id).expect("since");
            since.get(&item.id).map(Timestamp::to_string)
        };
        let entered = Some("2026-12-01T08:00:00Z".to_string());
        assert_eq!(since(&store), entered);

        // These are in the history of the same visit, some with its status.
        start_test_review(&mut store, board.id, &item.key);
        let note = Some("looks good");
        store
            .record_item_event(board.id, &item.key, EventKind::Prompted, note)
            .expect("event");
        assert_eq!(since(&store), entered);

        for (status, at) in [
            (Status::Blocked, "2026-12-02T08:00:00Z"),
            (Status::InProgress, "2026-12-03T08:00:00Z"),
            (Status::Review, "2026-12-04T08:00:00Z"),
        ] {
            store.move_item(board.id, &item.key, status).expect("move");
            store.backdate_last_event(item.id, at);
            assert_eq!(since(&store).as_deref(), Some(at), "{status}");
        }
        store
            .move_item(board.id, &item.key, Status::Done)
            .expect("move");
        assert_eq!(since(&store), None);
    }

    #[test]
    fn only_items_in_flight_on_this_board_have_a_time() {
        let mut store = store();
        let board = board(&mut store);
        let other = store.get_or_create_board("other", "Other", None);
        let other = other.expect("another board");
        let restored = item_in_review(&mut store, board.id, "without a history");
        let archived = item_in_review(&mut store, board.id, "archived");
        store.archive_item(board.id, &archived.key).unwrap();
        item_in_review(&mut store, other.id, "elsewhere");
        store
            .create_item(board.id, &new_item("not started", None), None)
            .expect("item");

        store
            .conn
            .execute("DELETE FROM item_event WHERE item_id = ?1", [restored.id])
            .expect("forget the history");
        store
            .backdate_item(board.id, &restored.key, "2026-12-05T08:00:00Z")
            .expect("backdate");
        let since = store.status_since(board.id).expect("since");
        let updated_at = "2026-12-05T08:00:00Z".parse().expect("a time");
        assert_eq!(since, HashMap::from([(restored.id, updated_at)]));
    }
    #[test]
    fn blocked_reasons_are_the_last_event_of_the_current_block() {
        let mut store = store();
        let board = board(&mut store);
        let other = store
            .get_or_create_board("other", "Other", None)
            .expect("board");
        let mut working = |board_id: i64, title: &str| {
            let item = store
                .create_item(board_id, &new_item(title, None), None)
                .expect("item");
            store.move_item(board_id, &item.key, Status::Ready).unwrap();
            store
                .start_item_link(board_id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
                .unwrap();
            item.key
        };
        let key = working(board.id, "with a reason");
        let without = working(board.id, "without a reason");
        let archived = working(board.id, "archived");
        let elsewhere = working(other.id, "elsewhere");
        store.block_item(board.id, &without, None, None).unwrap();
        store
            .block_item(board.id, &archived, Some("archived"), None)
            .unwrap();
        store.archive_item(board.id, &archived).unwrap();
        store
            .block_item(other.id, &elsewhere, Some("other board"), None)
            .unwrap();
        let item = store
            .block_item(board.id, &key, Some("waiting for the API key"), None)
            .expect("block with a reason");

        let reasons = store.blocked_reasons(board.id).expect("reasons");
        assert_eq!(reasons.len(), 1);
        let event = &reasons[&item.id];
        assert_eq!(event.note.as_deref(), Some("waiting for the API key"));
        assert_eq!(event.kind, "blocked");

        // Another reason while it is blocked takes the place of the first.
        store
            .record_item_event(board.id, &key, EventKind::Blocked, Some("now the database"))
            .unwrap();
        let reasons = store.blocked_reasons(board.id).expect("reasons");
        assert_eq!(reasons[&item.id].note.as_deref(), Some("now the database"));

        // Unblocked, it has no reason; blocked again without one, neither.
        store.unblock_item(board.id, &key, None, None).unwrap();
        assert!(store.blocked_reasons(board.id).unwrap().is_empty());
        store.block_item(board.id, &key, None, None).unwrap();
        assert!(store.blocked_reasons(board.id).unwrap().is_empty());
    }
}
