//! Sprint lifecycle: starting, scheduling, editing and looking sprints up.

use jiff::{ToSpan, ZonedDateTime, civil::Date};
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::error::StoreError;
use super::items::query_item;
use super::{Store, now_rfc3339};
use crate::domain::{GoalOutcome, GoalProgress, Item, Sprint, SprintState, is_valid_sprint_length};

/// Mark or unmark an item as directly serving the Sprint Goal, in the caller's transaction.
pub(super) fn set_goal_item_in_tx(
    tx: &rusqlite::Transaction<'_>,
    board_id: i64,
    key: &str,
    goal_item: bool,
    now: &str,
) -> Result<(), StoreError> {
    let item =
        query_item(tx, board_id, key)?.ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
    if item.goal_item != goal_item {
        tx.execute(
            "UPDATE item SET goal_item = ?1, updated_at = ?2 WHERE id = ?3",
            params![goal_item, now, item.id],
        )?;
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, 'edited', ?3)",
            params![
                item.id,
                now,
                if goal_item {
                    "marked as Sprint Goal item"
                } else {
                    "no longer a Sprint Goal item"
                }
            ],
        )?;
    }
    Ok(())
}

/// Link a sprint to its requirements document, or clear the link, in the caller's
/// transaction.
pub(super) fn set_sprint_requirements_in_tx(
    conn: &rusqlite::Connection,
    board_id: i64,
    sprint_id: i64,
    path: Option<&str>,
) -> Result<(), StoreError> {
    let changed = conn.execute(
        "UPDATE sprint SET requirements_path = ?1 WHERE id = ?2 AND board_id = ?3",
        params![path, sprint_id, board_id],
    )?;
    if changed == 0 {
        return Err(StoreError::SprintNotFound(sprint_id.to_string()));
    }
    Ok(())
}

pub(super) fn map_sprint(row: &Row<'_>) -> rusqlite::Result<Sprint> {
    let state: String = row.get("state")?;
    Ok(Sprint {
        id: row.get("id")?,
        board_id: row.get("board_id")?,
        name: row.get("name")?,
        goal: row.get("goal")?,
        starts_on: row.get("starts_on")?,
        ends_on: row.get("ends_on")?,
        state: SprintState::parse(&state).unwrap_or(SprintState::Planned),
        velocity_points: row
            .get::<_, Option<i64>>("velocity_points")?
            .map(|p| p.max(0) as u32),
        created_at: row.get("created_at")?,
        closed_at: row.get("closed_at")?,
        requirements_path: row.get("requirements_path")?,
        capacity_points: row
            .get::<_, Option<i64>>("capacity_points")?
            .map(|points| points.max(0) as u32),
        committed_points: row
            .get::<_, Option<i64>>("committed_points")?
            .map(|points| points.max(0) as u32),
        goal_met: row
            .get::<_, Option<String>>("goal_met")?
            .and_then(|value| GoalOutcome::parse(&value)),
        goal_note: row.get("goal_note")?,
        goal_progress: match (
            row.get::<_, Option<i64>>("goal_items_done")?,
            row.get::<_, Option<i64>>("goal_items_total")?,
        ) {
            (Some(done), Some(total)) => Some(GoalProgress {
                done: done.max(0) as u32,
                total: total.max(0) as u32,
            }),
            _ => None,
        },
        cancel_reason: row.get("cancel_reason")?,
        scope_added_points: row
            .get::<_, Option<i64>>("scope_added_points")?
            .map(|points| points.max(0) as u32),
        scope_removed_points: row
            .get::<_, Option<i64>>("scope_removed_points")?
            .map(|points| points.max(0) as u32),
        review_held_at: row.get("review_held_at")?,
        retro_held_at: row.get("retro_held_at")?,
    })
}

pub(super) fn validated_sprint_name(name: &str) -> Result<&str, StoreError> {
    let name = name.trim();
    if name.is_empty() {
        Err(StoreError::EmptySprintName)
    } else {
        Ok(name)
    }
}

/// The active sprint of a board, read through `conn`, which may be a transaction.
pub(super) fn active_sprint(
    conn: &Connection,
    board_id: i64,
) -> Result<Option<Sprint>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT id, board_id, name, goal, starts_on, ends_on, state,
                    velocity_points, created_at, closed_at,
                    requirements_path, capacity_points, committed_points, goal_met, goal_note,
                    goal_items_done, goal_items_total, cancel_reason,
                    scope_added_points, scope_removed_points, review_held_at, retro_held_at
             FROM sprint
             WHERE board_id = ?1 AND state = 'active'
             ORDER BY id DESC LIMIT 1",
            [board_id],
            map_sprint,
        )
        .optional()?)
}

/// Whether a sprint of the board already has `name`, other than `except_id`.
pub(super) fn sprint_name_taken(
    conn: &Connection,
    board_id: i64,
    name: &str,
    except_id: Option<i64>,
) -> Result<bool, StoreError> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sprint
         WHERE board_id = ?1 AND name = ?2 AND (?3 IS NULL OR id <> ?3)",
        params![board_id, name, except_id],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

/// Fields that can be changed on an active or planned sprint.
#[derive(Debug, Clone, Default)]
pub struct SprintEdit {
    pub name: Option<String>,
    /// New total length in days, counted from `starts_on`.
    pub days: Option<u32>,
    /// `Some(None)` clears the goal; `Some(Some(text))` sets it.
    pub goal: Option<Option<String>>,
}

#[derive(Debug, Clone, Copy, Default)]
pub enum SprintFilter {
    #[default]
    All,
    Current,
    Backlog,
    /// Every unfinished item, plus the Done and Cancelled ones of the active
    /// sprint. Without an active sprint, only those of finished sprints are
    /// left out.
    CurrentWork,
}

impl Store {
    pub fn start_sprint(
        &mut self,
        board_id: i64,
        name: &str,
        days: u32,
        goal: Option<&str>,
    ) -> Result<Sprint, StoreError> {
        let name = validated_sprint_name(name)?;
        if !is_valid_sprint_length(days) {
            return Err(StoreError::InvalidSprintDays(days));
        }

        let today = ZonedDateTime::now().date();
        let ends = today
            .checked_add(i64::from(days - 1).days())
            .map_err(|_| StoreError::InvalidSprintDays(days))?;
        let now = now_rfc3339();

        let tx = self.write_tx()?;
        if let Some(active) = active_sprint(&tx, board_id)? {
            return Err(StoreError::ActiveSprintExists(active.name));
        }
        if sprint_name_taken(&tx, board_id, name, None)? {
            return Err(StoreError::SprintNameExists(name.to_string()));
        }
        tx.execute(
            "INSERT INTO sprint
               (board_id, name, goal, starts_on, ends_on, state, velocity_points,
                created_at, closed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'active', NULL, ?6, NULL)",
            params![
                board_id,
                name,
                goal,
                today.strftime("%Y-%m-%d").to_string(),
                ends.strftime("%Y-%m-%d").to_string(),
                now,
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;

        self.sprint_by_id(id)?
            .ok_or(StoreError::NoActiveSprint(board_id))
    }

    /// Create a sprint in the `planned` state. Activating it later restarts
    /// the timebox from the activation date.
    pub fn schedule_sprint(
        &mut self,
        board_id: i64,
        name: &str,
        days: u32,
        goal: Option<&str>,
    ) -> Result<Sprint, StoreError> {
        let name = validated_sprint_name(name)?;
        if !is_valid_sprint_length(days) {
            return Err(StoreError::InvalidSprintDays(days));
        }

        let today = ZonedDateTime::now().date();
        let ends = today
            .checked_add(i64::from(days - 1).days())
            .map_err(|_| StoreError::InvalidSprintDays(days))?;
        let now = now_rfc3339();

        let tx = self.write_tx()?;
        if sprint_name_taken(&tx, board_id, name, None)? {
            return Err(StoreError::SprintNameExists(name.to_string()));
        }
        tx.execute(
            "INSERT INTO sprint
               (board_id, name, goal, starts_on, ends_on, state, velocity_points,
                created_at, closed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'planned', NULL, ?6, NULL)",
            params![
                board_id,
                name,
                goal,
                today.strftime("%Y-%m-%d").to_string(),
                ends.strftime("%Y-%m-%d").to_string(),
                now,
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        self.sprint_by_id(id)?
            .ok_or(StoreError::SprintNotFound(name.to_string()))
    }

    /// Activate a planned sprint, restarting its timebox from today.
    pub fn start_planned_sprint(
        &mut self,
        board_id: i64,
        name: &str,
    ) -> Result<Sprint, StoreError> {
        let name = name.trim();
        let tx = self.write_tx()?;
        if let Some(active) = active_sprint(&tx, board_id)? {
            return Err(StoreError::ActiveSprintExists(active.name));
        }

        let sprint = tx
            .query_row(
                "SELECT id, board_id, name, goal, starts_on, ends_on, state,
                        velocity_points, created_at, closed_at,
                        requirements_path, capacity_points, committed_points, goal_met, goal_note,
                        goal_items_done, goal_items_total, cancel_reason,
                        scope_added_points, scope_removed_points, review_held_at, retro_held_at
                 FROM sprint
                 WHERE board_id = ?1 AND name = ?2
                 ORDER BY id DESC LIMIT 1",
                params![board_id, name],
                map_sprint,
            )
            .optional()?
            .ok_or_else(|| StoreError::SprintNotFound(name.to_string()))?;
        if sprint.state != SprintState::Planned {
            return Err(StoreError::SprintNotPlanned(sprint.name, sprint.state));
        }

        let days = sprint
            .total_days()
            .and_then(|days| u32::try_from(days).ok())
            .filter(|days| *days >= 1)
            .ok_or_else(|| StoreError::InvalidSprintDates(sprint.name.clone()))?;
        // Planned sprints scheduled before the one-month cap must be
        // shortened (`sprint edit --days`) before they can start.
        if !is_valid_sprint_length(days) {
            return Err(StoreError::InvalidSprintDays(days));
        }
        let today = ZonedDateTime::now().date();
        let ends = today
            .checked_add(i64::from(days - 1).days())
            .map_err(|_| StoreError::InvalidSprintDays(days))?;

        tx.execute(
            "UPDATE sprint
             SET state = 'active', starts_on = ?1, ends_on = ?2, closed_at = NULL
             WHERE id = ?3",
            params![
                today.strftime("%Y-%m-%d").to_string(),
                ends.strftime("%Y-%m-%d").to_string(),
                sprint.id
            ],
        )?;
        tx.commit()?;
        self.sprint_by_id(sprint.id)?
            .ok_or_else(|| StoreError::SprintNotFound(name.to_string()))
    }

    pub fn sprint_by_name(&self, board_id: i64, name: &str) -> Result<Option<Sprint>, StoreError> {
        let name = name.trim();
        Ok(self
            .conn
            .query_row(
                "SELECT id, board_id, name, goal, starts_on, ends_on, state,
                        velocity_points, created_at, closed_at,
                        requirements_path, capacity_points, committed_points, goal_met, goal_note,
                        goal_items_done, goal_items_total, cancel_reason,
                        scope_added_points, scope_removed_points, review_held_at, retro_held_at
                 FROM sprint
                 WHERE board_id = ?1 AND name = ?2
                 ORDER BY id DESC LIMIT 1",
                params![board_id, name],
                map_sprint,
            )
            .optional()?)
    }

    /// The oldest planned sprint, used to hint what comes next.
    pub fn next_planned_sprint(&self, board_id: i64) -> Result<Option<Sprint>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, board_id, name, goal, starts_on, ends_on, state,
                        velocity_points, created_at, closed_at,
                        requirements_path, capacity_points, committed_points, goal_met, goal_note,
                        goal_items_done, goal_items_total, cancel_reason,
                        scope_added_points, scope_removed_points, review_held_at, retro_held_at
                 FROM sprint
                 WHERE board_id = ?1 AND state = 'planned'
                 ORDER BY id ASC LIMIT 1",
                [board_id],
                map_sprint,
            )
            .optional()?)
    }

    /// Edit an active or planned sprint. Closed sprints are read-only.
    pub fn update_sprint(
        &mut self,
        board_id: i64,
        sprint_id: i64,
        edit: &SprintEdit,
    ) -> Result<Sprint, StoreError> {
        let tx = self.write_tx()?;
        let sprint = tx
            .query_row(
                "SELECT id, board_id, name, goal, starts_on, ends_on, state,
                        velocity_points, created_at, closed_at,
                        requirements_path, capacity_points, committed_points, goal_met, goal_note,
                        goal_items_done, goal_items_total, cancel_reason,
                        scope_added_points, scope_removed_points, review_held_at, retro_held_at
                 FROM sprint WHERE id = ?1",
                [sprint_id],
                map_sprint,
            )
            .optional()?
            .filter(|sprint| sprint.board_id == board_id)
            .ok_or_else(|| StoreError::SprintNotFound(sprint_id.to_string()))?;
        match sprint.state {
            SprintState::Closed => return Err(StoreError::SprintClosed(sprint.name)),
            SprintState::Cancelled => return Err(StoreError::SprintCancelled(sprint.name)),
            SprintState::Planned | SprintState::Active => {}
        }

        let name = match &edit.name {
            Some(name) => validated_sprint_name(name)?,
            None => sprint.name.as_str(),
        };
        if name != sprint.name.as_str() && sprint_name_taken(&tx, board_id, name, Some(sprint.id))?
        {
            return Err(StoreError::SprintNameExists(name.to_string()));
        }

        let days = match edit.days {
            Some(days) if is_valid_sprint_length(days) => days,
            Some(days) => return Err(StoreError::InvalidSprintDays(days)),
            // Keep the stored length when only the name/goal changes, even
            // for a sprint created before the one-month cap.
            None => sprint
                .total_days()
                .and_then(|days| u32::try_from(days).ok())
                .filter(|days| *days >= 1)
                .ok_or_else(|| StoreError::InvalidSprintDates(sprint.name.clone()))?,
        };
        let starts = sprint
            .starts_on
            .parse::<Date>()
            .map_err(|_| StoreError::InvalidSprintDates(sprint.name.clone()))?;
        let ends = starts
            .checked_add(i64::from(days - 1).days())
            .map_err(|_| StoreError::InvalidSprintDays(days))?;

        let goal = match &edit.goal {
            Some(value) => value
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
            None => sprint.goal.clone(),
        };

        tx.execute(
            "UPDATE sprint SET name = ?1, goal = ?2, ends_on = ?3 WHERE id = ?4",
            params![name, goal, ends.strftime("%Y-%m-%d").to_string(), sprint.id],
        )?;
        tx.commit()?;
        self.sprint_by_id(sprint.id)?
            .ok_or_else(|| StoreError::SprintNotFound(name.to_string()))
    }

    pub fn current_sprint(&self, board_id: i64) -> Result<Option<Sprint>, StoreError> {
        active_sprint(&self.conn, board_id)
    }

    pub fn sprint_by_id(&self, id: i64) -> Result<Option<Sprint>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, board_id, name, goal, starts_on, ends_on, state,
                        velocity_points, created_at, closed_at,
                        requirements_path, capacity_points, committed_points, goal_met, goal_note,
                        goal_items_done, goal_items_total, cancel_reason,
                        scope_added_points, scope_removed_points, review_held_at, retro_held_at
                 FROM sprint WHERE id = ?1",
                [id],
                map_sprint,
            )
            .optional()?)
    }

    pub fn last_closed_sprint(&self, board_id: i64) -> Result<Option<Sprint>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, board_id, name, goal, starts_on, ends_on, state,
                        velocity_points, created_at, closed_at,
                        requirements_path, capacity_points, committed_points, goal_met, goal_note,
                        goal_items_done, goal_items_total, cancel_reason,
                        scope_added_points, scope_removed_points, review_held_at, retro_held_at
                 FROM sprint
                 WHERE board_id = ?1 AND state = 'closed'
                 ORDER BY closed_at DESC, id DESC LIMIT 1",
                [board_id],
                map_sprint,
            )
            .optional()?)
    }

    /// All sprints for a board, newest first: active first, then history.
    pub fn list_sprints(&self, board_id: i64) -> Result<Vec<Sprint>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, board_id, name, goal, starts_on, ends_on, state,
                    velocity_points, created_at, closed_at,
                    requirements_path, capacity_points, committed_points, goal_met, goal_note,
                        goal_items_done, goal_items_total, cancel_reason,
                        scope_added_points, scope_removed_points, review_held_at, retro_held_at
             FROM sprint WHERE board_id = ?1 ORDER BY id DESC",
        )?;
        let rows = stmt.query_map([board_id], map_sprint)?;
        let mut sprints = Vec::new();
        for row in rows {
            sprints.push(row?);
        }
        Ok(sprints)
    }

    /// Set or clear a sprint's capacity without touching its timebox.
    pub fn set_sprint_capacity(
        &mut self,
        board_id: i64,
        sprint_id: i64,
        capacity: Option<u32>,
    ) -> Result<Sprint, StoreError> {
        let changed = self.conn.execute(
            "UPDATE sprint SET capacity_points = ?1 WHERE id = ?2 AND board_id = ?3",
            params![capacity, sprint_id, board_id],
        )?;
        if changed == 0 {
            return Err(StoreError::SprintNotFound(sprint_id.to_string()));
        }
        self.sprint_by_id(sprint_id)?
            .ok_or_else(|| StoreError::SprintNotFound(sprint_id.to_string()))
    }

    /// Mark or unmark items as directly serving the Sprint Goal.
    pub fn set_goal_item(
        &mut self,
        board_id: i64,
        key: &str,
        goal_item: bool,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        set_goal_item_in_tx(&tx, board_id, key, goal_item, &now_rfc3339())?;
        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{MAX_SPRINT_DAYS, SprintState, Status};
    use crate::store::sqlite::error::StoreError;
    use crate::store::sqlite::test_support::*;

    #[test]
    fn sprints_last_one_month_or_less() {
        let mut store = store();
        let board = board(&mut store);

        let error = store
            .start_sprint(board.id, "too-long", MAX_SPRINT_DAYS + 1, None)
            .expect_err("over one month");
        assert!(matches!(error, StoreError::InvalidSprintDays(32)));
        store
            .schedule_sprint(board.id, "planned", MAX_SPRINT_DAYS + 1, None)
            .expect_err("scheduling over one month");
        let sprint = store
            .start_sprint(board.id, "month", MAX_SPRINT_DAYS, None)
            .expect("one month");
        assert_eq!(sprint.total_days(), Some(i64::from(MAX_SPRINT_DAYS)));
    }

    #[test]
    fn legacy_long_sprints_can_be_renamed_but_must_shrink_before_starting() {
        let mut store = store();
        let board = board(&mut store);
        let planned = store
            .schedule_sprint(board.id, "legacy", 14, None)
            .expect("planned");
        // Simulate a sprint scheduled before the one-month cap.
        store
            .conn
            .execute(
                "UPDATE sprint SET ends_on = date(starts_on, '+59 days') WHERE id = ?1",
                [planned.id],
            )
            .expect("stretch");

        let renamed = store
            .update_sprint(
                board.id,
                planned.id,
                &SprintEdit {
                    name: Some("legacy-renamed".to_string()),
                    days: None,
                    goal: None,
                },
            )
            .expect("rename keeps the stored length");
        assert_eq!(renamed.total_days(), Some(60));

        let error = store
            .start_planned_sprint(board.id, "legacy-renamed")
            .expect_err("too long to start");
        assert!(matches!(error, StoreError::InvalidSprintDays(60)));

        store
            .update_sprint(
                board.id,
                planned.id,
                &SprintEdit {
                    name: None,
                    days: Some(14),
                    goal: None,
                },
            )
            .expect("shrink");
        store
            .start_planned_sprint(board.id, "legacy-renamed")
            .expect("start after shrinking");
    }

    #[test]
    fn schedules_and_activates_a_planned_sprint() {
        let mut store = store();
        let board = board(&mut store);

        let planned = store
            .schedule_sprint(board.id, "next", 5, Some("later"))
            .expect("schedule");
        assert_eq!(planned.state, SprintState::Planned);
        assert_eq!(planned.total_days(), Some(5));
        assert!(store.current_sprint(board.id).expect("current").is_none());
        assert_eq!(
            store
                .next_planned_sprint(board.id)
                .expect("next")
                .map(|sprint| sprint.name),
            Some("next".to_string())
        );

        store
            .schedule_sprint(board.id, "next-2", 3, None)
            .expect("second planned");
        let active = store
            .start_planned_sprint(board.id, "next")
            .expect("activate");
        assert_eq!(active.state, SprintState::Active);
        assert_eq!(active.total_days(), Some(5));
        assert_eq!(active.goal.as_deref(), Some("later"));
        assert_eq!(
            store
                .next_planned_sprint(board.id)
                .expect("next")
                .map(|sprint| sprint.name),
            Some("next-2".to_string())
        );
    }

    #[test]
    fn rejects_duplicate_and_unknown_planned_sprints() {
        let mut store = store();
        let board = board(&mut store);

        store
            .schedule_sprint(board.id, "next", 5, None)
            .expect("schedule");
        assert!(matches!(
            store.schedule_sprint(board.id, "next", 5, None),
            Err(StoreError::SprintNameExists(_))
        ));
        assert!(matches!(
            store.start_planned_sprint(board.id, "missing"),
            Err(StoreError::SprintNotFound(_))
        ));

        store
            .start_sprint(board.id, "active", 5, None)
            .expect("active");
        assert!(matches!(
            store.start_planned_sprint(board.id, "next"),
            Err(StoreError::ActiveSprintExists(_))
        ));
    }

    #[test]
    fn updates_and_clears_sprint_fields() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 10, Some("old"))
            .expect("start");

        let updated = store
            .update_sprint(
                board.id,
                sprint.id,
                &SprintEdit {
                    name: Some("sprint-renamed".to_string()),
                    days: Some(4),
                    goal: Some(Some("new".to_string())),
                },
            )
            .expect("update");
        assert_eq!(updated.name, "sprint-renamed");
        assert_eq!(updated.goal.as_deref(), Some("new"));
        assert_eq!(updated.total_days(), Some(4));
        assert_eq!(updated.starts_on, sprint.starts_on);

        let cleared = store
            .update_sprint(
                board.id,
                sprint.id,
                &SprintEdit {
                    goal: Some(None),
                    ..SprintEdit::default()
                },
            )
            .expect("clear goal");
        assert_eq!(cleared.goal, None);

        store.close_sprint(board.id).expect("close");
        let error = store
            .update_sprint(
                board.id,
                sprint.id,
                &SprintEdit {
                    days: Some(2),
                    ..SprintEdit::default()
                },
            )
            .expect_err("closed sprint");
        assert!(matches!(error, StoreError::SprintClosed(_)));
    }

    #[test]
    fn editing_a_cancelled_sprint_says_it_is_cancelled() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store.start_sprint(board.id, "s1", 5, None).expect("start");
        store.cancel_sprint(board.id, "pivot").expect("cancel");

        let error = store
            .update_sprint(
                board.id,
                sprint.id,
                &SprintEdit {
                    goal: Some(Some("new".to_string())),
                    ..SprintEdit::default()
                },
            )
            .expect_err("cancelled sprint");
        let message = error.to_string();
        assert_eq!(message, "sprint s1 is cancelled and cannot be edited");
        assert!(matches!(error, StoreError::SprintCancelled(_)));
    }

    #[test]
    fn renaming_to_an_existing_sprint_name_is_rejected() {
        let mut store = store();
        let board = board(&mut store);
        store.start_sprint(board.id, "one", 5, None).expect("first");
        store.close_sprint(board.id).expect("close");
        let second = store
            .schedule_sprint(board.id, "two", 5, None)
            .expect("second");

        assert!(matches!(
            store.update_sprint(
                board.id,
                second.id,
                &SprintEdit {
                    name: Some("one".to_string()),
                    ..SprintEdit::default()
                },
            ),
            Err(StoreError::SprintNameExists(_))
        ));
        store
            .update_sprint(
                board.id,
                second.id,
                &SprintEdit {
                    name: Some("two".to_string()),
                    ..SprintEdit::default()
                },
            )
            .expect("same name is allowed");
    }

    #[test]
    fn sets_capacity_and_counts_non_archived_items() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "capacity", 7, None)
            .expect("sprint");
        let updated = store
            .set_sprint_capacity(board.id, sprint.id, Some(20))
            .expect("capacity");
        assert_eq!(updated.capacity_points, Some(20));

        for title in ["first", "second"] {
            let item = store
                .create_item(board.id, &new_item(title, None), None)
                .expect("item");
            store
                .move_item(board.id, &item.key, Status::Ready)
                .expect("ready");
            store
                .move_item(board.id, &item.key, Status::InProgress)
                .expect("in progress");
        }
        assert_eq!(
            store
                .count_items_in_column(board.id, Status::InProgress)
                .expect("count"),
            2
        );
        store.archive_item(board.id, "S-1").expect("archive");
        assert_eq!(
            store
                .count_items_in_column(board.id, Status::InProgress)
                .expect("count"),
            1,
            "archived items do not count toward WIP"
        );
    }
}
