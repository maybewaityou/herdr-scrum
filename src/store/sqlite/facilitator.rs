//! What the Facilitator keeps between polls.
//!
//! When a sprint's Review and Retrospective were held is domain history and
//! lives on the sprint. Board-level reminder marks (which day the standup
//! digest went out, which sprint's end was announced) are only the
//! Facilitator's memory of what it already said: they live in their own
//! table, are not part of backups and may be lost without harm.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, params};

use super::{Store, StoreError, now_rfc3339};
use crate::domain::{EventKind, ScrumEvent};

impl Store {
    /// Record that `event` was held for a sprint (the latest time wins).
    pub fn record_scrum_event_held(
        &mut self,
        sprint_id: i64,
        event: ScrumEvent,
    ) -> Result<(), StoreError> {
        let column = match event {
            ScrumEvent::SprintReview => "review_held_at",
            ScrumEvent::Retrospective => "retro_held_at",
        };
        self.conn.execute(
            &format!("UPDATE sprint SET {column} = ?1 WHERE id = ?2"),
            params![now_rfc3339(), sprint_id],
        )?;
        Ok(())
    }

    /// Every reminder mark of a board, `key -> value`.
    pub fn facilitator_marks(&self, board_id: i64) -> Result<HashMap<String, String>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT key, value FROM facilitator_mark WHERE board_id = ?1")?;
        let rows = stmt.query_map([board_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_facilitator_mark(
        &mut self,
        board_id: i64,
        key: &str,
        value: &str,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO facilitator_mark (board_id, key, value, at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(board_id, key) DO UPDATE SET value = excluded.value, at = excluded.at",
            params![board_id, key, value, now_rfc3339()],
        )?;
        Ok(())
    }

    /// When anything last happened on the board's items, ignoring the
    /// Facilitator's own escalations (they must not keep a board "active").
    pub fn last_activity_at(&self, board_id: i64) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT MAX(e.at) FROM item_event e JOIN item i ON i.id = e.item_id
                 WHERE i.board_id = ?1 AND e.kind <> ?2",
                params![board_id, EventKind::Escalated.as_str()],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{board, new_item, store};
    use crate::domain::{EventKind, ScrumEvent};

    #[test]
    fn records_when_review_and_retro_were_held() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store.start_sprint(board.id, "S1", 7, None).expect("sprint");
        assert!(sprint.review_held_at.is_none());
        assert!(sprint.retro_held_at.is_none());

        store
            .record_scrum_event_held(sprint.id, ScrumEvent::SprintReview)
            .expect("review");
        let reloaded = store.sprint_by_id(sprint.id).unwrap().unwrap();
        assert!(reloaded.review_held_at.is_some());
        assert!(reloaded.retro_held_at.is_none());

        store
            .record_scrum_event_held(sprint.id, ScrumEvent::Retrospective)
            .expect("retro");
        let reloaded = store.sprint_by_id(sprint.id).unwrap().unwrap();
        assert!(reloaded.retro_held_at.is_some());
    }

    #[test]
    fn marks_are_per_board_and_overwrite() {
        let mut store = store();
        let board = board(&mut store);
        let other = store
            .get_or_create_board("other", "Other", None)
            .expect("other board");

        store
            .set_facilitator_mark(board.id, "standup", "2026-12-10")
            .unwrap();
        store
            .set_facilitator_mark(board.id, "standup", "2026-12-11")
            .unwrap();
        store
            .set_facilitator_mark(other.id, "standup", "2026-12-01")
            .unwrap();

        let marks = store.facilitator_marks(board.id).unwrap();
        assert_eq!(marks.len(), 1);
        assert_eq!(marks["standup"], "2026-12-11");
        assert_eq!(
            store.facilitator_marks(other.id).unwrap()["standup"],
            "2026-12-01"
        );
    }

    #[test]
    fn last_activity_ignores_escalations() {
        let mut store = store();
        let board = board(&mut store);
        assert_eq!(store.last_activity_at(board.id).unwrap(), None);

        let item = store
            .create_item(board.id, &new_item("work", None), None)
            .expect("item");
        let created = store.last_activity_at(board.id).unwrap().expect("activity");

        store
            .conn
            .execute("UPDATE item_event SET at = '2026-01-01T00:00:00Z'", [])
            .unwrap();
        store
            .record_item_event(
                board.id,
                &item.key,
                EventKind::Escalated,
                Some("impediment"),
            )
            .unwrap();
        assert_eq!(
            store.last_activity_at(board.id).unwrap().as_deref(),
            Some("2026-01-01T00:00:00Z"),
            "the escalation is not activity (was {created})"
        );
    }
}
