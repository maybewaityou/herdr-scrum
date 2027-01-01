//! Starting or extending a sprint from a plan of new and reused items.

use jiff::{ToSpan, ZonedDateTime};
use rusqlite::params;

use super::error::StoreError;
use super::items::{query_item, record_edit, validate_due_on};
use super::machines::{assign_in_tx, guard_new_items, record_assignment};
use super::relations::insert_dependency_in_tx;
use super::sprint_close::record_scope_event;
use super::sprints::{
    active_sprint, set_goal_item_in_tx, set_sprint_requirements_in_tx, sprint_name_taken,
    validated_sprint_name,
};
use super::{Store, now_rfc3339};
use crate::domain::{Difficulty, EventKind, Item, NewItem, Sprint, Status, is_valid_sprint_length};

/// Which item of a plan a dependency names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanItemRef {
    /// A new item of the plan, by its index in [`SprintPlanWrite::items`].
    New(usize),
    /// An item that is on the board already, by its key.
    Key(String),
}

/// One dependency that a plan writes: the blocked item waits for the blocker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanDependency {
    pub blocked: PlanItemRef,
    pub blocker: PlanItemRef,
}

/// An item that a plan takes from the board instead of creating one.
#[derive(Debug, Clone)]
pub struct ReusedItem {
    pub key: String,
    /// The Machine to assign it to. Without one, its assignment stays as it is.
    pub machine: Option<String>,
    /// `None` keeps the current value; `Some(None)` clears it.
    pub difficulty: Option<Option<Difficulty>>,
}

/// A sprint plan to write, all in one transaction.
#[derive(Debug, Clone, Copy)]
pub struct SprintPlanWrite<'a> {
    pub board_id: i64,
    /// Add to the active sprint instead of starting a new one named `name`.
    pub append: bool,
    pub name: &'a str,
    pub days: u32,
    pub goal: Option<&'a str>,
    pub items: &'a [NewItem],
    pub reused: &'a [ReusedItem],
    /// The dependencies that the plan adds to its new and reused items.
    pub dependencies: &'a [PlanDependency],
    /// The keys of reused items that directly serve the Sprint Goal.
    pub goal_keys: &'a [String],
    /// The repository-relative path of the requirements document to link to the sprint.
    pub requirements_path: Option<&'a str>,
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
    let edited = Item {
        difficulty,
        ..item.clone()
    };
    // The human has confirmed the plan, whoever wrote it.
    record_edit(tx, item, &edited, false, now)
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
    /// Check the name of a new sprint as [`Store::write_sprint_plan`] does: trimmed, not
    /// empty and not used by another sprint. Returns the trimmed name, so that a dry run
    /// can show and validate the same name that applying the plan would write.
    pub fn validate_new_sprint_name(
        &self,
        board_id: i64,
        name: &str,
    ) -> Result<String, StoreError> {
        let name = validated_sprint_name(name)?;
        if sprint_name_taken(&self.conn, board_id, name, None)? {
            return Err(StoreError::SprintNameExists(name.to_string()));
        }
        Ok(name.to_string())
    }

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
    #[cfg(test)]
    pub fn start_sprint_with_plan(
        &mut self,
        board_id: i64,
        name: &str,
        days: u32,
        goal: Option<&str>,
        items: &[NewItem],
        reused: &[ReusedItem],
    ) -> Result<(Sprint, Vec<Item>, Vec<Item>), StoreError> {
        self.write_sprint_plan(&SprintPlanWrite {
            board_id,
            append: false,
            name,
            days,
            goal,
            items,
            reused,
            dependencies: &[],
            goal_keys: &[],
            requirements_path: None,
        })
    }

    /// Add new items and/or reuse existing backlog items in the active sprint.
    #[cfg(test)]
    pub fn append_items_to_sprint(
        &mut self,
        board_id: i64,
        items: &[NewItem],
        reused: &[ReusedItem],
    ) -> Result<(Sprint, Vec<Item>, Vec<Item>), StoreError> {
        self.write_sprint_plan(&SprintPlanWrite {
            board_id,
            append: true,
            name: "",
            days: 0,
            goal: None,
            items,
            reused,
            dependencies: &[],
            goal_keys: &[],
            requirements_path: None,
        })
    }

    /// Write a sprint plan: start a sprint or add to the active one, create its new
    /// items, reuse backlog items, add its dependencies, mark its Sprint Goal items and
    /// link its requirements document, all in one transaction.
    ///
    /// Reuse keys must exist on the board and must not be Done or Cancelled. Anything
    /// that fails, including a dependency, a goal mark or the document link, leaves
    /// nothing behind.
    pub fn write_sprint_plan(
        &mut self,
        write: &SprintPlanWrite<'_>,
    ) -> Result<(Sprint, Vec<Item>, Vec<Item>), StoreError> {
        if write.items.is_empty() && write.reused.is_empty() {
            return Err(StoreError::EmptySprintPlan);
        }
        let name = if write.append {
            for item in write.items {
                item.validate()?;
            }
            ""
        } else {
            if !is_valid_sprint_length(write.days) {
                return Err(StoreError::InvalidSprintDays(write.days));
            }
            for item in write.items {
                item.validate()?;
            }
            validated_sprint_name(write.name)?
        };

        let today = ZonedDateTime::now().date();
        let ends = today
            .checked_add(i64::from(write.days.saturating_sub(1)).days())
            .map_err(|_| StoreError::InvalidSprintDays(write.days))?;
        let now = now_rfc3339();

        let tx = self.write_tx()?;
        let active = if write.append {
            Some(
                active_sprint(&tx, write.board_id)?
                    .ok_or(StoreError::NoActiveSprint(write.board_id))?,
            )
        } else {
            if let Some(active) = active_sprint(&tx, write.board_id)? {
                return Err(StoreError::ActiveSprintExists(active.name));
            }
            if sprint_name_taken(&tx, write.board_id, name, None)? {
                return Err(StoreError::SprintNameExists(name.to_string()));
            }
            None
        };
        guard_new_items(&tx, write.items.iter().map(|item| item.machine.as_deref()))?;
        let (sprint_id, sprint_name) = match &active {
            Some(sprint) => (sprint.id, sprint.name.clone()),
            None => {
                tx.execute(
                    "INSERT INTO sprint
                       (board_id, name, goal, starts_on, ends_on, state, velocity_points,
                        created_at, closed_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, 'active', NULL, ?6, NULL)",
                    params![
                        write.board_id,
                        name,
                        write.goal,
                        today.strftime("%Y-%m-%d").to_string(),
                        ends.strftime("%Y-%m-%d").to_string(),
                        now,
                    ],
                )?;
                (tx.last_insert_rowid(), name.to_string())
            }
        };

        let keys = insert_plan_items(&tx, write.board_id, Some(sprint_id), write.items, &now)?;
        assign_reused_items(
            &tx,
            write.board_id,
            sprint_id,
            &sprint_name,
            write.reused,
            &now,
        )?;
        for dependency in write.dependencies {
            let key_of = |item: &PlanItemRef| match item {
                PlanItemRef::New(index) => keys
                    .get(*index)
                    .expect("a plan dependency names a new item of the plan")
                    .clone(),
                PlanItemRef::Key(key) => key.clone(),
            };
            let blocked = key_of(&dependency.blocked);
            let blocker = key_of(&dependency.blocker);
            insert_dependency_in_tx(&tx, write.board_id, &blocked, &blocker, &now)?;
        }
        for key in write.goal_keys {
            set_goal_item_in_tx(&tx, write.board_id, key, true, &now)?;
        }
        if let Some(path) = write.requirements_path {
            set_sprint_requirements_in_tx(&tx, write.board_id, sprint_id, Some(path))?;
        }
        tx.commit()?;

        let sprint = self
            .sprint_by_id(sprint_id)?
            .ok_or(StoreError::NoActiveSprint(write.board_id))?;
        let created = self.items_by_keys(write.board_id, &keys)?;
        let keys: Vec<String> = write.reused.iter().map(|item| item.key.clone()).collect();
        let reused = self.items_by_keys(write.board_id, &keys)?;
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
    use super::{PlanDependency, PlanItemRef, ReusedItem, SprintPlanWrite};
    use crate::domain::{NewItem, Status};
    use crate::store::sqlite::error::StoreError;
    use crate::store::sqlite::test_support::*;
    use crate::store::{ItemFilter, SprintFilter, Store};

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

    fn plan<'a>(
        board_id: i64,
        items: &'a [NewItem],
        reused: &'a [ReusedItem],
        goal_keys: &'a [String],
        requirements_path: Option<&'a str>,
    ) -> SprintPlanWrite<'a> {
        SprintPlanWrite {
            board_id,
            append: false,
            name: "planned",
            days: 7,
            goal: None,
            items,
            reused,
            dependencies: &[],
            goal_keys,
            requirements_path,
        }
    }

    fn all_items(store: &Store, board_id: i64) -> Vec<crate::domain::Item> {
        store
            .list_items(
                board_id,
                ItemFilter {
                    status: None,
                    sprint: SprintFilter::All,
                    include_archived: false,
                },
            )
            .expect("items")
    }

    #[test]
    fn writes_goal_items_and_the_requirements_link_with_the_sprint() {
        let mut store = store();
        let board = board(&mut store);
        let reused = store
            .create_item(board.id, &new_item("reuse", Some(2)), None)
            .expect("item");
        let reuse = ReusedItem {
            key: reused.key.clone(),
            machine: None,
            difficulty: None,
        };
        let goal_keys = vec![reused.key.clone()];

        let (sprint, created, reused_items) = store
            .write_sprint_plan(&plan(
                board.id,
                &[new_item("fresh", Some(1))],
                &[reuse],
                &goal_keys,
                Some("docs/requirements/planned.md"),
            ))
            .expect("plan");

        assert_eq!(created.len(), 1);
        assert_eq!(reused_items.len(), 1);
        assert!(reused_items[0].goal_item);
        assert_eq!(reused_items[0].sprint_id, Some(sprint.id));
        assert_eq!(
            sprint.requirements_path.as_deref(),
            Some("docs/requirements/planned.md")
        );
    }

    #[test]
    fn a_failed_goal_mark_rolls_back_the_sprint_and_its_items() {
        let mut store = store();
        let board = board(&mut store);
        let reused = store
            .create_item(board.id, &new_item("reuse", Some(2)), None)
            .expect("item");
        store
            .conn
            .execute_batch(
                "CREATE TRIGGER refuse_goal BEFORE UPDATE OF goal_item ON item
                 BEGIN SELECT RAISE(ABORT, 'goal refused'); END",
            )
            .expect("trigger");
        let reuse = ReusedItem {
            key: reused.key.clone(),
            machine: None,
            difficulty: None,
        };
        let goal_keys = vec![reused.key.clone()];

        let error = store
            .write_sprint_plan(&plan(
                board.id,
                &[new_item("fresh", Some(1))],
                &[reuse],
                &goal_keys,
                None,
            ))
            .expect_err("refused");

        assert!(matches!(error, StoreError::Sqlite(_)), "{error}");
        assert!(store.current_sprint(board.id).expect("sprint").is_none());
        assert!(store.list_sprints(board.id).expect("sprints").is_empty());
        let items = all_items(&store, board.id);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].key, reused.key);
        assert!(!items[0].goal_item);
        assert_eq!(items[0].sprint_id, None);
    }

    #[test]
    fn a_failed_document_link_rolls_back_the_sprint_items_and_goal_mark() {
        let mut store = store();
        let board = board(&mut store);
        let reused = store
            .create_item(board.id, &new_item("reuse", Some(2)), None)
            .expect("item");
        store
            .conn
            .execute_batch(
                "CREATE TRIGGER refuse_link BEFORE UPDATE OF requirements_path ON sprint
                 BEGIN SELECT RAISE(ABORT, 'link refused'); END",
            )
            .expect("trigger");
        let reuse = ReusedItem {
            key: reused.key.clone(),
            machine: None,
            difficulty: None,
        };
        let goal_keys = vec![reused.key.clone()];

        let error = store
            .write_sprint_plan(&plan(
                board.id,
                &[new_item("fresh", Some(1))],
                &[reuse],
                &goal_keys,
                Some("docs/requirements/planned.md"),
            ))
            .expect_err("refused");

        assert!(matches!(error, StoreError::Sqlite(_)), "{error}");
        assert!(store.current_sprint(board.id).expect("sprint").is_none());
        assert!(store.list_sprints(board.id).expect("sprints").is_empty());
        let items = all_items(&store, board.id);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].key, reused.key);
        assert!(!items[0].goal_item);
        assert_eq!(items[0].sprint_id, None);
    }

    #[test]
    fn writes_plan_dependencies_with_the_items() {
        let mut store = store();
        let board = board(&mut store);
        let existing = store
            .create_item(board.id, &new_item("existing", Some(2)), None)
            .expect("existing");
        let items = vec![new_item("first", Some(1)), new_item("second", Some(1))];
        let dependencies = vec![
            PlanDependency {
                blocked: PlanItemRef::New(1),
                blocker: PlanItemRef::New(0),
            },
            PlanDependency {
                blocked: PlanItemRef::Key(existing.key.clone()),
                blocker: PlanItemRef::New(0),
            },
        ];
        let mut write = plan(board.id, &items, &[], &[], None);
        write.dependencies = &dependencies;

        let (_, created, _) = store.write_sprint_plan(&write).expect("plan");
        assert_eq!(created.len(), 2);
        let (blocked_by, _) = store
            .dependencies_for_item(board.id, &created[1].key)
            .expect("dependencies");
        assert_eq!(blocked_by[0].key, created[0].key);
        let (blocked_by, _) = store
            .dependencies_for_item(board.id, &existing.key)
            .expect("dependencies");
        assert_eq!(blocked_by[0].key, created[0].key);
        let events = store.events_for_item(created[1].id).expect("events");
        assert!(events.iter().any(|event| event.kind == "dependency_added"
            && event.note.as_deref() == Some(&format!("blocked by {}", created[0].key))));
    }

    #[test]
    fn a_refused_dependency_rolls_back_the_sprint_and_its_items() {
        let mut store = store();
        let board = board(&mut store);
        let existing = store
            .create_item(board.id, &new_item("existing", Some(2)), None)
            .expect("existing");
        let items = vec![new_item("first", Some(1)), new_item("second", Some(1))];
        let dependencies = vec![
            PlanDependency {
                blocked: PlanItemRef::New(1),
                blocker: PlanItemRef::New(0),
            },
            PlanDependency {
                blocked: PlanItemRef::New(0),
                blocker: PlanItemRef::New(1),
            },
        ];
        let mut write = plan(board.id, &items, &[], &[], None);
        write.dependencies = &dependencies;

        let error = store.write_sprint_plan(&write).expect_err("cycle");
        assert!(matches!(error, StoreError::DependencyCycle(..)), "{error}");
        assert!(store.current_sprint(board.id).expect("sprint").is_none());
        assert!(store.list_sprints(board.id).expect("sprints").is_empty());
        let items = all_items(&store, board.id);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].key, existing.key);
        assert!(store.list_dependencies(board.id).expect("deps").is_empty());
    }
}
