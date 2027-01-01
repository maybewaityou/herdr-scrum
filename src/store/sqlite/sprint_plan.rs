//! Starting or extending a sprint from a plan of new and reused items.

use jiff::{ToSpan, ZonedDateTime};
use rusqlite::params;

use super::error::StoreError;
use super::items::{query_item, validate_due_on};
use super::machines::{assign_in_tx, guard_new_items, record_assignment};
use super::sprint_close::record_scope_event;
use super::{Store, now_rfc3339};
use crate::domain::{Difficulty, EventKind, Item, NewItem, Sprint, Status, is_valid_sprint_length};

/// An item that a plan takes from the board instead of creating one.
#[derive(Debug, Clone)]
pub struct ReusedItem {
    pub key: String,
    /// The Machine to assign it to. Without one, its assignment stays as it is.
    pub machine: Option<String>,
    /// `None` keeps the current value; `Some(None)` clears it.
    pub difficulty: Option<Option<Difficulty>>,
}

pub(super) fn insert_plan_items(
    tx: &rusqlite::Transaction<'_>,
    board_id: i64,
    sprint_id: Option<i64>,
    items: &[NewItem],
    now: &str,
) -> Result<Vec<String>, StoreError> {
    if items.is_empty() {
        return Ok(Vec::new());
    }

    let next: i64 = tx.query_row(
        "SELECT COALESCE(MAX(CAST(SUBSTR(key, 3) AS INTEGER)), 0) + 1
         FROM item
         WHERE board_id = ?1 AND key LIKE 'S-%'",
        [board_id],
        |row| row.get(0),
    )?;

    let sprint_name: Option<String> = match sprint_id {
        Some(id) => Some(
            tx.query_row("SELECT name FROM sprint WHERE id = ?1", [id], |row| {
                row.get(0)
            })?,
        ),
        None => None,
    };
    let mut keys = Vec::with_capacity(items.len());
    for (offset, new) in items.iter().enumerate() {
        let key = format!("S-{}", next + offset as i64);
        let labels = serde_json::to_string(&new.labels)?;
        tx.execute(
            "INSERT INTO item
               (board_id, key, kind, title, description, acceptance, status, priority, points,
                sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels,
                external_ref, created_at, updated_at, completed_at,
                due_on, estimate_minutes, spent_minutes, goal_item, machine, difficulty)
             VALUES
               (?1, ?2, ?3, ?4, ?5, ?6, 'backlog', ?7, ?8,
                ?9, ?10, ?11, ?12, ?13, NULL, ?14,
                ?15, ?16, ?16, NULL, ?17, ?18, ?19, ?20, ?21, ?22)",
            params![
                board_id,
                key,
                new.kind.as_str(),
                new.title.trim(),
                new.description.as_deref(),
                new.acceptance.as_deref(),
                new.priority,
                new.points,
                sprint_id,
                new.workspace_id.as_deref(),
                new.pane_id.as_deref(),
                new.tab_id.as_deref(),
                new.agent_name.as_deref(),
                labels,
                new.external_ref.as_deref(),
                now,
                validate_due_on(new.due_on.as_deref())?,
                new.estimate_minutes,
                new.spent_minutes,
                new.goal_item,
                new.machine.as_deref(),
                new.difficulty.map(Difficulty::as_str),
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, 'created', NULL, 'backlog', ?3)",
            params![id, now, new.title.trim()],
        )?;
        record_assignment(tx, id, None, new.machine.as_deref(), now)?;
        if let (Some(sprint_id), Some(name)) = (sprint_id, &sprint_name) {
            record_scope_event(tx, id, EventKind::AddedToSprint, sprint_id, name, now)?;
        }
        keys.push(key);
    }

    Ok(keys)
}

/// What [`Store::update_item`] does, for one field.
fn set_difficulty(
    tx: &rusqlite::Transaction<'_>,
    item: &Item,
    difficulty: Option<Difficulty>,
    now: &str,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE item SET difficulty = ?1, updated_at = ?2 WHERE id = ?3",
        params![difficulty.map(Difficulty::as_str), now, item.id],
    )?;
    tx.execute(
        "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
         VALUES (?1, ?2, 'edited', ?3, ?3, 'fields updated')",
        params![item.id, now, item.status.as_str()],
    )?;
    Ok(())
}

fn assign_reused_items(
    tx: &rusqlite::Transaction<'_>,
    board_id: i64,
    sprint_id: i64,
    sprint_name: &str,
    reused: &[ReusedItem],
    now: &str,
) -> Result<(), StoreError> {
    for ReusedItem {
        key,
        machine,
        difficulty,
    } in reused
    {
        let key = key.trim();
        if key.is_empty() {
            return Err(StoreError::ItemNotFound(key.to_string()));
        }
        let item = query_item(tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if matches!(item.status, Status::Done | Status::Cancelled) {
            return Err(StoreError::ItemNotPlannable(item.status));
        }
        if let Some(machine) = machine {
            assign_in_tx(tx, &item, Some(machine), now)?;
        }
        if let Some(difficulty) = *difficulty
            && difficulty != item.difficulty
        {
            set_difficulty(tx, &item, difficulty, now)?;
        }
        if item.sprint_id == Some(sprint_id) {
            continue;
        }
        tx.execute(
            "UPDATE item SET sprint_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![sprint_id, now, item.id],
        )?;
        record_scope_event(
            tx,
            item.id,
            EventKind::AddedToSprint,
            sprint_id,
            sprint_name,
            now,
        )?;
    }
    Ok(())
}

impl Store {
    /// Start a sprint and create its work items in one transaction.
    ///
    /// The sprint form's `days` and every item are validated before the
    /// transaction opens, so a bad plan cannot leave an empty sprint behind.
    #[cfg(test)]
    pub fn start_sprint_with_items(
        &mut self,
        board_id: i64,
        name: &str,
        days: u32,
        goal: Option<&str>,
        items: &[NewItem],
    ) -> Result<(Sprint, Vec<Item>), StoreError> {
        let (sprint, created, _reused) =
            self.start_sprint_with_plan(board_id, name, days, goal, items, &[])?;
        Ok((sprint, created))
    }

    /// Start a sprint, create new items and pull existing backlog items into
    /// it, all in one transaction.
    ///
    /// Reuse keys must exist on the board and must not be Done or Cancelled.
    /// An unknown key aborts the whole plan.
    pub fn start_sprint_with_plan(
        &mut self,
        board_id: i64,
        name: &str,
        days: u32,
        goal: Option<&str>,
        items: &[NewItem],
        reused: &[ReusedItem],
    ) -> Result<(Sprint, Vec<Item>, Vec<Item>), StoreError> {
        if items.is_empty() && reused.is_empty() {
            return Err(StoreError::EmptySprintPlan);
        }
        if !is_valid_sprint_length(days) {
            return Err(StoreError::InvalidSprintDays(days));
        }
        for item in items {
            item.validate()?;
        }
        if let Some(active) = self.current_sprint(board_id)? {
            return Err(StoreError::ActiveSprintExists(active.name));
        }

        let today = ZonedDateTime::now().date();
        let ends = today
            .checked_add(i64::from(days - 1).days())
            .map_err(|_| StoreError::InvalidSprintDays(days))?;
        let now = now_rfc3339();

        let tx = self.write_tx()?;
        guard_new_items(&tx, items.iter().map(|item| item.machine.as_deref()))?;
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
        let sprint_id = tx.last_insert_rowid();

        let keys = insert_plan_items(&tx, board_id, Some(sprint_id), items, &now)?;
        assign_reused_items(&tx, board_id, sprint_id, name, reused, &now)?;
        tx.commit()?;

        let sprint = self
            .sprint_by_id(sprint_id)?
            .ok_or_else(|| StoreError::NoActiveSprint(board_id))?;
        let created = self.items_by_keys(board_id, &keys)?;
        let keys: Vec<String> = reused.iter().map(|item| item.key.clone()).collect();
        let reused = self.items_by_keys(board_id, &keys)?;
        Ok((sprint, created, reused))
    }

    /// Add new items and/or reuse existing backlog items in the active sprint.
    pub fn append_items_to_sprint(
        &mut self,
        board_id: i64,
        items: &[NewItem],
        reused: &[ReusedItem],
    ) -> Result<(Sprint, Vec<Item>, Vec<Item>), StoreError> {
        if items.is_empty() && reused.is_empty() {
            return Err(StoreError::EmptySprintPlan);
        }
        for item in items {
            item.validate()?;
        }
        let sprint = self
            .current_sprint(board_id)?
            .ok_or(StoreError::NoActiveSprint(board_id))?;

        let now = now_rfc3339();
        let tx = self.write_tx()?;
        guard_new_items(&tx, items.iter().map(|item| item.machine.as_deref()))?;
        let keys = insert_plan_items(&tx, board_id, Some(sprint.id), items, &now)?;
        assign_reused_items(&tx, board_id, sprint.id, &sprint.name, reused, &now)?;
        tx.commit()?;

        let sprint = self
            .sprint_by_id(sprint.id)?
            .ok_or_else(|| StoreError::NoActiveSprint(board_id))?;
        let created = self.items_by_keys(board_id, &keys)?;
        let keys: Vec<String> = reused.iter().map(|item| item.key.clone()).collect();
        let reused = self.items_by_keys(board_id, &keys)?;
        Ok((sprint, created, reused))
    }

    /// Insert imported items in one transaction. `sprint_id` may be `None`
    /// to leave them in the product backlog.
    pub fn import_items(
        &mut self,
        board_id: i64,
        sprint_id: Option<i64>,
        items: &[NewItem],
    ) -> Result<Vec<Item>, StoreError> {
        if items.is_empty() {
            return Ok(Vec::new());
        }
        for item in items {
            item.validate()?;
        }
        let now = now_rfc3339();
        let tx = self.write_tx()?;
        let keys = insert_plan_items(&tx, board_id, sprint_id, items, &now)?;
        tx.commit()?;
        self.items_by_keys(board_id, &keys)
    }

    pub(super) fn items_by_keys(
        &self,
        board_id: i64,
        keys: &[String],
    ) -> Result<Vec<Item>, StoreError> {
        let mut items = Vec::with_capacity(keys.len());
        for key in keys {
            if let Some(item) = self.get_item(board_id, key)? {
                items.push(item);
            }
        }
        Ok(items)
    }
}

#[cfg(test)]
mod tests {
    use super::ReusedItem;
    use crate::domain::Status;
    use crate::store::sqlite::error::StoreError;
    use crate::store::sqlite::test_support::*;

    fn reuse(key: &str) -> [ReusedItem; 1] {
        [ReusedItem {
            key: key.to_string(),
            machine: None,
            difficulty: None,
        }]
    }

    #[test]
    fn starts_a_sprint_and_items_in_one_transaction() {
        let mut store = store();
        let board = board(&mut store);
        let items = vec![new_item("first", Some(2)), new_item("second", None)];

        let (sprint, created) = store
            .start_sprint_with_items(board.id, "planned", 7, Some("goal"), &items)
            .expect("sprint with items");

        assert_eq!(created.len(), 2);
        assert_eq!(created[0].key, "S-1");
        assert_eq!(created[1].key, "S-2");
        assert!(
            created
                .iter()
                .all(|item| item.status == Status::Backlog && item.sprint_id == Some(sprint.id))
        );
        let active = store
            .current_sprint(board.id)
            .expect("current sprint")
            .expect("active");
        assert_eq!(active.id, sprint.id);
        assert_eq!(active.goal.as_deref(), Some("goal"));
        assert_eq!(active.total_days(), Some(7));
    }

    #[test]
    fn rejects_an_invalid_plan_without_creating_a_sprint() {
        let mut store = store();
        let board = board(&mut store);
        let mut invalid = new_item("bad", None);
        invalid.title = "   ".to_string();

        let error = store
            .start_sprint_with_items(board.id, "planned", 7, None, &[invalid])
            .expect_err("invalid plan");

        assert!(matches!(error, StoreError::Domain(_)));
        assert!(
            store
                .current_sprint(board.id)
                .expect("current sprint")
                .is_none()
        );
    }

    #[test]
    fn rejects_an_empty_plan() {
        let mut store = store();
        let board = board(&mut store);

        let error = store
            .start_sprint_with_items(board.id, "planned", 7, None, &[])
            .expect_err("empty plan");

        assert!(matches!(error, StoreError::EmptySprintPlan));
    }

    #[test]
    fn starts_a_sprint_with_reused_backlog_items() {
        let mut store = store();
        let board = board(&mut store);
        let reused = store
            .create_item(board.id, &new_item("reuse me", Some(2)), None)
            .expect("backlog item");

        let (sprint, created, reused_items) = store
            .start_sprint_with_plan(
                board.id,
                "next",
                7,
                Some("goal"),
                &[new_item("fresh", Some(1))],
                &reuse(&reused.key),
            )
            .expect("start with reuse");

        assert_eq!(created.len(), 1);
        assert_eq!(reused_items.len(), 1);
        assert_eq!(reused_items[0].key, reused.key);
        assert_eq!(reused_items[0].sprint_id, Some(sprint.id));
        assert_eq!(created[0].sprint_id, Some(sprint.id));
        let fetched = store
            .get_item(board.id, &reused.key)
            .expect("get")
            .expect("item");
        assert_eq!(fetched.sprint_id, Some(sprint.id));
    }

    #[test]
    fn rejects_unknown_reuse_keys_without_creating_a_sprint() {
        let mut store = store();
        let board = board(&mut store);

        let error = store
            .start_sprint_with_plan(board.id, "next", 7, None, &[], &reuse("S-99"))
            .expect_err("unknown key");
        assert!(matches!(error, StoreError::ItemNotFound(_)));
        assert!(store.current_sprint(board.id).expect("current").is_none());
        assert!(store.list_sprints(board.id).expect("sprints").is_empty());
    }

    #[test]
    fn rejects_reusing_a_done_item() {
        let mut store = store();
        let board = board(&mut store);
        let done = store
            .create_item(board.id, &new_item("finished", Some(2)), None)
            .expect("item");
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            store.move_item(board.id, &done.key, status).expect("move");
        }

        let error = store
            .start_sprint_with_plan(board.id, "next", 7, None, &[], &reuse(&done.key))
            .expect_err("done item");
        assert!(matches!(error, StoreError::ItemNotPlannable(Status::Done)));
        assert!(store.current_sprint(board.id).expect("current").is_none());
    }

    #[test]
    fn appends_new_and_reused_items_to_the_active_sprint() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "active", 7, None)
            .expect("sprint");
        let reused = store
            .create_item(board.id, &new_item("reuse", Some(2)), None)
            .expect("item");

        let (same, created, reused_items) = store
            .append_items_to_sprint(board.id, &[new_item("fresh", Some(1))], &reuse(&reused.key))
            .expect("append");

        assert_eq!(same.id, sprint.id);
        assert_eq!(created.len(), 1);
        assert_eq!(reused_items.len(), 1);
        assert_eq!(reused_items[0].sprint_id, Some(sprint.id));
        assert_eq!(
            store
                .current_sprint(board.id)
                .expect("current")
                .expect("active")
                .id,
            sprint.id
        );
    }

    #[test]
    fn append_requires_an_active_sprint() {
        let mut store = store();
        let board = board(&mut store);

        let error = store
            .append_items_to_sprint(board.id, &[new_item("fresh", Some(1))], &[])
            .expect_err("no active sprint");
        assert!(matches!(error, StoreError::NoActiveSprint(_)));
    }
}
