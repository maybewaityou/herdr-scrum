use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use jiff::{Timestamp, ToSpan, ZonedDateTime, civil::Date};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use super::migrations;
use crate::domain::{
    BlockedBy, Board, CfdPoint, DodCheckResult, DodVerdict, DomainError, EventKind, FinalizeState,
    GoalOutcome, GoalProgress, Item, ItemEvent, ItemFinalize, ItemKind, ItemReview,
    MAX_SPRINT_DAYS, NewItem, ProductGoal, ProductGoalState, ReviewState, ReviewVerdict, Sprint,
    SprintSnapshot, SprintState, Status, TransitionError, can_transition, ensure_transition,
    is_valid_sprint_length,
};

const ITEM_COLUMNS: &str = "id, board_id, key, kind, title, description, acceptance, status, \
                            priority, points, sprint_id, workspace_id, pane_id, tab_id, agent_name, \
                            blocked_by, labels, external_ref, created_at, updated_at, completed_at, \
                            archived_at, rank, parent_id, due_on, estimate_minutes,
                            spent_minutes, awaiting_agent_work, goal_item";

/// Qualified form for queries that join another table with overlapping column
/// names (for example `item_dependency.created_at`).
const ITEM_COLUMNS_QUALIFIED: &str = "item.id, item.board_id, item.key, item.kind, item.title, \
                                      item.description, item.acceptance, item.status, \
                                      item.priority, item.points, item.sprint_id, \
                                      item.workspace_id, item.pane_id, item.tab_id, \
                                      item.agent_name, item.blocked_by, item.labels, \
                                      item.external_ref, item.created_at, item.updated_at, \
                                      item.completed_at, item.archived_at, item.rank, \
                                      item.parent_id, item.due_on, item.estimate_minutes, \
                                      item.spent_minutes, item.awaiting_agent_work, \
                                      item.goal_item";

const REVIEW_COLUMNS: &str = "id, item_id, reviewer_agent, reviewer_pane, reviewer_workspace, \
                              reviewer_tab, token, base_ref, head_ref, requested_at, state, note, \
                              finished_at, dod_json";

const REVIEW_COLUMNS_QUALIFIED: &str = "r.id, r.item_id, r.reviewer_agent, r.reviewer_pane, \
                                        r.reviewer_workspace, r.reviewer_tab, r.token, r.base_ref, \
                                        r.head_ref, r.requested_at, r.state, r.note, r.finished_at, \
                                        r.dod_json";

const FINALIZE_COLUMNS: &str = "id, item_id, agent, pane_id, workspace_id, tab_id, token, \
                                base_ref, head_ref, worktree_path, source_checkout, requested_at, \
                                state, note, finished_at, merge_commit";

const FINALIZE_COLUMNS_QUALIFIED: &str = "f.id, f.item_id, f.agent, f.pane_id, f.workspace_id, \
                                          f.tab_id, f.token, f.base_ref, f.head_ref, \
                                          f.worktree_path, f.source_checkout, f.requested_at, \
                                          f.state, f.note, f.finished_at, f.merge_commit";

/// A backup payload prepared for insertion into a fresh board.
///
/// A backup file carries database ids only so it is self-describing; restore
/// ignores them and remaps every reference to the ids SQLite assigns.
#[derive(Debug, Clone)]
pub struct RestorePayload {
    pub board_slug: String,
    pub board_name: String,
    pub board_repo_root: Option<String>,
    pub sprints: Vec<Sprint>,
    pub items: Vec<Item>,
    /// Events keyed by item key.
    pub events: BTreeMap<String, Vec<ItemEvent>>,
    /// Dependencies use item keys so a backup stays self-describing.
    pub dependencies: Vec<ItemDependency>,
    /// Product Goals, in any order; at most one may be active.
    pub product_goals: Vec<ProductGoal>,
}

/// Lead/cycle time for one completed item.
#[derive(Debug, Clone, Serialize)]
pub struct ItemTiming {
    pub key: String,
    pub lead_minutes: Option<i64>,
    pub cycle_minutes: Option<i64>,
}

/// A static blocker -> blocked relationship between two items.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemDependency {
    pub blocker_key: String,
    pub blocked_key: String,
}

/// The link data created when a reviewer agent is started for an item.
#[derive(Debug, Clone)]
pub struct NewReview<'a> {
    pub board_id: i64,
    pub key: &'a str,
    pub reviewer_agent: &'a str,
    pub reviewer_pane: Option<&'a str>,
    pub reviewer_workspace: Option<&'a str>,
    pub reviewer_tab: Option<&'a str>,
    pub token: &'a str,
    pub base_ref: Option<&'a str>,
    pub head_ref: Option<&'a str>,
}

/// The result of recording a reviewer verdict.
#[derive(Debug, Clone, Serialize)]
pub struct ReviewOutcome {
    pub review: ItemReview,
    pub item: Item,
}

/// The link data created when a finalizer agent is started for an item.
#[derive(Debug, Clone)]
pub struct NewFinalize<'a> {
    pub board_id: i64,
    pub key: &'a str,
    pub agent: &'a str,
    pub pane_id: Option<&'a str>,
    pub workspace_id: Option<&'a str>,
    pub tab_id: Option<&'a str>,
    pub token: &'a str,
    pub base_ref: Option<&'a str>,
    pub head_ref: Option<&'a str>,
    pub worktree_path: Option<&'a str>,
    pub source_checkout: Option<&'a str>,
}

/// The result of completing a finalize round.
#[derive(Debug, Clone, Serialize)]
pub struct FinalizeOutcome {
    pub finalize: ItemFinalize,
    pub item: Item,
}

/// A reviewer that has not checked in yet is protected from the stale-review
/// reaper for the same settle window used by agent sync.
pub const REVIEW_SETTLE_GRACE_SECS: i64 = 20;

/// Where an item should move inside its status + priority group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReorderTarget {
    Top,
    Before(String),
    After(String),
}

pub struct Store {
    conn: Connection,
    path: Option<PathBuf>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        Self::from_conn(conn, Some(path.to_path_buf()))
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        Self::from_conn(conn, None)
    }

    pub fn open_default() -> Result<Self, StoreError> {
        Self::open(&crate::config::db_path())
    }

    fn from_conn(conn: Connection, path: Option<PathBuf>) -> Result<Self, StoreError> {
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        // WAL is a best effort: in-memory databases do not support it.
        let _ = conn.execute_batch("PRAGMA journal_mode = WAL;");
        migrations::migrate(&conn)?;
        Ok(Self { conn, path })
    }

    /// Open a write transaction that takes the write lock up front.
    ///
    /// Store methods read and then write. Several processes share the
    /// database (TUI, CLI, agents reporting verdicts), and in WAL mode a
    /// deferred transaction whose read snapshot went stale fails at its first
    /// write with `SQLITE_BUSY_SNAPSHOT`, which the busy timeout does not
    /// retry. `IMMEDIATE` waits for the lock (up to the busy timeout) before
    /// reading instead.
    fn write_tx(&mut self) -> rusqlite::Result<rusqlite::Transaction<'_>> {
        self.conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
    }

    /// Path of the on-disk database, or `None` for in-memory stores.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn get_or_create_board(
        &mut self,
        slug: &str,
        name: &str,
        repo_root: Option<&Path>,
    ) -> Result<Board, StoreError> {
        if let Some(board) = self.board_by_slug(slug)? {
            return Ok(board);
        }

        let now = now_rfc3339();
        let repo_root = repo_root.map(|path| path.to_string_lossy().to_string());
        self.conn.execute(
            "INSERT OR IGNORE INTO board (slug, name, repo_root, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![slug, name, repo_root, now],
        )?;

        self.board_by_slug(slug)?
            .ok_or_else(|| StoreError::BoardNotFound(slug.to_string()))
    }

    /// Validate a backup payload without writing anything.
    ///
    /// `restore` runs this for `--dry-run` and again before opening its
    /// transaction, so an invalid file never leaves a partial board behind.
    pub fn validate_restore(&self, payload: &RestorePayload) -> Result<(), StoreError> {
        if payload.items.is_empty() {
            return Err(StoreError::EmptyBackup);
        }
        if self.board_by_slug(&payload.board_slug)?.is_some() {
            return Err(StoreError::BoardSlugExists(payload.board_slug.clone()));
        }

        let mut sprint_ids = HashSet::with_capacity(payload.sprints.len());
        for sprint in &payload.sprints {
            if !sprint_ids.insert(sprint.id) {
                return Err(StoreError::DuplicateSprintId(sprint.id));
            }
        }
        let active_sprints = payload
            .sprints
            .iter()
            .filter(|sprint| sprint.state == SprintState::Active)
            .count();
        if active_sprints > 1 {
            return Err(StoreError::MultipleActiveSprints);
        }

        let mut item_keys = HashSet::with_capacity(payload.items.len());
        for item in &payload.items {
            if !item_keys.insert(item.key.clone()) {
                return Err(StoreError::DuplicateItemKey(item.key.clone()));
            }
            if let Some(sprint_id) = item.sprint_id
                && !sprint_ids.contains(&sprint_id)
            {
                return Err(StoreError::UnknownSprintReference {
                    key: item.key.clone(),
                    sprint_id,
                });
            }
        }

        for key in payload.events.keys() {
            if !item_keys.contains(key) {
                return Err(StoreError::UnknownEventItem(key.clone()));
            }
        }

        let item_ids: HashSet<i64> = payload.items.iter().map(|item| item.id).collect();
        let mut parents: HashMap<i64, i64> = HashMap::new();
        for item in &payload.items {
            let Some(parent_id) = item.parent_id else {
                continue;
            };
            if parent_id == item.id {
                return Err(StoreError::ParentSelf(item.key.clone()));
            }
            if !item_ids.contains(&parent_id) {
                return Err(StoreError::UnknownParentReference {
                    key: item.key.clone(),
                    parent_id,
                });
            }
            parents.insert(item.id, parent_id);
        }
        for item in &payload.items {
            let mut seen = HashSet::new();
            let mut current = parents.get(&item.id).copied();
            while let Some(id) = current {
                if id == item.id || !seen.insert(id) {
                    return Err(StoreError::BackupParentCycle(item.key.clone()));
                }
                current = parents.get(&id).copied();
            }
        }

        let mut dependencies = HashSet::new();
        for dependency in &payload.dependencies {
            if dependency.blocker_key == dependency.blocked_key {
                return Err(StoreError::DependencySelf(dependency.blocker_key.clone()));
            }
            for key in [&dependency.blocker_key, &dependency.blocked_key] {
                if !item_keys.contains(key) {
                    return Err(StoreError::UnknownDependencyItem(key.clone()));
                }
            }
            if !dependencies.insert((
                dependency.blocker_key.clone(),
                dependency.blocked_key.clone(),
            )) {
                return Err(StoreError::DuplicateDependency(
                    dependency.blocker_key.clone(),
                    dependency.blocked_key.clone(),
                ));
            }
        }

        Ok(())
    }

    /// Insert a validated payload into a brand-new board in one transaction.
    ///
    /// Sprints, items and events are inserted in their recorded order. Old ids
    /// are ignored except as keys while building the remap tables.
    pub fn restore_board(&mut self, payload: &RestorePayload) -> Result<Board, StoreError> {
        self.validate_restore(payload)?;

        let now = now_rfc3339();
        let tx = self.write_tx()?;

        tx.execute(
            "INSERT INTO board (slug, name, repo_root, workspace_id, created_at, archived_at)
             VALUES (?1, ?2, ?3, NULL, ?4, NULL)",
            params![
                payload.board_slug,
                payload.board_name,
                payload.board_repo_root,
                now
            ],
        )?;
        let board_id = tx.last_insert_rowid();

        let mut sprint_ids = HashMap::with_capacity(payload.sprints.len());
        for sprint in &payload.sprints {
            tx.execute(
                "INSERT INTO sprint
                   (board_id, name, goal, starts_on, ends_on, state, velocity_points,
                    created_at, closed_at, requirements_path, capacity_points,
                    committed_points, goal_met, goal_note, goal_items_done,
                    goal_items_total, cancel_reason, scope_added_points,
                    scope_removed_points)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                         ?16, ?17, ?18, ?19)",
                params![
                    board_id,
                    sprint.name,
                    sprint.goal,
                    sprint.starts_on,
                    sprint.ends_on,
                    sprint.state.as_str(),
                    sprint.velocity_points,
                    sprint.created_at,
                    sprint.closed_at,
                    sprint.requirements_path,
                    sprint.capacity_points,
                    sprint.committed_points,
                    sprint.goal_met.map(GoalOutcome::as_str),
                    sprint.goal_note,
                    sprint.goal_progress.map(|progress| progress.done),
                    sprint.goal_progress.map(|progress| progress.total),
                    sprint.cancel_reason,
                    sprint.scope_added_points,
                    sprint.scope_removed_points
                ],
            )?;
            sprint_ids.insert(sprint.id, tx.last_insert_rowid());
        }

        let mut item_ids = HashMap::with_capacity(payload.items.len());
        for item in &payload.items {
            let sprint_id = item
                .sprint_id
                .map(|old_id| {
                    sprint_ids.get(&old_id).copied().ok_or_else(|| {
                        StoreError::UnknownSprintReference {
                            key: item.key.clone(),
                            sprint_id: old_id,
                        }
                    })
                })
                .transpose()?;
            let labels = serde_json::to_string(&item.labels)?;

            tx.execute(
                "INSERT INTO item
                   (board_id, key, kind, title, description, acceptance, status, priority,
                    points, sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by,
                    labels, external_ref, created_at, updated_at, completed_at,
                    archived_at, rank, due_on, estimate_minutes, spent_minutes,
                    awaiting_agent_work, goal_item)
                 VALUES
                   (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                    ?10, NULL, NULL, NULL, NULL, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
                    ?19, ?20, ?21, 0, ?22)",
                params![
                    board_id,
                    item.key,
                    item.kind.as_str(),
                    item.title,
                    item.description,
                    item.acceptance,
                    item.status.as_str(),
                    item.priority,
                    item.points,
                    sprint_id,
                    item.blocked_by.map(BlockedBy::as_str),
                    labels,
                    item.external_ref,
                    item.created_at,
                    item.updated_at,
                    item.completed_at,
                    item.archived_at,
                    item.rank,
                    item.due_on,
                    item.estimate_minutes,
                    item.spent_minutes,
                    item.goal_item
                ],
            )?;
            item_ids.insert(item.key.clone(), tx.last_insert_rowid());
        }

        for item in &payload.items {
            let item_id = item_ids[&item.key];
            if let Some(events) = payload.events.get(&item.key) {
                for event in events {
                    tx.execute(
                        "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![
                            item_id,
                            event.at,
                            event.kind,
                            event.from_status.map(Status::as_str),
                            event.to_status.map(Status::as_str),
                            event.note
                        ],
                    )?;
                }
            }
        }

        for item in &payload.items {
            let Some(parent_id) = item.parent_id else {
                continue;
            };
            let parent = payload
                .items
                .iter()
                .find(|candidate| candidate.id == parent_id)
                .ok_or_else(|| StoreError::UnknownParentReference {
                    key: item.key.clone(),
                    parent_id,
                })?;
            tx.execute(
                "UPDATE item SET parent_id = ?1 WHERE id = ?2",
                params![item_ids[&parent.key], item_ids[&item.key]],
            )?;
        }

        let mut goals: Vec<&ProductGoal> = payload.product_goals.iter().collect();
        goals.sort_by_key(|goal| goal.id);
        let mut active_seen = false;
        for goal in goals {
            // A malformed backup with two active goals keeps the oldest active.
            let state = if goal.state == ProductGoalState::Active && active_seen {
                ProductGoalState::Abandoned
            } else {
                goal.state
            };
            active_seen |= state == ProductGoalState::Active;
            tx.execute(
                "INSERT INTO product_goal (board_id, text, state, created_at, closed_at, note)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    board_id,
                    goal.text,
                    state.as_str(),
                    goal.created_at,
                    goal.closed_at,
                    goal.note
                ],
            )?;
        }

        for dependency in &payload.dependencies {
            tx.execute(
                "INSERT INTO item_dependency (blocker_id, blocked_id, created_at)
                 VALUES (?1, ?2, ?3)",
                params![
                    item_ids[&dependency.blocker_key],
                    item_ids[&dependency.blocked_key],
                    now
                ],
            )?;
        }

        tx.commit()?;
        self.board_by_id(board_id)?
            .ok_or_else(|| StoreError::BoardNotFound(payload.board_slug.clone()))
    }

    pub fn board_by_slug(&self, slug: &str) -> Result<Option<Board>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, slug, name, repo_root, workspace_id, created_at, archived_at
                 FROM board WHERE slug = ?1",
                [slug],
                map_board,
            )
            .optional()?)
    }

    pub fn board_by_id(&self, id: i64) -> Result<Option<Board>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, slug, name, repo_root, workspace_id, created_at, archived_at
                 FROM board WHERE id = ?1",
                [id],
                map_board,
            )
            .optional()?)
    }

    /// Bind (or clear) the shared workspace used by this board.
    pub fn set_board_workspace(
        &mut self,
        board_id: i64,
        workspace_id: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE board SET workspace_id = ?1 WHERE id = ?2",
            params![workspace_id, board_id],
        )?;
        Ok(())
    }

    /// Atomically claim the board's shared workspace slot. Returns false when
    /// another process won the race, so the caller can close its extra
    /// workspace and reuse the winner's.
    pub fn claim_board_workspace(
        &mut self,
        board_id: i64,
        workspace_id: &str,
    ) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "UPDATE board SET workspace_id = ?1 WHERE id = ?2 AND workspace_id IS NULL",
            params![workspace_id, board_id],
        )?;
        Ok(changed == 1)
    }

    pub fn board_by_slug_or_id(&self, value: &str) -> Result<Option<Board>, StoreError> {
        if let Ok(id) = value.parse::<i64>()
            && let Some(board) = self.board_by_id(id)?
        {
            return Ok(Some(board));
        }
        self.board_by_slug(value)
    }

    /// Changes the board's display name. The slug is intentionally left alone
    /// so `--board` lookups and the config `default_board` keep working.
    pub fn rename_board(&mut self, board_id: i64, name: &str) -> Result<Board, StoreError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(StoreError::EmptyBoardName);
        }

        self.conn.execute(
            "UPDATE board SET name = ?1 WHERE id = ?2",
            params![name, board_id],
        )?;

        self.board_by_id(board_id)?
            .ok_or_else(|| StoreError::BoardNotFound(board_id.to_string()))
    }

    /// Hide a board from repository auto-resolution. Its data is untouched.
    pub fn archive_board(&mut self, board_id: i64) -> Result<Board, StoreError> {
        let board = self
            .board_by_id(board_id)?
            .ok_or_else(|| StoreError::BoardNotFound(board_id.to_string()))?;
        if board.archived_at.is_some() {
            return Ok(board);
        }
        let now = now_rfc3339();
        self.conn.execute(
            "UPDATE board SET archived_at = ?1 WHERE id = ?2",
            params![now, board_id],
        )?;
        self.board_by_id(board_id)?
            .ok_or_else(|| StoreError::BoardNotFound(board_id.to_string()))
    }

    pub fn unarchive_board(&mut self, board_id: i64) -> Result<Board, StoreError> {
        let board = self
            .board_by_id(board_id)?
            .ok_or_else(|| StoreError::BoardNotFound(board_id.to_string()))?;
        if board.archived_at.is_none() {
            return Ok(board);
        }
        self.conn.execute(
            "UPDATE board SET archived_at = NULL WHERE id = ?1",
            params![board_id],
        )?;
        self.board_by_id(board_id)?
            .ok_or_else(|| StoreError::BoardNotFound(board_id.to_string()))
    }

    pub fn list_boards(&self) -> Result<Vec<Board>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, slug, name, repo_root, workspace_id, created_at, archived_at
             FROM board ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], map_board)?;
        let mut boards = Vec::new();
        for row in rows {
            boards.push(row?);
        }
        Ok(boards)
    }

    pub fn create_item(
        &mut self,
        board_id: i64,
        new: &NewItem,
        sprint_id: Option<i64>,
    ) -> Result<Item, StoreError> {
        new.validate()?;

        let tx = self.write_tx()?;
        let next: i64 = tx.query_row(
            "SELECT COALESCE(MAX(CAST(SUBSTR(key, 3) AS INTEGER)), 0) + 1
             FROM item
             WHERE board_id = ?1 AND key LIKE 'S-%'",
            [board_id],
            |row| row.get(0),
        )?;
        let key = format!("S-{next}");
        let now = now_rfc3339();
        let labels = serde_json::to_string(&new.labels)?;

        tx.execute(
            "INSERT INTO item
               (board_id, key, kind, title, description, acceptance, status, priority, points,
                sprint_id, workspace_id, pane_id, tab_id, agent_name, blocked_by, labels,
                external_ref, created_at, updated_at, completed_at,
                due_on, estimate_minutes, spent_minutes, goal_item)
             VALUES
               (?1, ?2, ?3, ?4, ?5, ?6, 'backlog', ?7, ?8,
                ?9, ?10, ?11, ?12, ?13, NULL, ?14, ?15,
                ?16, ?16, NULL, ?17, ?18, ?19, ?20)",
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
            ],
        )?;
        let id = tx.last_insert_rowid();

        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, 'created', NULL, 'backlog', ?3)",
            params![id, now, new.title.trim()],
        )?;
        if let Some(sprint_id) = sprint_id {
            let name: String = tx.query_row(
                "SELECT name FROM sprint WHERE id = ?1",
                [sprint_id],
                |row| row.get(0),
            )?;
            record_scope_event(&tx, id, EventKind::AddedToSprint, sprint_id, &name, &now)?;
        }

        tx.commit()?;
        self.get_item(board_id, &key)?
            .ok_or_else(|| StoreError::ItemNotFound(key))
    }

    pub fn get_item(&self, board_id: i64, key: &str) -> Result<Option<Item>, StoreError> {
        Ok(query_item(&self.conn, board_id, key)?)
    }

    pub fn list_items(&self, board_id: i64, filter: ItemFilter) -> Result<Vec<Item>, StoreError> {
        let current_sprint_id = self.current_sprint(board_id)?.map(|sprint| sprint.id);
        let sprint_mode = match filter.sprint {
            SprintFilter::All => "all",
            SprintFilter::Backlog => "backlog",
            SprintFilter::Current => "current",
        };
        let status = filter.status.map(Status::as_str);

        let sql = format!(
            "SELECT {ITEM_COLUMNS}
             FROM item
             WHERE board_id = ?1
               AND (?2 IS NULL OR status = ?2)
               AND (?3 = 'all'
                    OR (?3 = 'backlog' AND sprint_id IS NULL)
                    OR (?3 = 'current' AND sprint_id = ?4))
               AND (?5 = 1 OR archived_at IS NULL)
             ORDER BY priority ASC, rank ASC, id ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params![
                board_id,
                status,
                sprint_mode,
                current_sprint_id,
                filter.include_archived
            ],
            map_item,
        )?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row?);
        }
        Ok(items)
    }

    /// Items assigned to one sprint, including closed sprints. Used by the
    /// board's history view. Archived items are excluded unless requested.
    pub fn list_items_for_sprint(
        &self,
        board_id: i64,
        sprint_id: i64,
        include_archived: bool,
    ) -> Result<Vec<Item>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {ITEM_COLUMNS} FROM item
             WHERE board_id = ?1 AND sprint_id = ?2
               AND (?3 = 1 OR archived_at IS NULL)
             ORDER BY priority ASC, rank ASC, id ASC"
        ))?;
        let rows = stmt.query_map(params![board_id, sprint_id, include_archived], map_item)?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row?);
        }
        Ok(items)
    }

    pub fn move_item(&mut self, board_id: i64, key: &str, to: Status) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        move_in_tx(&tx, board_id, key, to)?;
        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    /// Move several items in one transaction. Duplicate keys are ignored.
    pub fn move_items(
        &mut self,
        board_id: i64,
        keys: &[String],
        to: Status,
    ) -> Result<Vec<Item>, StoreError> {
        if keys.is_empty() {
            return Err(StoreError::NoItemsToMove);
        }

        let tx = self.write_tx()?;
        let mut seen = HashSet::new();
        for key in keys {
            if seen.insert(key.as_str()) {
                move_in_tx(&tx, board_id, key, to)?;
            }
        }
        tx.commit()?;

        let mut items = Vec::with_capacity(keys.len());
        let mut seen = HashSet::new();
        for key in keys {
            if seen.insert(key)
                && let Some(item) = self.get_item(board_id, key)?
            {
                items.push(item);
            }
        }
        Ok(items)
    }

    /// Reorder an item inside its status + priority group.
    pub fn reorder_item(
        &mut self,
        board_id: i64,
        key: &str,
        target: ReorderTarget,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;

        let mut group: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(
                "SELECT id, key FROM item
                 WHERE board_id = ?1 AND status = ?2 AND priority = ?3
                   AND archived_at IS NULL
                 ORDER BY rank ASC, id ASC",
            )?;
            let rows = stmt.query_map(
                params![board_id, item.status.as_str(), item.priority],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        group.retain(|(id, _)| *id != item.id);

        let anchor = match &target {
            ReorderTarget::Top => None,
            ReorderTarget::Before(anchor) | ReorderTarget::After(anchor) => Some(anchor.as_str()),
        };
        if let Some(anchor) = anchor {
            if anchor == item.key {
                return Ok(item);
            }
            let anchor_item = query_item(&tx, board_id, anchor)?
                .ok_or_else(|| StoreError::ItemNotFound(anchor.to_string()))?;
            if anchor_item.status != item.status || anchor_item.priority != item.priority {
                return Err(StoreError::RankMismatch(
                    anchor.to_string(),
                    item.key.clone(),
                ));
            }
        }

        let index = match &target {
            ReorderTarget::Top => 0,
            ReorderTarget::Before(anchor) => group
                .iter()
                .position(|(_, key)| key.as_str() == anchor)
                .ok_or_else(|| StoreError::RankAnchorMissing(anchor.clone()))?,
            ReorderTarget::After(anchor) => group
                .iter()
                .position(|(_, key)| key.as_str() == anchor)
                .map(|index| index + 1)
                .ok_or_else(|| StoreError::RankAnchorMissing(anchor.clone()))?,
        };
        group.insert(index, (item.id, item.key.clone()));

        for (rank, (id, _)) in group.iter().enumerate() {
            tx.execute(
                "UPDATE item SET rank = ?1 WHERE id = ?2",
                params![rank as i64, id],
            )?;
        }

        let note = match &target {
            ReorderTarget::Top => "moved to top".to_string(),
            ReorderTarget::Before(anchor) => format!("moved before {anchor}"),
            ReorderTarget::After(anchor) => format!("moved after {anchor}"),
        };
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, 'ranked', ?3)",
            params![item.id, now_rfc3339(), note],
        )?;
        tx.commit()?;

        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    /// Set or clear an item's parent. Any item may be a parent; cycles and
    /// self-parenting are rejected.
    pub fn set_parent(
        &mut self,
        board_id: i64,
        key: &str,
        parent_key: Option<&str>,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;

        let parent_id = match parent_key {
            Some(parent_key) => {
                let parent = query_item(&tx, board_id, parent_key)?
                    .ok_or_else(|| StoreError::ItemNotFound(parent_key.to_string()))?;
                if parent.id == item.id {
                    return Err(StoreError::ParentSelf(item.key));
                }
                if parent_would_cycle(&tx, board_id, item.id, parent.id)? {
                    return Err(StoreError::ParentCycle(item.key, parent.key));
                }
                Some(parent.id)
            }
            None => None,
        };
        if item.parent_id == parent_id {
            return Ok(item);
        }

        tx.execute(
            "UPDATE item SET parent_id = ?1 WHERE id = ?2",
            params![parent_id, item.id],
        )?;
        let note = match parent_key {
            Some(parent) => format!("parent {parent}"),
            None => "parent cleared".to_string(),
        };
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, 'parent_changed', ?3)",
            params![item.id, now_rfc3339(), note],
        )?;
        tx.commit()?;

        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    pub fn children_of(&self, board_id: i64, key: &str) -> Result<Vec<Item>, StoreError> {
        let item = self
            .get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {ITEM_COLUMNS} FROM item
             WHERE board_id = ?1 AND parent_id = ?2 AND archived_at IS NULL
             ORDER BY priority ASC, rank ASC, id ASC"
        ))?;
        let rows = stmt.query_map(params![board_id, item.id], map_item)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// The parent and direct children of one item.
    pub fn hierarchy_for_item(
        &self,
        board_id: i64,
        key: &str,
    ) -> Result<(Option<Item>, Vec<Item>), StoreError> {
        let item = self
            .get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let parent = match item.parent_id {
            Some(parent_id) => self.get_item_by_id(board_id, parent_id)?,
            None => None,
        };
        let children = self.children_of(board_id, key)?;
        Ok((parent, children))
    }

    fn get_item_by_id(&self, board_id: i64, id: i64) -> Result<Option<Item>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {ITEM_COLUMNS} FROM item WHERE board_id = ?1 AND id = ?2"),
                params![board_id, id],
                map_item,
            )
            .optional()?)
    }

    /// Copy or move an item into another board.
    ///
    /// Links, events, dependencies and hierarchy are not copied. A move
    /// archives the source item and records `moved_to_board`, keeping its
    /// history on the source board.
    pub fn transfer_item(
        &mut self,
        source_board_id: i64,
        target_board_id: i64,
        key: &str,
        copy: bool,
    ) -> Result<Item, StoreError> {
        if source_board_id == target_board_id {
            return Err(StoreError::SameBoardTransfer);
        }
        let target_board = self
            .board_by_id(target_board_id)?
            .ok_or_else(|| StoreError::BoardNotFound(target_board_id.to_string()))?;
        if target_board.archived_at.is_some() {
            return Err(StoreError::BoardArchived(target_board.slug));
        }

        let tx = self.write_tx()?;
        let source = query_item(&tx, source_board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if source.archived_at.is_some() {
            return Err(StoreError::ItemArchived(source.key));
        }

        let new = NewItem {
            kind: source.kind,
            title: source.title.clone(),
            description: source.description.clone(),
            acceptance: source.acceptance.clone(),
            priority: source.priority,
            points: source.points,
            labels: source.labels.clone(),
            external_ref: source.external_ref.clone(),
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            due_on: source.due_on.clone(),
            estimate_minutes: source.estimate_minutes,
            spent_minutes: source.spent_minutes,
            goal_item: false,
        };
        new.validate()?;

        let now = now_rfc3339();
        let keys = insert_plan_items(&tx, target_board_id, None, std::slice::from_ref(&new), &now)?;
        let target_key = keys
            .into_iter()
            .next()
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;

        if !copy {
            tx.execute(
                "UPDATE item
                 SET archived_at = ?1, updated_at = ?1,
                     workspace_id = NULL, pane_id = NULL, tab_id = NULL, agent_name = NULL
                 WHERE id = ?2",
                params![now, source.id],
            )?;
            tx.execute(
                "INSERT INTO item_event (item_id, at, kind, note)
                 VALUES (?1, ?2, 'moved_to_board', ?3)",
                params![
                    source.id,
                    now,
                    format!("moved to board {}", target_board.slug)
                ],
            )?;
        }
        tx.commit()?;

        self.get_item(target_board_id, &target_key)?
            .ok_or_else(|| StoreError::ItemNotFound(target_key))
    }

    pub fn start_item_link(
        &mut self,
        board_id: i64,
        key: &str,
        workspace_id: &str,
        pane_id: &str,
        tab_id: Option<&str>,
        agent_name: &str,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if item.status != Status::Ready {
            return Err(StoreError::ItemNotReady(item.status));
        }
        ensure_transition(item.status, Status::InProgress)?;

        let now = now_rfc3339();
        tx.execute(
            "UPDATE item
             SET workspace_id = ?1, pane_id = ?2, tab_id = ?3, agent_name = ?4,
                 status = 'in_progress', blocked_by = NULL, completed_at = NULL,
                 awaiting_agent_work = 0, updated_at = ?5
             WHERE id = ?6",
            params![workspace_id, pane_id, tab_id, agent_name, now, item.id],
        )?;
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, 'started', ?3, 'in_progress', ?4)",
            params![item.id, now, item.status.as_str(), agent_name],
        )?;

        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    pub fn link_item(
        &mut self,
        board_id: i64,
        key: &str,
        workspace_id: Option<&str>,
        pane_id: Option<&str>,
        tab_id: Option<&str>,
        agent_name: Option<&str>,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let now = now_rfc3339();

        tx.execute(
            "UPDATE item
             SET workspace_id = COALESCE(?1, workspace_id),
                 pane_id = COALESCE(?2, pane_id),
                 tab_id = COALESCE(?3, tab_id),
                 agent_name = COALESCE(?4, agent_name),
                 updated_at = ?5
             WHERE id = ?6",
            params![workspace_id, pane_id, tab_id, agent_name, now, item.id],
        )?;
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, note)
             VALUES (?1, ?2, 'linked', 'workspace/pane/agent link updated')",
            params![item.id, now],
        )?;

        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    pub fn unlink_item(&mut self, board_id: i64, key: &str) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let now = now_rfc3339();

        tx.execute(
            "UPDATE item
             SET workspace_id = NULL, pane_id = NULL, tab_id = NULL, agent_name = NULL,
                 blocked_by = CASE WHEN blocked_by = 'agent' THEN NULL ELSE blocked_by END,
                 awaiting_agent_work = 0, updated_at = ?1
             WHERE id = ?2",
            params![now, item.id],
        )?;
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, note)
             VALUES (?1, ?2, 'unlinked', 'workspace/pane/agent link cleared')",
            params![item.id, now],
        )?;

        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    pub fn update_item(
        &mut self,
        board_id: i64,
        key: &str,
        edit: &ItemEdit,
    ) -> Result<Item, StoreError> {
        let title = edit.title.trim();
        if title.is_empty() {
            return Err(DomainError::EmptyTitle.into());
        }
        if !(1..=5).contains(&edit.priority) {
            return Err(DomainError::InvalidPriority.into());
        }
        if let Some(points) = edit.points
            && points > 100
        {
            return Err(DomainError::InvalidPoints.into());
        }

        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let now = now_rfc3339();
        let labels = serde_json::to_string(&edit.labels)?;
        let description = clean_text(edit.description.as_deref());
        let acceptance = clean_text(edit.acceptance.as_deref());
        let due_on = match &edit.due_on {
            Some(value) => validate_due_on(value.as_deref())?,
            None => item.due_on.clone(),
        };
        let estimate_minutes = match edit.estimate_minutes {
            Some(value) => value,
            None => item.estimate_minutes,
        };
        let spent_minutes = match edit.spent_minutes {
            Some(value) => value,
            None => item.spent_minutes,
        };

        tx.execute(
            "UPDATE item
             SET title = ?1, kind = ?2, priority = ?3, points = ?4,
                 description = ?5, acceptance = ?6, labels = ?7,
                 external_ref = ?8, updated_at = ?9,
                 due_on = ?10, estimate_minutes = ?11, spent_minutes = ?12
             WHERE id = ?13",
            params![
                title,
                edit.kind.as_str(),
                edit.priority,
                edit.points,
                description,
                acceptance,
                labels,
                edit.external_ref.as_deref(),
                now,
                due_on,
                estimate_minutes,
                spent_minutes,
                item.id
            ],
        )?;
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, 'edited', ?3, ?3, 'fields updated')",
            params![item.id, now, item.status.as_str()],
        )?;

        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    /// Move an item into the active sprint, or back to the backlog with
    /// `sprint_id = None`. Done and cancelled items are historical, so they
    /// cannot be replanned.
    pub fn set_item_sprint(
        &mut self,
        board_id: i64,
        key: &str,
        sprint_id: Option<i64>,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if matches!(item.status, Status::Done | Status::Cancelled) {
            return Err(StoreError::ItemNotPlannable(item.status));
        }

        let sprint_name = match sprint_id {
            Some(id) => {
                let name = tx
                    .query_row(
                        "SELECT name FROM sprint
                         WHERE id = ?1 AND board_id = ?2 AND state = 'active'",
                        params![id, board_id],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()?;
                Some(name.ok_or(StoreError::NoActiveSprint(board_id))?)
            }
            None => None,
        };

        let now = now_rfc3339();
        tx.execute(
            "UPDATE item SET sprint_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![sprint_id, now, item.id],
        )?;
        if item.sprint_id != sprint_id {
            if let Some(previous) = item.sprint_id {
                let previous_name: String =
                    tx.query_row("SELECT name FROM sprint WHERE id = ?1", [previous], |row| {
                        row.get(0)
                    })?;
                record_scope_event(
                    &tx,
                    item.id,
                    EventKind::RemovedFromSprint,
                    previous,
                    &previous_name,
                    &now,
                )?;
            }
            if let (Some(id), Some(name)) = (sprint_id, &sprint_name) {
                record_scope_event(&tx, item.id, EventKind::AddedToSprint, id, name, &now)?;
            }
        }

        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    pub fn block_item(
        &mut self,
        board_id: i64,
        key: &str,
        reason: Option<&str>,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        ensure_transition(item.status, Status::Blocked)?;
        apply_transition(
            &tx,
            &item,
            Status::Blocked,
            Some(BlockedBy::Human),
            EventKind::Blocked,
            reason,
        )?;
        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    pub fn unblock_item(
        &mut self,
        board_id: i64,
        key: &str,
        note: Option<&str>,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if item.status != Status::Blocked {
            return Err(StoreError::ItemNotBlocked(item.status));
        }
        ensure_transition(item.status, Status::InProgress)?;
        apply_transition(
            &tx,
            &item,
            Status::InProgress,
            None,
            EventKind::Unblocked,
            note,
        )?;
        let link_present = item.workspace_id.is_some()
            || item.pane_id.is_some()
            || item.tab_id.is_some()
            || item.agent_name.is_some();
        if link_present {
            tx.execute(
                "UPDATE item SET awaiting_agent_work = 1 WHERE id = ?1",
                params![item.id],
            )?;
        }
        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    /// All dependencies on the board, expressed with item keys.
    pub fn list_dependencies(&self, board_id: i64) -> Result<Vec<ItemDependency>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT blocker.key, blocked.key
             FROM item_dependency dep
             JOIN item blocker ON blocker.id = dep.blocker_id
             JOIN item blocked ON blocked.id = dep.blocked_id
             WHERE blocker.board_id = ?1 AND blocked.board_id = ?1
             ORDER BY blocker.key, blocked.key",
        )?;
        let rows = stmt.query_map([board_id], |row| {
            Ok(ItemDependency {
                blocker_key: row.get(0)?,
                blocked_key: row.get(1)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StoreError::from)
    }

    /// Dependencies as `blocked item id -> blocker item ids`, for the TUI.
    pub fn dependencies_for_board(
        &self,
        board_id: i64,
    ) -> Result<HashMap<i64, Vec<i64>>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT dep.blocked_id, dep.blocker_id
             FROM item_dependency dep
             JOIN item blocked ON blocked.id = dep.blocked_id
             WHERE blocked.board_id = ?1
             ORDER BY dep.blocker_id",
        )?;
        let rows = stmt.query_map([board_id], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })?;
        let mut dependencies: HashMap<i64, Vec<i64>> = HashMap::new();
        for row in rows {
            let (blocked_id, blocker_id) = row?;
            dependencies.entry(blocked_id).or_default().push(blocker_id);
        }
        Ok(dependencies)
    }

    /// Items this item waits on, and items that wait on this item.
    pub fn dependencies_for_item(
        &self,
        board_id: i64,
        key: &str,
    ) -> Result<(Vec<Item>, Vec<Item>), StoreError> {
        let item = self
            .get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;

        let blocked_by = {
            let mut stmt = self.conn.prepare(&format!(
                "SELECT {ITEM_COLUMNS_QUALIFIED} FROM item
                 JOIN item_dependency dep ON dep.blocker_id = item.id
                 WHERE item.board_id = ?1 AND dep.blocked_id = ?2
                 ORDER BY item.priority ASC, item.rank ASC, item.id ASC"
            ))?;
            let rows = stmt.query_map(params![board_id, item.id], map_item)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let blocks = {
            let mut stmt = self.conn.prepare(&format!(
                "SELECT {ITEM_COLUMNS_QUALIFIED} FROM item
                 JOIN item_dependency dep ON dep.blocked_id = item.id
                 WHERE item.board_id = ?1 AND dep.blocker_id = ?2
                 ORDER BY item.priority ASC, item.rank ASC, item.id ASC"
            ))?;
            let rows = stmt.query_map(params![board_id, item.id], map_item)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        Ok((blocked_by, blocks))
    }

    /// Blockers that are not Done or Cancelled yet.
    pub fn open_blockers(&self, board_id: i64, key: &str) -> Result<Vec<Item>, StoreError> {
        let item = self
            .get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {ITEM_COLUMNS_QUALIFIED} FROM item
             JOIN item_dependency dep ON dep.blocker_id = item.id
             WHERE item.board_id = ?1 AND dep.blocked_id = ?2
               AND item.status NOT IN ('done', 'cancelled')
               AND item.archived_at IS NULL
             ORDER BY item.priority ASC, item.rank ASC, item.id ASC"
        ))?;
        let rows = stmt.query_map(params![board_id, item.id], map_item)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Ready items whose blockers are all Done or Cancelled.
    pub fn list_ready_items(&self, board_id: i64) -> Result<Vec<Item>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {ITEM_COLUMNS} FROM item
             WHERE board_id = ?1 AND status = 'ready' AND archived_at IS NULL
               AND NOT EXISTS (
                 SELECT 1 FROM item_dependency dep
                 JOIN item blocker ON blocker.id = dep.blocker_id
                 WHERE dep.blocked_id = item.id
                   AND blocker.status NOT IN ('done', 'cancelled')
                   AND blocker.archived_at IS NULL
               )
             ORDER BY priority ASC, rank ASC, id ASC"
        ))?;
        let rows = stmt.query_map([board_id], map_item)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Mark `blocked_key` as waiting on `blocker_key`.
    ///
    /// Adding an existing dependency is a no-op. Self-dependencies and cycles
    /// are rejected, and the blocked item records a `dependency_added` event.
    pub fn add_dependency(
        &mut self,
        board_id: i64,
        blocked_key: &str,
        blocker_key: &str,
    ) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        let blocked = query_item(&tx, board_id, blocked_key)?
            .ok_or_else(|| StoreError::ItemNotFound(blocked_key.to_string()))?;
        let blocker = query_item(&tx, board_id, blocker_key)?
            .ok_or_else(|| StoreError::ItemNotFound(blocker_key.to_string()))?;
        if blocked.id == blocker.id {
            return Err(StoreError::DependencySelf(blocked.key));
        }

        let exists: i64 = tx.query_row(
            "SELECT COUNT(*) FROM item_dependency WHERE blocker_id = ?1 AND blocked_id = ?2",
            params![blocker.id, blocked.id],
            |row| row.get(0),
        )?;
        if exists > 0 {
            return Ok(());
        }
        if dependency_would_cycle(&tx, board_id, blocker.id, blocked.id)? {
            return Err(StoreError::DependencyCycle(blocker.key, blocked.key));
        }

        let now = now_rfc3339();
        tx.execute(
            "INSERT INTO item_dependency (blocker_id, blocked_id, created_at)
             VALUES (?1, ?2, ?3)",
            params![blocker.id, blocked.id, now],
        )?;
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, ?3, ?4)",
            params![
                blocked.id,
                now,
                "dependency_added",
                format!("blocked by {}", blocker.key)
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn remove_dependency(
        &mut self,
        board_id: i64,
        blocked_key: &str,
        blocker_key: &str,
    ) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        let blocked = query_item(&tx, board_id, blocked_key)?
            .ok_or_else(|| StoreError::ItemNotFound(blocked_key.to_string()))?;
        let blocker = query_item(&tx, board_id, blocker_key)?
            .ok_or_else(|| StoreError::ItemNotFound(blocker_key.to_string()))?;

        let removed = tx.execute(
            "DELETE FROM item_dependency WHERE blocker_id = ?1 AND blocked_id = ?2",
            params![blocker.id, blocked.id],
        )?;
        if removed == 0 {
            return Err(StoreError::DependencyNotFound(blocked.key, blocker.key));
        }

        let now = now_rfc3339();
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, ?3, ?4)",
            params![
                blocked.id,
                now,
                "dependency_removed",
                format!("no longer blocked by {}", blocker.key)
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Hide an item from normal lists without deleting its history.
    pub fn archive_item(&mut self, board_id: i64, key: &str) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if item.archived_at.is_some() {
            return Ok(item);
        }
        let now = now_rfc3339();
        tx.execute(
            "UPDATE item SET archived_at = ?1, updated_at = ?1 WHERE id = ?2",
            params![now, item.id],
        )?;
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, 'archived', ?3)",
            params![item.id, now, format!("from {}", item.status.as_str())],
        )?;
        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    pub fn unarchive_item(&mut self, board_id: i64, key: &str) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if item.archived_at.is_none() {
            return Ok(item);
        }
        let now = now_rfc3339();
        tx.execute(
            "UPDATE item SET archived_at = NULL, updated_at = ?1 WHERE id = ?2",
            params![now, item.id],
        )?;
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind) VALUES (?1, ?2, 'unarchived')",
            params![item.id, now],
        )?;
        // Archived in-flight work skips the carryover of `close_sprint`. If
        // its sprint closed meanwhile, apply that carryover now instead of
        // reviving it inside a closed sprint.
        if !is_terminal(item.status)
            && let Some(closed) = closed_sprint_name(&tx, &item)?
        {
            tx.execute(
                "UPDATE item
                 SET sprint_id = NULL, status = 'backlog', blocked_by = NULL
                 WHERE id = ?1",
                params![item.id],
            )?;
            clear_link(&tx, item.id)?;
            tx.execute(
                "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
                 VALUES (?1, ?2, 'sprint_closed', ?3, 'backlog', ?4)",
                params![item.id, now, item.status.as_str(), closed],
            )?;
        }
        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    pub fn apply_agent_states(
        &mut self,
        board_id: i64,
        updates: &[AgentStateUpdate],
    ) -> Result<Vec<AgentSyncChange>, StoreError> {
        let tx = self.write_tx()?;
        let items: Vec<Item> = {
            let mut stmt = tx.prepare(&format!(
                "SELECT {ITEM_COLUMNS} FROM item
                 WHERE board_id = ?1 AND (pane_id IS NOT NULL OR agent_name IS NOT NULL)
                   AND archived_at IS NULL"
            ))?;
            let rows = stmt.query_map([board_id], map_item)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        let now = Timestamp::now();
        let mut changes = Vec::new();
        for item in items {
            let settled = !link_is_fresh(&item, now);

            let Some(update) = find_agent_update(&item, updates) else {
                // Herdr only lists live agents. A linked item whose agent or
                // pane disappeared (agent exited, workspace closed) would
                // otherwise stay In Progress forever; bring it back for a
                // human instead.
                if settled && is_active_work(&item) && can_transition(item.status, Status::Review) {
                    apply_transition(
                        &tx,
                        &item,
                        Status::Review,
                        None,
                        EventKind::AgentSync,
                        Some("agent exited"),
                    )?;
                    changes.push(AgentSyncChange {
                        key: item.key.clone(),
                        from: item.status,
                        to: Status::Review,
                        agent_status: "gone".to_string(),
                    });
                }
                continue;
            };

            // The agent has picked the item up again; the rework wait is over.
            // `apply_transition` clears the flag on status changes, but
            // `working` while already In Progress produces no transition.
            if item.awaiting_agent_work && matches!(update.status.as_str(), "working" | "blocked") {
                tx.execute(
                    "UPDATE item SET awaiting_agent_work = 0 WHERE id = ?1",
                    params![item.id],
                )?;
            }

            let (target, blocked_by, note): (Option<Status>, Option<BlockedBy>, &str) =
                match update.status.as_str() {
                    "working" => {
                        if item.status == Status::Ready
                            || (item.status == Status::Blocked
                                && item.blocked_by == Some(BlockedBy::Agent))
                        {
                            (Some(Status::InProgress), None, "agent working")
                        } else {
                            (None, None, "")
                        }
                    }
                    "blocked" => {
                        if item.status == Status::InProgress {
                            (
                                Some(Status::Blocked),
                                Some(BlockedBy::Agent),
                                "agent blocked",
                            )
                        } else {
                            (None, None, "")
                        }
                    }
                    "done" => {
                        if matches!(item.status, Status::InProgress | Status::Blocked)
                            && item.blocked_by != Some(BlockedBy::Human)
                            && !item.awaiting_agent_work
                        {
                            (Some(Status::Review), None, "agent done")
                        } else {
                            (None, None, "")
                        }
                    }
                    // A finished turn is reported as `done` until the user has
                    // seen it, then as `idle`. Treat idle as completion, but
                    // only after a short grace period so the immediate reload
                    // after `start`/`link` (agent still idle, prompt not yet
                    // picked up) cannot bounce the item into Review.
                    "idle" if settled && is_active_work(&item) && !item.awaiting_agent_work => {
                        (Some(Status::Review), None, "agent finished")
                    }
                    _ => (None, None, ""),
                };

            let Some(target) = target else { continue };
            if !can_transition(item.status, target) {
                continue;
            }

            apply_transition(
                &tx,
                &item,
                target,
                blocked_by,
                EventKind::AgentSync,
                Some(note),
            )?;
            changes.push(AgentSyncChange {
                key: item.key.clone(),
                from: item.status,
                to: target,
                agent_status: update.status.clone(),
            });
        }

        tx.commit()?;
        Ok(changes)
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
    pub fn start_sprint_with_plan(
        &mut self,
        board_id: i64,
        name: &str,
        days: u32,
        goal: Option<&str>,
        items: &[NewItem],
        reuse_keys: &[String],
    ) -> Result<(Sprint, Vec<Item>, Vec<Item>), StoreError> {
        if items.is_empty() && reuse_keys.is_empty() {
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
        assign_reused_items(&tx, board_id, sprint_id, name, reuse_keys, &now)?;
        tx.commit()?;

        let sprint = self
            .sprint_by_id(sprint_id)?
            .ok_or_else(|| StoreError::NoActiveSprint(board_id))?;
        let created = self.items_by_keys(board_id, &keys)?;
        let reused = self.items_by_keys(board_id, reuse_keys)?;
        Ok((sprint, created, reused))
    }

    /// Add new items and/or reuse existing backlog items in the active sprint.
    pub fn append_items_to_sprint(
        &mut self,
        board_id: i64,
        items: &[NewItem],
        reuse_keys: &[String],
    ) -> Result<(Sprint, Vec<Item>, Vec<Item>), StoreError> {
        if items.is_empty() && reuse_keys.is_empty() {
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
        let keys = insert_plan_items(&tx, board_id, Some(sprint.id), items, &now)?;
        assign_reused_items(&tx, board_id, sprint.id, &sprint.name, reuse_keys, &now)?;
        tx.commit()?;

        let sprint = self
            .sprint_by_id(sprint.id)?
            .ok_or_else(|| StoreError::NoActiveSprint(board_id))?;
        let created = self.items_by_keys(board_id, &keys)?;
        let reused = self.items_by_keys(board_id, reuse_keys)?;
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

    fn items_by_keys(&self, board_id: i64, keys: &[String]) -> Result<Vec<Item>, StoreError> {
        let mut items = Vec::with_capacity(keys.len());
        for key in keys {
            if let Some(item) = self.get_item(board_id, key)? {
                items.push(item);
            }
        }
        Ok(items)
    }

    pub fn start_sprint(
        &mut self,
        board_id: i64,
        name: &str,
        days: u32,
        goal: Option<&str>,
    ) -> Result<Sprint, StoreError> {
        if !is_valid_sprint_length(days) {
            return Err(StoreError::InvalidSprintDays(days));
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
            .ok_or_else(|| StoreError::NoActiveSprint(board_id))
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
        if self.sprint_name_taken(board_id, name, None)? {
            return Err(StoreError::SprintNameExists(name.to_string()));
        }

        let today = ZonedDateTime::now().date();
        let ends = today
            .checked_add(i64::from(days - 1).days())
            .map_err(|_| StoreError::InvalidSprintDays(days))?;
        let now = now_rfc3339();

        self.conn.execute(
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
        let id = self.conn.last_insert_rowid();
        self.sprint_by_id(id)?
            .ok_or_else(|| StoreError::SprintNotFound(name.to_string()))
    }

    /// Activate a planned sprint, restarting its timebox from today.
    pub fn start_planned_sprint(
        &mut self,
        board_id: i64,
        name: &str,
    ) -> Result<Sprint, StoreError> {
        let name = name.trim();
        if let Some(active) = self.current_sprint(board_id)? {
            return Err(StoreError::ActiveSprintExists(active.name));
        }

        let sprint = self
            .sprint_by_name(board_id, name)?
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

        self.conn.execute(
            "UPDATE sprint
             SET state = 'active', starts_on = ?1, ends_on = ?2, closed_at = NULL
             WHERE id = ?3",
            params![
                today.strftime("%Y-%m-%d").to_string(),
                ends.strftime("%Y-%m-%d").to_string(),
                sprint.id
            ],
        )?;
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
                        scope_added_points, scope_removed_points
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
                        scope_added_points, scope_removed_points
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
        let sprint = self
            .sprint_by_id(sprint_id)?
            .filter(|sprint| sprint.board_id == board_id)
            .ok_or_else(|| StoreError::SprintNotFound(sprint_id.to_string()))?;
        if sprint.state.is_finished() {
            return Err(StoreError::SprintClosed(sprint.name));
        }

        let name = match &edit.name {
            Some(name) => validated_sprint_name(name)?,
            None => sprint.name.as_str(),
        };
        if name != sprint.name.as_str()
            && self.sprint_name_taken(board_id, name, Some(sprint.id))?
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

        self.conn.execute(
            "UPDATE sprint SET name = ?1, goal = ?2, ends_on = ?3 WHERE id = ?4",
            params![name, goal, ends.strftime("%Y-%m-%d").to_string(), sprint.id],
        )?;
        self.sprint_by_id(sprint.id)?
            .ok_or_else(|| StoreError::SprintNotFound(name.to_string()))
    }

    /// Link a sprint to its requirements document (or clear the link).
    ///
    /// The path is stored as given; callers normally pass a path relative to
    /// the board's repository root.
    pub fn set_sprint_requirements(
        &mut self,
        board_id: i64,
        sprint_id: i64,
        path: Option<&str>,
    ) -> Result<Sprint, StoreError> {
        let changed = self.conn.execute(
            "UPDATE sprint SET requirements_path = ?1 WHERE id = ?2 AND board_id = ?3",
            params![path, sprint_id, board_id],
        )?;
        if changed == 0 {
            return Err(StoreError::SprintNotFound(sprint_id.to_string()));
        }
        self.sprint_by_id(sprint_id)?
            .ok_or_else(|| StoreError::SprintNotFound(sprint_id.to_string()))
    }

    fn sprint_name_taken(
        &self,
        board_id: i64,
        name: &str,
        except_id: Option<i64>,
    ) -> Result<bool, StoreError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM sprint
             WHERE board_id = ?1 AND name = ?2 AND (?3 IS NULL OR id <> ?3)",
            params![board_id, name, except_id],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }

    pub fn current_sprint(&self, board_id: i64) -> Result<Option<Sprint>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, board_id, name, goal, starts_on, ends_on, state,
                        velocity_points, created_at, closed_at,
                        requirements_path, capacity_points, committed_points, goal_met, goal_note,
                        goal_items_done, goal_items_total, cancel_reason,
                        scope_added_points, scope_removed_points
                 FROM sprint
                 WHERE board_id = ?1 AND state = 'active'
                 ORDER BY id DESC LIMIT 1",
                [board_id],
                map_sprint,
            )
            .optional()?)
    }

    pub fn sprint_by_id(&self, id: i64) -> Result<Option<Sprint>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, board_id, name, goal, starts_on, ends_on, state,
                        velocity_points, created_at, closed_at,
                        requirements_path, capacity_points, committed_points, goal_met, goal_note,
                        goal_items_done, goal_items_total, cancel_reason,
                        scope_added_points, scope_removed_points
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
                        scope_added_points, scope_removed_points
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
                        scope_added_points, scope_removed_points
             FROM sprint WHERE board_id = ?1 ORDER BY id DESC",
        )?;
        let rows = stmt.query_map([board_id], map_sprint)?;
        let mut sprints = Vec::new();
        for row in rows {
            sprints.push(row?);
        }
        Ok(sprints)
    }

    /// Record today's remaining/done points for the active sprint.
    ///
    /// The write is an upsert so the latest values for the day win. Returns
    /// `None` when the board has no active sprint.
    pub fn snapshot_sprint(&mut self, board_id: i64) -> Result<Option<SprintSnapshot>, StoreError> {
        let Some(sprint) = self.current_sprint(board_id)? else {
            return Ok(None);
        };

        let remaining_points: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(points), 0) FROM item
             WHERE sprint_id = ?1 AND status NOT IN ('done', 'cancelled')
               AND archived_at IS NULL",
            [sprint.id],
            |row| row.get(0),
        )?;
        let done_points: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(points), 0) FROM item
             WHERE sprint_id = ?1 AND status = 'done'",
            [sprint.id],
            |row| row.get(0),
        )?;

        let snapshot = SprintSnapshot {
            sprint_id: sprint.id,
            day: ZonedDateTime::now().date().strftime("%Y-%m-%d").to_string(),
            remaining_points: remaining_points.max(0) as u32,
            done_points: done_points.max(0) as u32,
        };

        // Avoid touching the database (and the WAL mtime watched by the TUI)
        // when today's snapshot already matches.
        let existing: Option<(i64, i64)> = self
            .conn
            .query_row(
                "SELECT remaining_points, done_points FROM sprint_snapshot
                 WHERE sprint_id = ?1 AND day = ?2",
                params![snapshot.sprint_id, &snapshot.day],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if existing
            == Some((
                i64::from(snapshot.remaining_points),
                i64::from(snapshot.done_points),
            ))
        {
            return Ok(Some(snapshot));
        }

        self.conn.execute(
            "INSERT INTO sprint_snapshot (sprint_id, day, remaining_points, done_points)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(sprint_id, day) DO UPDATE SET
               remaining_points = excluded.remaining_points,
               done_points = excluded.done_points",
            params![
                snapshot.sprint_id,
                snapshot.day,
                snapshot.remaining_points,
                snapshot.done_points
            ],
        )?;
        Ok(Some(snapshot))
    }

    /// Lead and cycle times for Done items on a board.
    ///
    /// Lead = `created_at` -> completion; cycle = first `in_progress` event ->
    /// completion. Items without a completion timestamp are skipped.
    pub fn item_timings(&self, board_id: i64) -> Result<Vec<ItemTiming>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, key, created_at, completed_at FROM item
             WHERE board_id = ?1 AND status = 'done'
             ORDER BY completed_at DESC, id DESC",
        )?;
        let rows = stmt.query_map([board_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })?;

        let mut timings = Vec::new();
        for row in rows {
            let (id, key, created_at, completed_at) = row?;
            let finished = completed_at.as_deref().and_then(parse_rfc3339).or_else(|| {
                self.conn
                    .query_row(
                        "SELECT at FROM item_event
                             WHERE item_id = ?1 AND to_status = 'done'
                             ORDER BY id DESC LIMIT 1",
                        [id],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()
                    .ok()
                    .flatten()
                    .and_then(|value| parse_rfc3339(&value))
            });
            let Some(finished) = finished else {
                continue;
            };

            let created = parse_rfc3339(&created_at);
            let started = self
                .conn
                .query_row(
                    "SELECT at FROM item_event
                     WHERE item_id = ?1 AND to_status = 'in_progress'
                     ORDER BY id ASC LIMIT 1",
                    [id],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
                .and_then(|value| parse_rfc3339(&value));

            timings.push(ItemTiming {
                key,
                lead_minutes: created.map(|created| (finished - created).as_mins().max(0)),
                cycle_minutes: started.map(|started| (finished - started).as_mins().max(0)),
            });
        }
        Ok(timings)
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

    /// Count non-archived items in one status (used for WIP warnings).
    pub fn count_items_in_status(&self, board_id: i64, status: Status) -> Result<u32, StoreError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM item
             WHERE board_id = ?1 AND status = ?2 AND archived_at IS NULL",
            params![board_id, status.as_str()],
            |row| row.get(0),
        )?;
        Ok(count.max(0) as u32)
    }

    /// Rebuild daily status counts for a sprint's cumulative flow diagram.
    ///
    /// Only items currently in the sprint and not archived are counted; each
    /// item's historical status is replayed from its `to_status` events. Days
    /// after `through` (usually today) are not emitted.
    pub fn cfd_points(&self, sprint: &Sprint, through: Date) -> Result<Vec<CfdPoint>, StoreError> {
        let Some((start, end)) = sprint.date_range() else {
            return Ok(Vec::new());
        };
        let end = end.min(through);
        if end < start {
            return Ok(Vec::new());
        }

        let mut item_stmt = self.conn.prepare(
            "SELECT id, status, created_at FROM item
             WHERE sprint_id = ?1 AND status != 'cancelled' AND archived_at IS NULL
             ORDER BY id ASC",
        )?;
        let items = item_stmt
            .query_map([sprint.id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut event_stmt = self.conn.prepare(
            "SELECT at, from_status, to_status FROM item_event
             WHERE item_id = ?1 AND to_status IS NOT NULL
             ORDER BY at ASC, id ASC",
        )?;
        let mut replay = Vec::with_capacity(items.len());
        for (id, status, created_at) in &items {
            let current = Status::from_str(status).unwrap_or(Status::Backlog);
            let events = event_stmt
                .query_map([id], |row| {
                    let at: String = row.get(0)?;
                    let from: Option<String> = row.get(1)?;
                    let to: Option<String> = row.get(2)?;
                    Ok((at, from, to))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let events = events
                .into_iter()
                .filter_map(|(at, from, to)| {
                    let to = Status::from_str(&to?).ok()?;
                    let from = from
                        .as_deref()
                        .and_then(|value| Status::from_str(value).ok());
                    Some((at, from, to))
                })
                .collect::<Vec<_>>();
            replay.push((created_at.clone(), events, current));
        }

        let mut points = Vec::new();
        let mut date = start;
        loop {
            let day = date.strftime("%Y-%m-%d").to_string();
            let mut counts: Vec<(Status, u32)> =
                Status::BOARD.iter().map(|status| (*status, 0)).collect();
            for (created_at, events, current) in &replay {
                let created_day = created_at.get(..10).unwrap_or(created_at.as_str());
                if created_day > day.as_str() {
                    continue;
                }
                let status = status_on(events, *current, &day);
                if let Some(slot) = counts
                    .iter_mut()
                    .find(|(candidate, _)| *candidate == status)
                {
                    slot.1 += 1;
                }
            }
            points.push(CfdPoint { day, counts });
            if date >= end {
                break;
            }
            match date.tomorrow().ok() {
                Some(next) => date = next,
                None => break,
            }
        }
        Ok(points)
    }

    pub fn list_snapshots(&self, sprint_id: i64) -> Result<Vec<SprintSnapshot>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT sprint_id, day, remaining_points, done_points
             FROM sprint_snapshot WHERE sprint_id = ?1 ORDER BY day ASC",
        )?;
        let rows = stmt.query_map([sprint_id], |row| {
            Ok(SprintSnapshot {
                sprint_id: row.get(0)?,
                day: row.get(1)?,
                remaining_points: row.get::<_, i64>(2)?.max(0) as u32,
                done_points: row.get::<_, i64>(3)?.max(0) as u32,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    #[cfg(test)]
    pub fn close_sprint(&mut self, board_id: i64) -> Result<SprintCloseSummary, StoreError> {
        self.close_sprint_with_goal(board_id, None, None)
    }

    /// Close the active sprint and record whether its Sprint Goal was met.
    pub fn close_sprint_with_goal(
        &mut self,
        board_id: i64,
        goal_met: Option<GoalOutcome>,
        goal_note: Option<&str>,
    ) -> Result<SprintCloseSummary, StoreError> {
        self.end_sprint(
            board_id,
            SprintEnd::Close {
                goal_met,
                goal_note,
            },
        )
    }

    /// Cancel the active sprint: unfinished work returns to the backlog and
    /// the sprint is not counted in velocity.
    pub fn cancel_sprint(
        &mut self,
        board_id: i64,
        reason: &str,
    ) -> Result<SprintCloseSummary, StoreError> {
        if reason.trim().is_empty() {
            return Err(StoreError::CancelReasonRequired);
        }
        self.end_sprint(board_id, SprintEnd::Cancel { reason })
    }

    fn end_sprint(
        &mut self,
        board_id: i64,
        end: SprintEnd<'_>,
    ) -> Result<SprintCloseSummary, StoreError> {
        let (goal_met, goal_note, cancel_reason) = match end {
            SprintEnd::Close {
                goal_met,
                goal_note,
            } => (goal_met, clean_text(goal_note), None),
            SprintEnd::Cancel { reason } => (None, None, clean_text(Some(reason))),
        };
        let cancelled = cancel_reason.is_some();
        let tx = self.write_tx()?;
        let sprint = tx
            .query_row(
                "SELECT id, board_id, name, goal, starts_on, ends_on, state,
                        velocity_points, created_at, closed_at,
                        requirements_path, capacity_points, committed_points, goal_met, goal_note,
                        goal_items_done, goal_items_total, cancel_reason,
                        scope_added_points, scope_removed_points
                 FROM sprint
                 WHERE board_id = ?1 AND state = 'active'
                 ORDER BY id DESC LIMIT 1",
                [board_id],
                map_sprint,
            )
            .optional()?
            .ok_or(StoreError::NoActiveSprint(board_id))?;

        let done_points: i64 = tx.query_row(
            "SELECT COALESCE(SUM(points), 0) FROM item
             WHERE sprint_id = ?1 AND status = 'done'",
            [sprint.id],
            |row| row.get(0),
        )?;
        let done_count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM item WHERE sprint_id = ?1 AND status = 'done'",
            [sprint.id],
            |row| row.get(0),
        )?;
        let committed_points: i64 = tx.query_row(
            "SELECT COALESCE(SUM(points), 0) FROM item
             WHERE sprint_id = ?1 AND status != 'cancelled'",
            [sprint.id],
            |row| row.get(0),
        )?;
        let (scope_added, scope_removed) = scope_changes(&tx, &sprint)?;
        let (goal_done, goal_total): (i64, i64) = tx.query_row(
            "SELECT COALESCE(SUM(status = 'done'), 0), COUNT(*) FROM item
             WHERE sprint_id = ?1 AND goal_item = 1 AND status != 'cancelled'
               AND archived_at IS NULL",
            [sprint.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;

        let carryover: Vec<Item> = {
            let mut stmt = tx.prepare(&format!(
                "SELECT {ITEM_COLUMNS} FROM item
                 WHERE sprint_id = ?1 AND status NOT IN ('done', 'cancelled')
                   AND archived_at IS NULL"
            ))?;
            let rows = stmt.query_map([sprint.id], map_item)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        // Archived work has left the active flow: it stays archived with its
        // sprint/status snapshot intact instead of being reopened as backlog.
        // Reported separately so the close summary does not silently drop it.
        let (archived_count, archived_points): (i64, i64) = tx.query_row(
            "SELECT COUNT(*), COALESCE(SUM(points), 0) FROM item
             WHERE sprint_id = ?1 AND archived_at IS NOT NULL
               AND status NOT IN ('done', 'cancelled')",
            [sprint.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;

        let now = now_rfc3339();
        let remaining_points: i64 = carryover
            .iter()
            .filter_map(|item| item.points)
            .map(i64::from)
            .sum();
        let day = ZonedDateTime::now().date().strftime("%Y-%m-%d").to_string();
        tx.execute(
            "INSERT INTO sprint_snapshot (sprint_id, day, remaining_points, done_points)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(sprint_id, day) DO UPDATE SET
               remaining_points = excluded.remaining_points,
               done_points = excluded.done_points",
            params![sprint.id, day, remaining_points, done_points],
        )?;

        let mut carryover_keys = Vec::new();
        let mut released = Vec::with_capacity(carryover.len());
        for item in carryover {
            let item_id = item.id;
            let key = item.key.clone();
            let status = item.status;
            released.push(item);
            // Returning work to the backlog also ends its agent run, so the
            // workspace/pane/agent link must not survive into the next sprint.
            tx.execute(
                "UPDATE item
                 SET sprint_id = NULL, status = 'backlog', blocked_by = NULL,
                     workspace_id = NULL, pane_id = NULL, tab_id = NULL,
                     agent_name = NULL, awaiting_agent_work = 0,
                     updated_at = ?1
                 WHERE id = ?2",
                params![now, item_id],
            )?;
            let kind = if cancelled {
                EventKind::SprintCancelled
            } else {
                EventKind::SprintClosed
            };
            tx.execute(
                "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
                 VALUES (?1, ?2, ?3, ?4, 'backlog', ?5)",
                params![item_id, now, kind.as_str(), status.as_str(), sprint.name],
            )?;
            if status == Status::Review {
                end_review_visit(&tx, item_id, &now, "closed by sprint close")?;
            }
            carryover_keys.push(key);
        }

        let state = if cancelled {
            SprintState::Cancelled
        } else {
            SprintState::Closed
        };
        // A cancelled sprint delivered no committed Increment, so it records
        // no velocity; its Done items keep the sprint for history.
        let velocity = (!cancelled).then_some(done_points);
        tx.execute(
            "UPDATE sprint
             SET state = ?9, velocity_points = ?1, committed_points = ?2,
                 closed_at = ?3, goal_met = ?5, goal_note = ?6,
                 goal_items_done = ?7, goal_items_total = ?8, cancel_reason = ?10,
                 scope_added_points = ?11, scope_removed_points = ?12
             WHERE id = ?4",
            params![
                velocity,
                committed_points,
                now,
                sprint.id,
                goal_met.map(GoalOutcome::as_str),
                goal_note,
                goal_done,
                goal_total,
                state.as_str(),
                cancel_reason,
                scope_added,
                scope_removed
            ],
        )?;
        tx.commit()?;

        let sprint = self
            .sprint_by_id(sprint.id)?
            .ok_or_else(|| StoreError::NoActiveSprint(board_id))?;

        Ok(SprintCloseSummary {
            sprint,
            done_points: done_points.max(0) as u32,
            done_count: done_count.max(0) as u32,
            carryover_count: carryover_keys.len() as u32,
            archived_count: archived_count.max(0) as u32,
            archived_points: archived_points.max(0) as u32,
            scope_added_points: scope_added.max(0) as u32,
            scope_removed_points: scope_removed.max(0) as u32,
            carryover_keys,
            carryover: released,
        })
    }

    /// Mark or unmark items as directly serving the Sprint Goal.
    pub fn set_goal_item(
        &mut self,
        board_id: i64,
        key: &str,
        goal_item: bool,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if item.goal_item != goal_item {
            let now = now_rfc3339();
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
        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    /// Record a Definition of Done check run as a `dod_checked` event.
    ///
    /// The full results are kept in the event payload so later views can show
    /// which entries passed; the note is a one-line summary for the history.
    pub fn record_dod_check(
        &mut self,
        board_id: i64,
        key: &str,
        results: &[DodCheckResult],
    ) -> Result<ItemEvent, StoreError> {
        let item = self
            .get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let passed = results.iter().filter(|result| result.passed).count();
        let failed: Vec<&str> = results
            .iter()
            .filter(|result| !result.passed)
            .map(|result| result.text.as_str())
            .collect();
        let note = if failed.is_empty() {
            format!("{passed}/{} DoD checks passed", results.len())
        } else {
            format!(
                "{passed}/{} DoD checks passed; failed: {}",
                results.len(),
                failed.join(", ")
            )
        };
        let at = now_rfc3339();
        self.conn.execute(
            "INSERT INTO item_event (item_id, at, kind, note, payload_json)
             VALUES (?1, ?2, 'dod_checked', ?3, ?4)",
            params![item.id, at, note, serde_json::to_string(results)?],
        )?;
        Ok(ItemEvent {
            id: self.conn.last_insert_rowid(),
            item_id: item.id,
            at,
            kind: "dod_checked".to_string(),
            from_status: None,
            to_status: None,
            note: Some(note),
        })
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
        let row: Option<(String, Option<String>)> = self
            .conn
            .query_row(
                "SELECT at, payload_json FROM item_event
                 WHERE item_id = ?1 AND kind = 'dod_checked'
                   AND id > COALESCE((
                     SELECT MAX(id) FROM item_event
                     WHERE item_id = ?1 AND to_status = 'review'
                       AND from_status IS NOT NULL AND from_status <> 'review'
                   ), 0)
                 ORDER BY id DESC LIMIT 1",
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
        let mut stmt = self.conn.prepare(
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
    fn backdate_item(&mut self, board_id: i64, key: &str, at: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE item SET updated_at = ?1 WHERE board_id = ?2 AND key = ?3",
            params![at, board_id, key],
        )?;
        Ok(())
    }

    /// Record a reviewer agent started for an item in Review.
    ///
    /// The reviewer may not be the implementing agent, and an item can have
    /// only one pending review at a time.
    pub fn start_review(&mut self, request: NewReview<'_>) -> Result<ItemReview, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, request.board_id, request.key)?
            .ok_or_else(|| StoreError::ItemNotFound(request.key.to_string()))?;
        if item.status != Status::Review {
            return Err(StoreError::ItemNotInReview(item.status));
        }
        if item.archived_at.is_some() {
            return Err(StoreError::ItemArchived(item.key.clone()));
        }
        if pending_finalize(&tx, item.id)?.is_some() {
            return Err(StoreError::PendingFinalizeBlocksReview(item.key.clone()));
        }
        // Agent names are the stable identity. A pane can be reused after the
        // implementing agent exits, so comparing panes would reject a valid
        // review in that case.
        if item.agent_name.as_deref() == Some(request.reviewer_agent) {
            return Err(StoreError::ReviewSelfAgent(item.key.clone()));
        }
        if pending_review(&tx, item.id)?.is_some() {
            return Err(StoreError::ReviewAlreadyPending(item.key.clone()));
        }

        let now = now_rfc3339();
        tx.execute(
            "INSERT INTO item_review
               (item_id, reviewer_agent, reviewer_pane, reviewer_workspace,
                reviewer_tab, token, base_ref, head_ref, requested_at, state)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'pending')",
            params![
                item.id,
                request.reviewer_agent,
                request.reviewer_pane,
                request.reviewer_workspace,
                request.reviewer_tab,
                request.token,
                request.base_ref,
                request.head_ref,
                now
            ],
        )?;
        let review_id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, 'review_requested', 'review', 'review', ?3)",
            params![item.id, now, format!("reviewer {}", request.reviewer_agent)],
        )?;
        tx.commit()?;

        self.review_by_id(review_id)?
            .ok_or_else(|| StoreError::ReviewNotFound(request.key.to_string()))
    }

    /// Record a reviewer verdict.
    ///
    /// `auto_done` is the `review.auto_done` policy: when set, an approval
    /// moves the item Review -> Done. Otherwise the item stays in Review and a
    /// human accepts it with the existing `d` / `item move ... done` path.
    /// A rejection never changes status; it leaves the note for a human.
    #[allow(clippy::too_many_arguments)]
    pub fn finish_review(
        &mut self,
        board_id: i64,
        key: &str,
        verdict: ReviewVerdict,
        note: Option<&str>,
        token: &str,
        auto_done: bool,
        dod: &[DodVerdict],
    ) -> Result<ReviewOutcome, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let review = pending_review(&tx, item.id)?
            .ok_or_else(|| StoreError::ReviewNotFound(key.to_string()))?;
        if review.token != token {
            return Err(StoreError::ReviewTokenMismatch(key.to_string()));
        }
        if item.status != Status::Review {
            return Err(StoreError::ItemNotInReview(item.status));
        }

        let now = now_rfc3339();
        let note = clean_text(note);
        let event_note = match note.as_deref() {
            Some(note) => format!("reviewer {}: {note}", review.reviewer_agent),
            None => format!("reviewer {}", review.reviewer_agent),
        };
        let state = verdict.state();
        let dod_json = if dod.is_empty() {
            None
        } else {
            Some(serde_json::to_string(dod)?)
        };
        tx.execute(
            "UPDATE item_review SET state = ?1, note = ?2, finished_at = ?3, dod_json = ?4
             WHERE id = ?5 AND state = 'pending'",
            params![state.as_str(), note, now, dod_json, review.id],
        )?;

        let kind = match verdict {
            ReviewVerdict::Approved => EventKind::ReviewApproved,
            ReviewVerdict::Rejected => EventKind::ReviewRejected,
        };
        if verdict == ReviewVerdict::Approved && auto_done {
            apply_transition(&tx, &item, Status::Done, None, kind, Some(&event_note))?;
            // Auto-done is the same terminal accept as a human move to Done:
            // the implementation link ends with the Review visit.
            clear_link(&tx, item.id)?;
        } else {
            tx.execute(
                "INSERT INTO item_event
                   (item_id, at, kind, from_status, to_status, note)
                 VALUES (?1, ?2, ?3, 'review', 'review', ?4)",
                params![item.id, now, kind.as_str(), event_note],
            )?;
        }
        tx.commit()?;

        let review = self
            .review_by_id(review.id)?
            .ok_or_else(|| StoreError::ReviewNotFound(key.to_string()))?;
        let item = self
            .get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        Ok(ReviewOutcome { review, item })
    }

    /// Cancel a pending review without a verdict.
    pub fn cancel_review(
        &mut self,
        board_id: i64,
        key: &str,
        note: Option<&str>,
    ) -> Result<ItemReview, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let review = pending_review(&tx, item.id)?
            .ok_or_else(|| StoreError::ReviewNotFound(key.to_string()))?;

        let now = now_rfc3339();
        tx.execute(
            "UPDATE item_review SET state = 'cancelled', note = ?1, finished_at = ?2
             WHERE id = ?3 AND state = 'pending'",
            params![clean_text(note), now, review.id],
        )?;
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, 'review_cancelled', 'review', 'review', ?3)",
            params![
                item.id,
                now,
                clean_text(note).unwrap_or_else(|| "review cancelled".to_string())
            ],
        )?;
        tx.commit()?;

        self.review_by_id(review.id)?
            .ok_or_else(|| StoreError::ReviewNotFound(key.to_string()))
    }

    /// Latest review round for an item, pending or finished.
    ///
    /// In Review this is scoped to the current visit: a round from an earlier
    /// visit is superseded and not returned, even though it stays in
    /// [`Store::reviews_for_item`] history. Outside Review the latest round is
    /// returned so callers can still show the last verdict as context.
    pub fn current_review(&self, item_id: i64) -> Result<Option<ItemReview>, StoreError> {
        latest_review(&self.conn, item_id)
    }

    /// Every review round for an item, oldest first.
    pub fn reviews_for_item(&self, item_id: i64) -> Result<Vec<ItemReview>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {REVIEW_COLUMNS} FROM item_review
             WHERE item_id = ?1 ORDER BY id ASC"
        ))?;
        let rows = stmt.query_map([item_id], map_review)?;
        let mut reviews = Vec::new();
        for row in rows {
            reviews.push(row?);
        }
        Ok(reviews)
    }

    /// Latest review per item for one board, keyed by item id.
    ///
    /// Like [`Store::current_review`], an item in Review only reports a round
    /// from the current visit; a finished round from an earlier visit stays in
    /// history but is not painted on the board.
    pub fn current_reviews(&self, board_id: i64) -> Result<HashMap<i64, ItemReview>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {REVIEW_COLUMNS_QUALIFIED} FROM item_review r
             JOIN item i ON i.id = r.item_id
             WHERE i.board_id = ?1
               AND (i.status <> 'review' OR r.superseded_at IS NULL)
               AND r.id = (
                 SELECT MAX(r2.id) FROM item_review r2 WHERE r2.item_id = r.item_id
               )"
        ))?;
        let rows = stmt.query_map([board_id], map_review)?;
        let mut reviews = HashMap::new();
        for row in rows {
            let review = row?;
            reviews.insert(review.item_id, review);
        }
        Ok(reviews)
    }

    /// Finished review rounds whose reviewer tab has not been closed yet.
    ///
    /// `reviewer_tab` is runtime bookkeeping, not history: the cleanup pass
    /// closes the tab and then nulls it, so a released round never comes back
    /// here on the next reload.
    pub fn reviews_with_open_tabs(&self, board_id: i64) -> Result<Vec<ItemReview>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {REVIEW_COLUMNS_QUALIFIED} FROM item_review r
             JOIN item i ON i.id = r.item_id
             WHERE i.board_id = ?1
               AND r.state <> 'pending'
               AND r.reviewer_tab IS NOT NULL
             ORDER BY r.id ASC"
        ))?;
        let rows = stmt.query_map([board_id], map_review)?;
        let mut reviews = Vec::new();
        for row in rows {
            reviews.push(row?);
        }
        Ok(reviews)
    }

    /// Forget a reviewer tab after it was closed (or was already gone).
    pub fn clear_review_tab(&self, review_id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE item_review SET reviewer_tab = NULL WHERE id = ?1",
            [review_id],
        )?;
        Ok(())
    }

    /// Cancel pending reviews whose reviewer agent has disappeared.
    ///
    /// Herdr only lists live agents, so a reviewer that exits without calling
    /// `item review finish` would otherwise leave the item permanently locked
    /// out of a second review round. Freshly requested reviews are protected
    /// by a settle window while the agent boots.
    pub fn abort_stale_reviews(
        &mut self,
        board_id: i64,
        live: &[AgentStateUpdate],
    ) -> Result<Vec<String>, StoreError> {
        let pending: Vec<(i64, String, ItemReview)> = {
            let mut stmt = self.conn.prepare(&format!(
                "SELECT i.key, {REVIEW_COLUMNS_QUALIFIED} FROM item_review r
                 JOIN item i ON i.id = r.item_id
                 WHERE i.board_id = ?1 AND r.state = 'pending'"
            ))?;
            let rows = stmt.query_map([board_id], |row| {
                Ok((row.get::<_, String>(0)?, map_review_qualified(row)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
                .into_iter()
                .map(|(key, review)| (review.item_id, key, review))
                .collect()
        };

        let now = Timestamp::now();
        let now_text = now_rfc3339();
        let mut aborted = Vec::new();
        for (item_id, key, review) in pending {
            let fresh = review
                .requested_at
                .parse::<Timestamp>()
                .map(|at| now.duration_since(at).as_secs() < REVIEW_SETTLE_GRACE_SECS)
                .unwrap_or(true);
            if fresh {
                continue;
            }
            let alive = live.iter().any(|update| {
                (review.reviewer_pane.is_some()
                    && update.pane_id.as_deref() == review.reviewer_pane.as_deref())
                    || update.agent_name.as_deref() == Some(review.reviewer_agent.as_str())
            });
            if alive {
                continue;
            }

            let tx = self.write_tx()?;
            tx.execute(
                "UPDATE item_review SET state = 'cancelled', note = 'reviewer exited', finished_at = ?1
                 WHERE item_id = ?2 AND state = 'pending'",
                params![now_text, item_id],
            )?;
            tx.execute(
                "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
                 VALUES (?1, ?2, 'review_aborted', 'review', 'review', ?3)",
                params![
                    item_id,
                    now_text,
                    format!(
                        "reviewer {} exited without a verdict",
                        review.reviewer_agent
                    )
                ],
            )?;
            tx.commit()?;
            aborted.push(key);
        }
        Ok(aborted)
    }

    fn review_by_id(&self, id: i64) -> Result<Option<ItemReview>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {REVIEW_COLUMNS} FROM item_review WHERE id = ?1"),
                [id],
                map_review,
            )
            .optional()?)
    }

    /// Record a finalizer agent started for an item in Review.
    ///
    /// A pending agent review owns the acceptance decision, so it must be
    /// finished or cancelled first; two finalize rounds cannot overlap.
    pub fn start_finalize(&mut self, request: NewFinalize<'_>) -> Result<ItemFinalize, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, request.board_id, request.key)?
            .ok_or_else(|| StoreError::ItemNotFound(request.key.to_string()))?;
        if item.status != Status::Review {
            return Err(StoreError::ItemNotInReview(item.status));
        }
        if item.archived_at.is_some() {
            return Err(StoreError::ItemArchived(item.key.clone()));
        }
        if pending_review(&tx, item.id)?.is_some() {
            return Err(StoreError::PendingReviewBlocksFinalize(item.key.clone()));
        }
        if pending_finalize(&tx, item.id)?.is_some() {
            return Err(StoreError::FinalizeAlreadyPending(item.key.clone()));
        }

        let now = now_rfc3339();
        tx.execute(
            "INSERT INTO item_finalize
               (item_id, agent, pane_id, workspace_id, tab_id, token, base_ref,
                head_ref, worktree_path, source_checkout, requested_at, state)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'pending')",
            params![
                item.id,
                request.agent,
                request.pane_id,
                request.workspace_id,
                request.tab_id,
                request.token,
                request.base_ref,
                request.head_ref,
                request.worktree_path,
                request.source_checkout,
                now
            ],
        )?;
        let finalize_id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, 'finalize_requested', 'review', 'review', ?3)",
            params![item.id, now, format!("finalizer {}", request.agent)],
        )?;
        tx.commit()?;

        self.finalize_by_id(finalize_id)?
            .ok_or_else(|| StoreError::FinalizeNotFound(request.key.to_string()))
    }

    /// Complete a finalize round: clear the implementation link and move the
    /// item from Review to Done in one transaction.
    pub fn finish_finalize(
        &mut self,
        board_id: i64,
        key: &str,
        token: &str,
        note: Option<&str>,
        merge_commit: Option<&str>,
    ) -> Result<FinalizeOutcome, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let finalize = pending_finalize(&tx, item.id)?
            .ok_or_else(|| StoreError::FinalizeNotFound(key.to_string()))?;
        if finalize.token != token {
            return Err(StoreError::FinalizeTokenMismatch(key.to_string()));
        }
        if item.status != Status::Review {
            return Err(StoreError::ItemNotInReview(item.status));
        }

        let now = now_rfc3339();
        let note = clean_text(note);
        let event_note = match note.as_deref() {
            Some(note) => format!("finalizer {}: {note}", finalize.agent),
            None => format!("finalizer {}", finalize.agent),
        };
        tx.execute(
            "UPDATE item_finalize
             SET state = 'completed', note = ?1, finished_at = ?2, merge_commit = ?4
             WHERE id = ?3 AND state = 'pending'",
            params![note, now, finalize.id, merge_commit],
        )?;
        clear_link(&tx, item.id)?;
        apply_transition(
            &tx,
            &item,
            Status::Done,
            None,
            EventKind::Finalized,
            Some(&event_note),
        )?;
        tx.commit()?;

        let finalize = self
            .finalize_by_id(finalize.id)?
            .ok_or_else(|| StoreError::FinalizeNotFound(key.to_string()))?;
        let item = self
            .get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        Ok(FinalizeOutcome { finalize, item })
    }

    /// Mark a finalize round failed; the item stays in Review.
    pub fn fail_finalize(
        &mut self,
        board_id: i64,
        key: &str,
        token: &str,
        note: Option<&str>,
    ) -> Result<ItemFinalize, StoreError> {
        self.end_finalize(
            board_id,
            key,
            token,
            FinalizeState::Failed,
            note,
            "finalize_failed",
        )
    }

    /// Cancel a pending finalize round; the item stays in Review.
    pub fn cancel_finalize(
        &mut self,
        board_id: i64,
        key: &str,
        note: Option<&str>,
    ) -> Result<ItemFinalize, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let finalize = pending_finalize(&tx, item.id)?
            .ok_or_else(|| StoreError::FinalizeNotFound(key.to_string()))?;
        let now = now_rfc3339();
        let note = clean_text(note);
        tx.execute(
            "UPDATE item_finalize SET state = 'cancelled', note = ?1, finished_at = ?2
             WHERE id = ?3 AND state = 'pending'",
            params![note, now, finalize.id],
        )?;
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, 'finalize_cancelled', 'review', 'review', ?3)",
            params![
                item.id,
                now,
                note.unwrap_or_else(|| "finalize cancelled".to_string())
            ],
        )?;
        tx.commit()?;

        self.finalize_by_id(finalize.id)?
            .ok_or_else(|| StoreError::FinalizeNotFound(key.to_string()))
    }

    fn end_finalize(
        &mut self,
        board_id: i64,
        key: &str,
        token: &str,
        state: FinalizeState,
        note: Option<&str>,
        event_kind: &str,
    ) -> Result<ItemFinalize, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let finalize = pending_finalize(&tx, item.id)?
            .ok_or_else(|| StoreError::FinalizeNotFound(key.to_string()))?;
        if finalize.token != token {
            return Err(StoreError::FinalizeTokenMismatch(key.to_string()));
        }

        let now = now_rfc3339();
        let note = clean_text(note);
        tx.execute(
            "UPDATE item_finalize SET state = ?1, note = ?2, finished_at = ?3
             WHERE id = ?4 AND state = 'pending'",
            params![state.as_str(), note, now, finalize.id],
        )?;
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, ?3, 'review', 'review', ?4)",
            params![item.id, now, event_kind, note],
        )?;
        tx.commit()?;

        self.finalize_by_id(finalize.id)?
            .ok_or_else(|| StoreError::FinalizeNotFound(key.to_string()))
    }

    /// Latest finalize round for an item, pending or finished.
    ///
    /// Scoped to the current Review visit while the item is in Review, like
    /// [`Store::current_review`]; older rounds remain in the history.
    pub fn current_finalize(&self, item_id: i64) -> Result<Option<ItemFinalize>, StoreError> {
        latest_finalize(&self.conn, item_id)
    }

    /// Every finalize round for an item, oldest first.
    pub fn finalizes_for_item(&self, item_id: i64) -> Result<Vec<ItemFinalize>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {FINALIZE_COLUMNS} FROM item_finalize
             WHERE item_id = ?1 ORDER BY id ASC"
        ))?;
        let rows = stmt.query_map([item_id], map_finalize)?;
        let mut finalizes = Vec::new();
        for row in rows {
            finalizes.push(row?);
        }
        Ok(finalizes)
    }

    /// Latest finalize per item for one board, keyed by item id.
    ///
    /// Scoped to the current Review visit the same way as review rounds: a
    /// finalize from an earlier visit is history, not the live state.
    pub fn current_finalizes(
        &self,
        board_id: i64,
    ) -> Result<HashMap<i64, ItemFinalize>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {FINALIZE_COLUMNS_QUALIFIED} FROM item_finalize f
             JOIN item i ON i.id = f.item_id
             WHERE i.board_id = ?1
               AND (i.status <> 'review' OR f.superseded_at IS NULL)
               AND f.id = (
                 SELECT MAX(f2.id) FROM item_finalize f2 WHERE f2.item_id = f.item_id
               )"
        ))?;
        let rows = stmt.query_map([board_id], map_finalize)?;
        let mut finalizes = HashMap::new();
        for row in rows {
            let finalize = row?;
            finalizes.insert(finalize.item_id, finalize);
        }
        Ok(finalizes)
    }

    /// Finished finalize rounds whose finalizer tab has not been closed yet.
    ///
    /// Every terminal round is returned, not just the latest one, so retries
    /// that left older tabs behind are cleaned up too. The cleanup pass nulls
    /// `tab_id` after closing so the row is not revisited.
    pub fn finalizes_with_open_tabs(&self, board_id: i64) -> Result<Vec<ItemFinalize>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {FINALIZE_COLUMNS_QUALIFIED} FROM item_finalize f
             JOIN item i ON i.id = f.item_id
             WHERE i.board_id = ?1
               AND f.state <> 'pending'
               AND f.tab_id IS NOT NULL
             ORDER BY f.id ASC"
        ))?;
        let rows = stmt.query_map([board_id], map_finalize)?;
        let mut finalizes = Vec::new();
        for row in rows {
            finalizes.push(row?);
        }
        Ok(finalizes)
    }

    /// Forget a finalizer tab after it was closed (or was already gone).
    pub fn clear_finalize_tab(&self, finalize_id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE item_finalize SET tab_id = NULL WHERE id = ?1",
            [finalize_id],
        )?;
        Ok(())
    }

    /// Cancel pending finalize rounds whose finalizer agent disappeared.
    pub fn abort_stale_finalizes(
        &mut self,
        board_id: i64,
        live: &[AgentStateUpdate],
    ) -> Result<Vec<String>, StoreError> {
        let pending: Vec<(i64, String, ItemFinalize)> = {
            let mut stmt = self.conn.prepare(&format!(
                "SELECT i.key, {FINALIZE_COLUMNS_QUALIFIED} FROM item_finalize f
                 JOIN item i ON i.id = f.item_id
                 WHERE i.board_id = ?1 AND f.state = 'pending'"
            ))?;
            let rows = stmt.query_map([board_id], |row| {
                Ok((row.get::<_, String>(0)?, map_finalize(row)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
                .into_iter()
                .map(|(key, finalize)| (finalize.item_id, key, finalize))
                .collect()
        };

        let now = Timestamp::now();
        let now_text = now_rfc3339();
        let mut aborted = Vec::new();
        for (item_id, key, finalize) in pending {
            let fresh = finalize
                .requested_at
                .parse::<Timestamp>()
                .map(|at| now.duration_since(at).as_secs() < REVIEW_SETTLE_GRACE_SECS)
                .unwrap_or(true);
            if fresh {
                continue;
            }
            let alive = live.iter().any(|update| {
                (finalize.pane_id.is_some()
                    && update.pane_id.as_deref() == finalize.pane_id.as_deref())
                    || update.agent_name.as_deref() == Some(finalize.agent.as_str())
            });
            if alive {
                continue;
            }

            let tx = self.write_tx()?;
            tx.execute(
                "UPDATE item_finalize
                 SET state = 'cancelled', note = 'finalizer exited', finished_at = ?1
                 WHERE item_id = ?2 AND state = 'pending'",
                params![now_text, item_id],
            )?;
            tx.execute(
                "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
                 VALUES (?1, ?2, 'finalize_aborted', 'review', 'review', ?3)",
                params![
                    item_id,
                    now_text,
                    format!("finalizer {} exited without finishing", finalize.agent)
                ],
            )?;
            tx.commit()?;
            aborted.push(key);
        }
        Ok(aborted)
    }

    fn finalize_by_id(&self, id: i64) -> Result<Option<ItemFinalize>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {FINALIZE_COLUMNS} FROM item_finalize WHERE id = ?1"),
                [id],
                map_finalize,
            )
            .optional()?)
    }
}

fn query_item(conn: &Connection, board_id: i64, key: &str) -> rusqlite::Result<Option<Item>> {
    conn.query_row(
        &format!("SELECT {ITEM_COLUMNS} FROM item WHERE board_id = ?1 AND key = ?2"),
        params![board_id, key],
        map_item,
    )
    .optional()
}

/// One human-initiated move inside an open transaction.
fn move_in_tx(
    tx: &rusqlite::Transaction<'_>,
    board_id: i64,
    key: &str,
    to: Status,
) -> Result<(), StoreError> {
    let item =
        query_item(tx, board_id, key)?.ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
    ensure_transition(item.status, to)?;

    let blocked_by = (to == Status::Blocked).then_some(BlockedBy::Human);
    apply_transition(tx, &item, to, blocked_by, EventKind::Moved, None)?;
    // A link belongs to the current run. Leaving the active flow (or
    // reopening an accepted item) must drop it, otherwise the next start is
    // rejected as "already linked" for a workspace that is long gone.
    if clears_link_on_move(item.status, to) {
        clear_link(tx, item.id)?;
        return Ok(());
    }

    // Sending linked work back to In Progress is a rework request: the agent
    // has not picked it up yet, so its stale idle/done must not bounce the
    // item straight back to Review.
    let link_present = item.workspace_id.is_some()
        || item.pane_id.is_some()
        || item.tab_id.is_some()
        || item.agent_name.is_some();
    if to == Status::InProgress && link_present {
        tx.execute(
            "UPDATE item SET awaiting_agent_work = 1 WHERE id = ?1",
            params![item.id],
        )?;
    }
    Ok(())
}

fn apply_transition(
    tx: &rusqlite::Transaction<'_>,
    item: &Item,
    to: Status,
    blocked_by: Option<BlockedBy>,
    event_kind: EventKind,
    note: Option<&str>,
) -> Result<(), StoreError> {
    let event_kind = event_kind.as_str();
    let now = now_rfc3339();
    let blocked_by = blocked_by.map(BlockedBy::as_str);
    let completed_at = (to == Status::Done).then(|| now.clone());

    tx.execute(
        "UPDATE item
         SET status = ?1, blocked_by = ?2, completed_at = ?3, updated_at = ?4,
             awaiting_agent_work = 0
         WHERE id = ?5",
        params![to.as_str(), blocked_by, completed_at, now, item.id],
    )?;
    tx.execute(
        "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            item.id,
            now,
            event_kind,
            item.status.as_str(),
            to.as_str(),
            note
        ],
    )?;

    if is_terminal(item.status) && !is_terminal(to) {
        rehome_from_closed_sprint(tx, item, to, &now)?;
    }

    // Any transition out of Review (human accept, changes requested, block,
    // cancel) ends the visit's review and finalize rounds.
    if item.status == Status::Review && to != Status::Review {
        end_review_visit(tx, item.id, &now, "closed by item move")?;
    }

    Ok(())
}

/// End the item's Review visit: cancel pending review/finalize rounds and
/// mark every round of the visit superseded.
///
/// A review or finalize belongs to the Review column, so any path that takes
/// an item out of Review (a move, a sprint close carryover) must call this.
/// Rounds are stamped superseded because the item may come back to Review
/// after rework, and only rounds requested during *that* later visit may
/// surface as the active verdict (see `latest_review`).
fn end_review_visit(
    tx: &rusqlite::Transaction<'_>,
    item_id: i64,
    now: &str,
    note: &str,
) -> Result<(), StoreError> {
    for table in ["item_review", "item_finalize"] {
        tx.execute(
            &format!(
                "UPDATE {table}
                 SET state = 'cancelled', finished_at = ?1, note = COALESCE(note, ?3)
                 WHERE item_id = ?2 AND state = 'pending'"
            ),
            params![now, item_id, note],
        )?;
        tx.execute(
            &format!(
                "UPDATE {table} SET superseded_at = ?1
                 WHERE item_id = ?2 AND superseded_at IS NULL"
            ),
            params![now, item_id],
        )?;
    }
    Ok(())
}

fn pending_review(conn: &Connection, item_id: i64) -> Result<Option<ItemReview>, StoreError> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {REVIEW_COLUMNS} FROM item_review
                 WHERE item_id = ?1 AND state = 'pending'"
            ),
            [item_id],
            map_review,
        )
        .optional()?)
}

/// Latest round that still describes the item's current state.
///
/// While the item is in Review, only rounds requested during the current visit
/// count: leaving Review stamps `superseded_at` on the previous visit's
/// rounds, so an old verdict cannot reappear before a new round starts.
/// Outside Review the latest round is returned as context, so the details
/// panel can keep showing the verdict that sent the item here.
fn latest_review(conn: &Connection, item_id: i64) -> Result<Option<ItemReview>, StoreError> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {REVIEW_COLUMNS} FROM item_review
                 WHERE item_id = ?1
                   AND ((SELECT status FROM item WHERE id = ?1) <> 'review'
                        OR superseded_at IS NULL)
                 ORDER BY id DESC LIMIT 1"
            ),
            [item_id],
            map_review,
        )
        .optional()?)
}

fn map_review(row: &Row<'_>) -> rusqlite::Result<ItemReview> {
    let state: String = row.get("state")?;
    Ok(ItemReview {
        id: row.get("id")?,
        item_id: row.get("item_id")?,
        reviewer_agent: row.get("reviewer_agent")?,
        reviewer_pane: row.get("reviewer_pane")?,
        reviewer_workspace: row.get("reviewer_workspace")?,
        reviewer_tab: row.get("reviewer_tab")?,
        token: row.get("token")?,
        base_ref: row.get("base_ref")?,
        head_ref: row.get("head_ref")?,
        requested_at: row.get("requested_at")?,
        state: ReviewState::parse(&state).unwrap_or(ReviewState::Cancelled),
        note: row.get("note")?,
        finished_at: row.get("finished_at")?,
        dod: row
            .get::<_, Option<String>>("dod_json")?
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default(),
    })
}

/// `map_review` reads columns by name; the qualified form has the same names,
/// so the join in `abort_stale_reviews` can reuse it.
fn map_review_qualified(row: &Row<'_>) -> rusqlite::Result<ItemReview> {
    map_review(row)
}

fn pending_finalize(conn: &Connection, item_id: i64) -> Result<Option<ItemFinalize>, StoreError> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {FINALIZE_COLUMNS} FROM item_finalize
                 WHERE item_id = ?1 AND state = 'pending'"
            ),
            [item_id],
            map_finalize,
        )
        .optional()?)
}

fn latest_finalize(conn: &Connection, item_id: i64) -> Result<Option<ItemFinalize>, StoreError> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {FINALIZE_COLUMNS} FROM item_finalize
                 WHERE item_id = ?1
                   AND ((SELECT status FROM item WHERE id = ?1) <> 'review'
                        OR superseded_at IS NULL)
                 ORDER BY id DESC LIMIT 1"
            ),
            [item_id],
            map_finalize,
        )
        .optional()?)
}

fn map_finalize(row: &Row<'_>) -> rusqlite::Result<ItemFinalize> {
    let state: String = row.get("state")?;
    Ok(ItemFinalize {
        id: row.get("id")?,
        item_id: row.get("item_id")?,
        agent: row.get("agent")?,
        pane_id: row.get("pane_id")?,
        workspace_id: row.get("workspace_id")?,
        tab_id: row.get("tab_id")?,
        token: row.get("token")?,
        base_ref: row.get("base_ref")?,
        head_ref: row.get("head_ref")?,
        worktree_path: row.get("worktree_path")?,
        source_checkout: row.get("source_checkout")?,
        requested_at: row.get("requested_at")?,
        state: FinalizeState::parse(&state).unwrap_or(FinalizeState::Cancelled),
        note: row.get("note")?,
        finished_at: row.get("finished_at")?,
        merge_commit: row.get("merge_commit")?,
    })
}

fn find_agent_update<'a>(
    item: &Item,
    updates: &'a [AgentStateUpdate],
) -> Option<&'a AgentStateUpdate> {
    if let Some(pane_id) = item.pane_id.as_deref()
        && let Some(update) = updates
            .iter()
            .find(|update| update.pane_id.as_deref() == Some(pane_id))
    {
        return Some(update);
    }

    if let Some(name) = item.agent_name.as_deref()
        && let Some(update) = updates
            .iter()
            .find(|update| update.agent_name.as_deref() == Some(name))
    {
        return Some(update);
    }

    None
}

/// How long a freshly started/linked run is protected from the agent's
/// initial `idle` state. Covers the window between `agent prompt` returning
/// and the agent actually transitioning to `working`.
const AGENT_SETTLE_GRACE_SECS: i64 = 20;

/// True while the link is younger than the settle grace. An unreadable
/// timestamp counts as fresh so we never make a transition we cannot justify.
fn link_is_fresh(item: &Item, now: Timestamp) -> bool {
    let Ok(updated_at) = item.updated_at.parse::<Timestamp>() else {
        return true;
    };
    let age = now.duration_since(updated_at);
    age < jiff::SignedDuration::from_secs(AGENT_SETTLE_GRACE_SECS)
}

/// The item is in a state where an agent is (or should be) actively working.
/// Blocked-by-human items are excluded: a human owns their next transition.
fn is_active_work(item: &Item) -> bool {
    item.status == Status::InProgress
        || (item.status == Status::Blocked && item.blocked_by != Some(BlockedBy::Human))
}

/// Moving back into the queue or cancelling ends a run. Reopening an accepted
/// item also starts a new run, so the old agent link is meaningless.
fn clears_link_on_move(from: Status, to: Status) -> bool {
    // Done is a terminal accept: the implementation tab/agent belongs to the
    // Review run that just ended, so the link must not outlive it.
    matches!(
        to,
        Status::Backlog | Status::Ready | Status::Done | Status::Cancelled
    ) || (from == Status::Done && to == Status::InProgress)
}

fn is_terminal(status: Status) -> bool {
    matches!(status, Status::Done | Status::Cancelled)
}

/// Name of the item's sprint when that sprint has already closed.
fn closed_sprint_name(conn: &Connection, item: &Item) -> Result<Option<String>, StoreError> {
    let Some(sprint_id) = item.sprint_id else {
        return Ok(None);
    };
    Ok(conn
        .query_row(
            "SELECT name FROM sprint WHERE id = ?1 AND state IN ('closed', 'cancelled')",
            [sprint_id],
            |row| row.get(0),
        )
        .optional()?)
}

/// Re-plan work that leaves Done/Cancelled after its sprint closed.
///
/// A closed sprint only holds finished or dropped work: `close_sprint` sends
/// everything else back to the backlog. Reopening or restoring an item there
/// would otherwise leave it in flight inside a sprint nobody looks at again,
/// so it joins the active sprint (when it is back in the flow) or the product
/// backlog instead. The closed sprint keeps the velocity it recorded.
fn rehome_from_closed_sprint(
    tx: &rusqlite::Transaction<'_>,
    item: &Item,
    to: Status,
    now: &str,
) -> Result<(), StoreError> {
    let Some(closed) = closed_sprint_name(tx, item)? else {
        return Ok(());
    };
    let active: Option<(i64, String)> = if to == Status::Backlog {
        None
    } else {
        tx.query_row(
            "SELECT id, name FROM sprint
             WHERE board_id = ?1 AND state = 'active'
             ORDER BY id DESC LIMIT 1",
            [item.board_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
    };
    let note = match &active {
        Some((_, name)) => format!("added to sprint {name} (reopened from closed sprint {closed})"),
        None => format!("returned to backlog (reopened from closed sprint {closed})"),
    };
    tx.execute(
        "UPDATE item SET sprint_id = ?1 WHERE id = ?2",
        params![active.as_ref().map(|(id, _)| *id), item.id],
    )?;
    tx.execute(
        "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, 'planned', ?3)",
        params![item.id, now, note],
    )?;
    if let Some((id, name)) = &active {
        record_scope_event(tx, item.id, EventKind::AddedToSprint, *id, name, now)?;
    }
    Ok(())
}

fn clear_link(tx: &rusqlite::Transaction<'_>, item_id: i64) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE item
         SET workspace_id = NULL, pane_id = NULL, tab_id = NULL, agent_name = NULL,
             awaiting_agent_work = 0
         WHERE id = ?1",
        params![item_id],
    )?;
    Ok(())
}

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

fn map_board(row: &Row<'_>) -> rusqlite::Result<Board> {
    Ok(Board {
        id: row.get("id")?,
        slug: row.get("slug")?,
        name: row.get("name")?,
        repo_root: row.get("repo_root")?,
        workspace_id: row.get("workspace_id")?,
        created_at: row.get("created_at")?,
        archived_at: row.get("archived_at")?,
    })
}

fn map_item(row: &Row<'_>) -> rusqlite::Result<Item> {
    let kind: String = row.get("kind")?;
    let status: String = row.get("status")?;
    let labels = row
        .get::<_, Option<String>>("labels")?
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    let blocked_by = row
        .get::<_, Option<String>>("blocked_by")?
        .and_then(|value| BlockedBy::parse(&value));

    Ok(Item {
        id: row.get("id")?,
        board_id: row.get("board_id")?,
        key: row.get("key")?,
        kind: ItemKind::from_str(&kind).unwrap_or_default(),
        title: row.get("title")?,
        description: row.get("description")?,
        acceptance: row.get("acceptance")?,
        status: Status::from_str(&status).unwrap_or(Status::Backlog),
        priority: row.get::<_, i64>("priority")? as u8,
        points: row.get::<_, Option<i64>>("points")?.map(|p| p as u32),
        sprint_id: row.get("sprint_id")?,
        workspace_id: row.get("workspace_id")?,
        pane_id: row.get("pane_id")?,
        tab_id: row.get("tab_id")?,
        agent_name: row.get("agent_name")?,
        blocked_by,
        labels,
        external_ref: row.get("external_ref")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        completed_at: row.get("completed_at")?,
        archived_at: row.get("archived_at")?,
        rank: row.get("rank")?,
        parent_id: row.get("parent_id")?,
        due_on: row.get("due_on")?,
        estimate_minutes: row
            .get::<_, Option<i64>>("estimate_minutes")?
            .map(|minutes| minutes.max(0) as u32),
        spent_minutes: row
            .get::<_, Option<i64>>("spent_minutes")?
            .map(|minutes| minutes.max(0) as u32),
        awaiting_agent_work: row.get::<_, i64>("awaiting_agent_work")? != 0,
        goal_item: row.get::<_, i64>("goal_item")? != 0,
    })
}

fn map_sprint(row: &Row<'_>) -> rusqlite::Result<Sprint> {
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
    })
}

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

fn insert_plan_items(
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
                due_on, estimate_minutes, spent_minutes, goal_item)
             VALUES
               (?1, ?2, ?3, ?4, ?5, ?6, 'backlog', ?7, ?8,
                ?9, ?10, ?11, ?12, ?13, NULL, ?14,
                ?15, ?16, ?16, NULL, ?17, ?18, ?19, ?20)",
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
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, 'created', NULL, 'backlog', ?3)",
            params![id, now, new.title.trim()],
        )?;
        if let (Some(sprint_id), Some(name)) = (sprint_id, &sprint_name) {
            record_scope_event(tx, id, EventKind::AddedToSprint, sprint_id, name, now)?;
        }
        keys.push(key);
    }

    Ok(keys)
}

fn assign_reused_items(
    tx: &rusqlite::Transaction<'_>,
    board_id: i64,
    sprint_id: i64,
    sprint_name: &str,
    reuse_keys: &[String],
    now: &str,
) -> Result<(), StoreError> {
    for key in reuse_keys {
        let key = key.trim();
        if key.is_empty() {
            return Err(StoreError::ItemNotFound(key.to_string()));
        }
        let item = query_item(tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if matches!(item.status, Status::Done | Status::Cancelled) {
            return Err(StoreError::ItemNotPlannable(item.status));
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

/// True when making `parent_id` the parent of `item_id` would close a cycle,
/// i.e. walking up from the prospective parent reaches the item.
fn parent_would_cycle(
    tx: &rusqlite::Transaction<'_>,
    board_id: i64,
    item_id: i64,
    parent_id: i64,
) -> Result<bool, StoreError> {
    let mut current = Some(parent_id);
    let mut seen = HashSet::new();
    while let Some(id) = current {
        if id == item_id || !seen.insert(id) {
            return Ok(true);
        }
        current = tx
            .query_row(
                "SELECT parent_id FROM item WHERE board_id = ?1 AND id = ?2",
                params![board_id, id],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten();
    }
    Ok(false)
}

/// True when adding `blocker -> blocked` would close a cycle, i.e. a path
/// from `blocked` back to `blocker` already exists.
fn dependency_would_cycle(
    tx: &rusqlite::Transaction<'_>,
    board_id: i64,
    blocker_id: i64,
    blocked_id: i64,
) -> Result<bool, StoreError> {
    let mut stmt = tx.prepare(
        "SELECT dep.blocker_id, dep.blocked_id
         FROM item_dependency dep
         JOIN item blocker ON blocker.id = dep.blocker_id
         WHERE blocker.board_id = ?1",
    )?;
    let rows = stmt.query_map([board_id], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
    })?;

    let mut adjacency: HashMap<i64, Vec<i64>> = HashMap::new();
    for row in rows {
        let (blocker, blocked) = row?;
        adjacency.entry(blocker).or_default().push(blocked);
    }

    let mut stack = vec![blocked_id];
    let mut seen = HashSet::new();
    while let Some(node) = stack.pop() {
        if node == blocker_id {
            return Ok(true);
        }
        if !seen.insert(node) {
            continue;
        }
        if let Some(next) = adjacency.get(&node) {
            stack.extend(next);
        }
    }
    Ok(false)
}

fn parse_rfc3339(value: &str) -> Option<Timestamp> {
    value.parse::<Timestamp>().ok()
}

fn validate_due_on(value: Option<&str>) -> Result<Option<String>, StoreError> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    value
        .parse::<Date>()
        .map_err(|_| StoreError::InvalidDueDate(value.to_string()))?;
    Ok(Some(value.to_string()))
}

fn validated_sprint_name(name: &str) -> Result<&str, StoreError> {
    let name = name.trim();
    if name.is_empty() {
        Err(StoreError::EmptySprintName)
    } else {
        Ok(name)
    }
}

fn now_rfc3339() -> String {
    Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn clean_text(text: Option<&str>) -> Option<String> {
    text.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_string())
}

#[derive(Debug, Clone)]
pub struct ItemEdit {
    pub title: String,
    pub kind: ItemKind,
    pub priority: u8,
    pub points: Option<u32>,
    pub description: Option<String>,
    pub acceptance: Option<String>,
    pub labels: Vec<String>,
    pub external_ref: Option<String>,
    /// `None` keeps the current value; `Some(None)` clears it.
    pub due_on: Option<Option<String>>,
    pub estimate_minutes: Option<Option<u32>>,
    pub spent_minutes: Option<Option<u32>>,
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

#[derive(Debug, Clone)]
pub struct AgentStateUpdate {
    pub pane_id: Option<String>,
    pub agent_name: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentSyncChange {
    pub key: String,
    pub from: Status,
    pub to: Status,
    pub agent_status: String,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ItemFilter {
    pub status: Option<Status>,
    pub sprint: SprintFilter,
    /// Include soft-archived items (normally hidden).
    pub include_archived: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub enum SprintFilter {
    #[default]
    All,
    Current,
    Backlog,
}

#[derive(Debug, Clone, Serialize)]
pub struct SprintCloseSummary {
    pub sprint: Sprint,
    pub done_points: u32,
    pub done_count: u32,
    pub carryover_count: u32,
    /// Archived unfinished items left untouched in the closed sprint.
    pub archived_count: u32,
    pub archived_points: u32,
    /// Points that joined the sprint after its first day.
    pub scope_added_points: u32,
    /// Points that left the sprint (back to the backlog) after its first day.
    pub scope_removed_points: u32,
    pub carryover_keys: Vec<String>,
    /// Items returned to the backlog, captured before their links were
    /// cleared. Used by callers to close managed tabs and clear badges.
    /// Not part of the `sprint close --json` contract.
    #[serde(skip)]
    pub carryover: Vec<Item>,
}

enum SprintEnd<'a> {
    Close {
        goal_met: Option<GoalOutcome>,
        goal_note: Option<&'a str>,
    },
    Cancel {
        reason: &'a str,
    },
}

/// Points added to and removed from `sprint` after its first day, from the
/// `added_to_sprint` / `removed_from_sprint` events (matched by sprint id).
///
/// Additions count items still in the sprint (not cancelled); removals count
/// items that left and did not come back. Work added on the first day is
/// part of Sprint Planning, not a scope change.
fn scope_changes(conn: &Connection, sprint: &Sprint) -> Result<(i64, i64), StoreError> {
    let added: i64 = conn.query_row(
        "SELECT COALESCE(SUM(i.points), 0) FROM item i
         WHERE i.sprint_id = ?1 AND i.status != 'cancelled'
           AND EXISTS (
             SELECT 1 FROM item_event e
             WHERE e.item_id = i.id AND e.kind = 'added_to_sprint'
               AND json_extract(e.payload_json, '$.sprint_id') = ?1
               AND substr(e.at, 1, 10) > ?2
           )",
        params![sprint.id, sprint.starts_on],
        |row| row.get(0),
    )?;
    let removed: i64 = conn.query_row(
        "SELECT COALESCE(SUM(i.points), 0) FROM item i
         WHERE (i.sprint_id IS NULL OR i.sprint_id != ?1)
           AND EXISTS (
             SELECT 1 FROM item_event e
             WHERE e.item_id = i.id AND e.kind = 'removed_from_sprint'
               AND json_extract(e.payload_json, '$.sprint_id') = ?1
               AND substr(e.at, 1, 10) > ?2
           )",
        params![sprint.id, sprint.starts_on],
        |row| row.get(0),
    )?;
    Ok((added, removed))
}

/// Record that an item joined or left a sprint. The sprint id lives in the
/// payload so scope accounting survives a sprint rename.
fn record_scope_event(
    tx: &rusqlite::Transaction<'_>,
    item_id: i64,
    kind: EventKind,
    sprint_id: i64,
    sprint_name: &str,
    now: &str,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO item_event (item_id, at, kind, note, payload_json)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            item_id,
            now,
            kind.as_str(),
            sprint_name,
            serde_json::json!({ "sprint_id": sprint_id }).to_string()
        ],
    )?;
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("domain error: {0}")]
    Domain(#[from] DomainError),

    #[error("transition error: {0}")]
    Transition(#[from] TransitionError),

    #[error("board not found: {0}")]
    BoardNotFound(String),

    #[error(
        "the board already has an active Product Goal ({0}); mark it achieved or abandoned first"
    )]
    ActiveProductGoalExists(String),

    #[error("the board has no active Product Goal")]
    NoActiveProductGoal,

    #[error("a cancelled sprint needs a reason (--reason)")]
    CancelReasonRequired,

    #[error("board slug already exists: {0}")]
    BoardSlugExists(String),

    #[error("backup version {0} is not supported (expected 1)")]
    UnsupportedBackupVersion(u32),

    #[error("backup contains no items")]
    EmptyBackup,

    #[error("duplicate item key in backup: {0}")]
    DuplicateItemKey(String),

    #[error("item {key} references sprint id {sprint_id} that is not in the backup")]
    UnknownSprintReference { key: String, sprint_id: i64 },

    #[error("backup events reference an unknown item key: {0}")]
    UnknownEventItem(String),

    #[error("backup has more than one active sprint")]
    MultipleActiveSprints,

    #[error("backup has duplicate sprint id: {0}")]
    DuplicateSprintId(i64),

    #[error("board name must not be empty")]
    EmptyBoardName,

    #[error("item not found: {0}")]
    ItemNotFound(String),

    #[error("item must be Ready before starting (currently {0})")]
    ItemNotReady(Status),

    #[error("item must be in Review before reviewing (currently {0})")]
    ItemNotInReview(Status),

    #[error("item {0} has a pending finalize; finish or cancel it before starting a review")]
    PendingFinalizeBlocksReview(String),

    #[error("item {0} already has a pending review")]
    ReviewAlreadyPending(String),

    #[error("item {0} has no pending review")]
    ReviewNotFound(String),

    #[error("review token for {0} does not match the reviewer's token")]
    ReviewTokenMismatch(String),

    #[error("item {0} cannot be reviewed by its own implementing agent")]
    ReviewSelfAgent(String),

    #[error("item {0} has a pending agent review; finish or cancel it before finalizing")]
    PendingReviewBlocksFinalize(String),

    #[error("item {0} already has a pending finalize")]
    FinalizeAlreadyPending(String),

    #[error("item {0} has no pending finalize")]
    FinalizeNotFound(String),

    #[error("finalize token for {0} does not match the finalizer's token")]
    FinalizeTokenMismatch(String),

    #[error("item must be Blocked before unblocking (currently {0})")]
    ItemNotBlocked(Status),

    #[error("cannot move a {0} item between sprints and backlog")]
    ItemNotPlannable(Status),

    #[error("no items to move")]
    NoItemsToMove,

    #[error("cannot rank {1} relative to {0}: different status or priority")]
    RankMismatch(String, String),

    #[error("rank anchor not found in the same list: {0}")]
    RankAnchorMissing(String),

    #[error("item {0} cannot be its own parent")]
    ParentSelf(String),

    #[error("parenting {0} under {1} would create a cycle")]
    ParentCycle(String, String),

    #[error("backup item {key} references parent id {parent_id} that is not in the backup")]
    UnknownParentReference { key: String, parent_id: i64 },

    #[error("backup item hierarchy contains a cycle at {0}")]
    BackupParentCycle(String),

    #[error("due date must be YYYY-MM-DD: {0}")]
    InvalidDueDate(String),

    #[error("source and target boards are the same")]
    SameBoardTransfer,

    #[error("target board {0} is archived; unarchive it first")]
    BoardArchived(String),

    #[error("item {0} is archived; unarchive it first")]
    ItemArchived(String),

    #[error("item {0} cannot depend on itself")]
    DependencySelf(String),

    #[error("dependency would create a cycle: {0} already depends on {1}")]
    DependencyCycle(String, String),

    #[error("{0} is not blocked by {1}")]
    DependencyNotFound(String, String),

    #[error("backup dependency references an unknown item: {0}")]
    UnknownDependencyItem(String),

    #[error("duplicate dependency in backup: {0} -> {1}")]
    DuplicateDependency(String, String),

    #[error("no active sprint on board {0}")]
    NoActiveSprint(i64),

    #[error("an active sprint already exists: {0}")]
    ActiveSprintExists(String),

    #[error("sprint length must be 1..={max} days (a Scrum sprint lasts one month or less), got {0}", max = MAX_SPRINT_DAYS)]
    InvalidSprintDays(u32),

    #[error("invalid dates on sprint {0}")]
    InvalidSprintDates(String),

    #[error("sprint not found: {0}")]
    SprintNotFound(String),

    #[error("sprint {0} is closed and cannot be edited")]
    SprintClosed(String),

    #[error("sprint {0} is {1}, not planned")]
    SprintNotPlanned(String, SprintState),

    #[error("a sprint named {0} already exists")]
    SprintNameExists(String),

    #[error("sprint name must not be empty")]
    EmptySprintName,

    #[error("a sprint plan must contain at least one item")]
    EmptySprintPlan,
}

/// The status an item had at the end of `day`, replayed from its events.
fn status_on(events: &[(String, Option<Status>, Status)], current: Status, day: &str) -> Status {
    let mut latest = None;
    for (at, _, to) in events {
        if day_of(at) > day {
            break;
        }
        latest = Some(*to);
    }
    latest
        .or_else(|| events.first().and_then(|(_, from, _)| *from))
        .unwrap_or(current)
}

/// The `YYYY-MM-DD` prefix of an RFC 3339 timestamp.
fn day_of(stamp: &str) -> &str {
    stamp.get(..10).unwrap_or(stamp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_event_kind_literal_in_store_sql_is_known() {
        // Event inserts that spell the kind inside the SQL text must use a
        // kind `EventKind` knows, so reports and the UI can rely on it.
        let source = include_str!("sqlite.rs");
        let mut checked = 0;
        for (index, _) in source.match_indices("INSERT INTO item_event") {
            let statement = &source[index
                ..source[index..]
                    .find(';')
                    .map_or(source.len(), |end| index + end)];
            let Some(values) = statement.find("VALUES") else {
                continue;
            };
            let values = &statement[values..];
            // The kind is the third value: (?1, ?2, '<kind>', ...).
            let mut parts = values.splitn(4, ',');
            let (_, _, third) = (parts.next(), parts.next(), parts.next());
            if let Some(kind) = third
                .map(str::trim)
                .and_then(|value| value.strip_prefix('\''))
            {
                let kind = &kind[..kind.find('\'').unwrap_or(kind.len())];
                assert!(
                    EventKind::parse(kind).is_some(),
                    "unknown event kind literal `{kind}` in store SQL"
                );
                checked += 1;
            }
        }
        assert!(
            checked >= 10,
            "expected to check the SQL event kinds, saw {checked}"
        );
    }

    fn store() -> Store {
        Store::open_in_memory().expect("in-memory store")
    }

    #[test]
    fn migrates_v1_databases_to_shared_workspace_columns() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("v1.db");
        {
            let conn = Connection::open(&path).expect("open v1");
            conn.execute_batch(
                r#"
                CREATE TABLE board (
                  id INTEGER PRIMARY KEY,
                  slug TEXT NOT NULL UNIQUE,
                  name TEXT NOT NULL,
                  repo_root TEXT,
                  created_at TEXT NOT NULL,
                  archived_at TEXT
                );
                CREATE TABLE item (
                  id INTEGER PRIMARY KEY,
                  board_id INTEGER NOT NULL REFERENCES board(id),
                  key TEXT NOT NULL,
                  kind TEXT NOT NULL,
                  title TEXT NOT NULL,
                  description TEXT,
                  acceptance TEXT,
                  status TEXT NOT NULL,
                  priority INTEGER NOT NULL DEFAULT 3,
                  points INTEGER,
                  sprint_id INTEGER,
                  workspace_id TEXT,
                  pane_id TEXT,
                  agent_name TEXT,
                  blocked_by TEXT,
                  labels TEXT,
                  external_ref TEXT,
                  created_at TEXT NOT NULL,
                  updated_at TEXT NOT NULL,
                  completed_at TEXT,
                  UNIQUE(board_id, key)
                );
                CREATE TABLE item_event (
                  id INTEGER PRIMARY KEY,
                  item_id INTEGER NOT NULL REFERENCES item(id),
                  at TEXT NOT NULL,
                  kind TEXT NOT NULL,
                  from_status TEXT,
                  to_status TEXT,
                  note TEXT,
                  payload_json TEXT
                );
                CREATE TABLE sprint (
                  id INTEGER PRIMARY KEY,
                  board_id INTEGER NOT NULL REFERENCES board(id),
                  name TEXT NOT NULL,
                  goal TEXT,
                  starts_on TEXT NOT NULL,
                  ends_on TEXT NOT NULL,
                  state TEXT NOT NULL,
                  velocity_points INTEGER,
                  created_at TEXT NOT NULL,
                  closed_at TEXT
                );
                INSERT INTO board (slug, name, created_at)
                  VALUES ('demo', 'Demo', '2026-12-10T00:00:00Z');
                INSERT INTO item (board_id, key, kind, title, status, created_at, updated_at)
                  VALUES (1, 'S-1', 'task', 'old item', 'ready',
                          '2026-12-10T00:00:00Z', '2026-12-10T00:00:00Z');
                PRAGMA user_version = 1;
                "#,
            )
            .expect("v1 schema");
        }

        let mut store = Store::open(&path).expect("migrate v1 to v3");
        let board = store.board_by_id(1).expect("board").expect("board row");
        assert_eq!(board.workspace_id, None);
        let item = store.get_item(1, "S-1").expect("item").expect("item row");
        assert_eq!(item.tab_id, None);
        assert!(
            !item.awaiting_agent_work,
            "migrated items must default awaiting_agent_work to 0"
        );
        assert!(store.claim_board_workspace(1, "w9").expect("claim"));
        assert!(!store.claim_board_workspace(1, "w10").expect("second claim"));

        let conn = Connection::open(&path).expect("open migrated");
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("user_version");
        assert_eq!(version, migrations::SCHEMA_VERSION);
    }

    #[test]
    fn migrates_v2_databases_to_v3() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("v2.db");
        {
            let conn = Connection::open(&path).expect("open v2");
            conn.execute_batch(
                r#"
                CREATE TABLE board (
                  id INTEGER PRIMARY KEY,
                  slug TEXT NOT NULL UNIQUE,
                  name TEXT NOT NULL,
                  repo_root TEXT,
                  created_at TEXT NOT NULL,
                  archived_at TEXT
                );
                CREATE TABLE item (
                  id INTEGER PRIMARY KEY,
                  board_id INTEGER NOT NULL REFERENCES board(id),
                  key TEXT NOT NULL,
                  kind TEXT NOT NULL,
                  title TEXT NOT NULL,
                  description TEXT,
                  acceptance TEXT,
                  status TEXT NOT NULL,
                  priority INTEGER NOT NULL DEFAULT 3,
                  points INTEGER,
                  sprint_id INTEGER,
                  workspace_id TEXT,
                  pane_id TEXT,
                  agent_name TEXT,
                  blocked_by TEXT,
                  labels TEXT,
                  external_ref TEXT,
                  created_at TEXT NOT NULL,
                  updated_at TEXT NOT NULL,
                  completed_at TEXT,
                  UNIQUE(board_id, key)
                );
                CREATE TABLE item_event (
                  id INTEGER PRIMARY KEY,
                  item_id INTEGER NOT NULL REFERENCES item(id),
                  at TEXT NOT NULL,
                  kind TEXT NOT NULL,
                  from_status TEXT,
                  to_status TEXT,
                  note TEXT,
                  payload_json TEXT
                );
                ALTER TABLE board ADD COLUMN workspace_id TEXT;
                ALTER TABLE item ADD COLUMN tab_id TEXT;
                CREATE TABLE sprint (
                  id INTEGER PRIMARY KEY,
                  board_id INTEGER NOT NULL REFERENCES board(id),
                  name TEXT NOT NULL,
                  goal TEXT,
                  starts_on TEXT NOT NULL,
                  ends_on TEXT NOT NULL,
                  state TEXT NOT NULL,
                  velocity_points INTEGER,
                  created_at TEXT NOT NULL,
                  closed_at TEXT
                );
                INSERT INTO board (slug, name, created_at)
                  VALUES ('demo', 'Demo', '2026-12-10T00:00:00Z');
                INSERT INTO item (board_id, key, kind, title, status, created_at, updated_at)
                  VALUES (1, 'S-1', 'task', 'old item', 'ready',
                          '2026-12-10T00:00:00Z', '2026-12-10T00:00:00Z');
                PRAGMA user_version = 2;
                "#,
            )
            .expect("v2 schema");
        }

        let store = Store::open(&path).expect("migrate v2 to v3");
        let item = store.get_item(1, "S-1").expect("item").expect("item row");
        assert!(
            !item.awaiting_agent_work,
            "migrated items must default awaiting_agent_work to 0"
        );

        let conn = Connection::open(&path).expect("open migrated");
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("user_version");
        assert_eq!(version, migrations::SCHEMA_VERSION);
    }

    fn board(store: &mut Store) -> Board {
        store
            .get_or_create_board("demo", "Demo", None)
            .expect("board")
    }

    fn new_item(title: &str, points: Option<u32>) -> NewItem {
        NewItem {
            kind: ItemKind::Task,
            title: title.to_string(),
            description: None,
            acceptance: None,
            priority: 3,
            points,
            labels: vec!["test".to_string()],
            external_ref: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            goal_item: false,
        }
    }

    #[test]
    fn creates_items_with_sequential_keys() {
        let mut store = store();
        let board = board(&mut store);

        let first = store
            .create_item(board.id, &new_item("first", Some(3)), None)
            .expect("first");
        let second = store
            .create_item(board.id, &new_item("second", Some(5)), None)
            .expect("second");

        assert_eq!(first.key, "S-1");
        assert_eq!(second.key, "S-2");
        assert_eq!(first.status, Status::Backlog);
        assert_eq!(first.labels, vec!["test".to_string()]);
    }

    #[test]
    fn enforces_state_machine() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("story", Some(3)), None)
            .expect("item");

        assert!(matches!(
            store.move_item(board.id, &item.key, Status::InProgress),
            Err(StoreError::Transition(_))
        ));

        let item = store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        let item = store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("in progress");
        let item = store
            .move_item(board.id, &item.key, Status::Blocked)
            .expect("blocked");
        assert_eq!(item.blocked_by, Some(BlockedBy::Human));

        let item = store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("unblocked");
        assert_eq!(item.blocked_by, None);

        let item = store
            .move_item(board.id, &item.key, Status::Review)
            .expect("review");
        let item = store
            .move_item(board.id, &item.key, Status::Done)
            .expect("done");
        assert_eq!(item.status, Status::Done);
        assert!(item.completed_at.is_some());
    }

    #[test]
    fn closes_sprint_and_returns_unfinished_items_to_backlog() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 14, Some("ship it"))
            .expect("sprint");

        let done = store
            .create_item(board.id, &new_item("done", Some(3)), Some(sprint.id))
            .expect("done item");
        let carried = store
            .create_item(board.id, &new_item("carried", Some(5)), Some(sprint.id))
            .expect("carried item");

        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            store
                .move_item(board.id, &done.key, status)
                .expect("move done item");
        }

        let summary = store.close_sprint(board.id).expect("close sprint");
        assert_eq!(summary.done_points, 3);
        assert_eq!(summary.done_count, 1);
        assert_eq!(summary.carryover_count, 1);
        assert_eq!(summary.carryover_keys, vec![carried.key.clone()]);
        assert_eq!(summary.sprint.state, SprintState::Closed);

        let carried = store
            .get_item(board.id, &carried.key)
            .expect("get carried")
            .expect("carried exists");
        assert_eq!(carried.status, Status::Backlog);
        assert_eq!(carried.sprint_id, None);

        let done = store
            .get_item(board.id, &done.key)
            .expect("get done")
            .expect("done exists");
        assert_eq!(done.status, Status::Done);
        assert_eq!(done.sprint_id, Some(sprint.id));

        let last = store
            .last_closed_sprint(board.id)
            .expect("last closed sprint")
            .expect("exists");
        assert_eq!(last.id, sprint.id);
        assert_eq!(last.velocity_points, Some(3));
    }

    #[test]
    fn close_sprint_leaves_archived_items_in_place() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 14, Some("ship it"))
            .expect("sprint");

        let done = store
            .create_item(board.id, &new_item("done", Some(3)), Some(sprint.id))
            .expect("done item");
        let archived = store
            .create_item(board.id, &new_item("archived", Some(5)), Some(sprint.id))
            .expect("archived item");
        let carried = store
            .create_item(board.id, &new_item("carried", Some(2)), Some(sprint.id))
            .expect("carried item");

        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            store
                .move_item(board.id, &done.key, status)
                .expect("move done item");
        }
        store
            .move_item(board.id, &archived.key, Status::Ready)
            .expect("ready");
        let archived = store
            .move_item(board.id, &archived.key, Status::InProgress)
            .expect("in progress");
        store
            .archive_item(board.id, &archived.key)
            .expect("archive");

        let summary = store.close_sprint(board.id).expect("close sprint");
        assert_eq!(summary.done_count, 1);
        assert_eq!(summary.carryover_keys, vec![carried.key.clone()]);
        // Archived work does not come back as carryover; it is reported.
        assert_eq!(summary.archived_count, 1);
        assert_eq!(summary.archived_points, 5);

        let archived = store
            .get_item(board.id, &archived.key)
            .expect("get archived")
            .expect("archived exists");
        assert!(archived.archived_at.is_some());
        assert_eq!(archived.status, Status::InProgress);
        assert_eq!(archived.sprint_id, Some(sprint.id));

        let carried = store
            .get_item(board.id, &carried.key)
            .expect("get carried")
            .expect("carried exists");
        assert_eq!(carried.status, Status::Backlog);
        assert_eq!(carried.sprint_id, None);
    }

    fn walk_to_done(store: &mut Store, board_id: i64, key: &str) {
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            store.move_item(board_id, key, status).expect("move");
        }
    }

    #[test]
    fn close_records_mid_sprint_scope_changes() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let sprint = store.start_sprint(board.id, "s1", 7, None).unwrap();
        let planned = store
            .create_item(board.id, &new_item("planned", Some(3)), Some(sprint.id))
            .unwrap();
        let dropped = store
            .create_item(board.id, &new_item("dropped", Some(2)), Some(sprint.id))
            .unwrap();
        // Planning happened on day one; everything after that is a change.
        store
            .backdate_sprint(sprint.id, "2026-01-01", "2026-01-07")
            .unwrap();
        let added = store
            .create_item(board.id, &new_item("urgent", Some(5)), Some(sprint.id))
            .unwrap();
        store.set_item_sprint(board.id, &dropped.key, None).unwrap();
        walk_to_done(&mut store, board.id, &planned.key);

        let events = store.events_for_item(added.id).unwrap();
        assert!(
            events
                .iter()
                .any(|event| event.is(EventKind::AddedToSprint))
        );
        let events = store.events_for_item(dropped.id).unwrap();
        assert!(
            events
                .iter()
                .any(|event| event.is(EventKind::RemovedFromSprint))
        );

        let summary = store.close_sprint(board.id).unwrap();
        assert_eq!(summary.scope_added_points, 5);
        assert_eq!(summary.scope_removed_points, 2);
        assert_eq!(summary.sprint.scope_added_points, Some(5));
        assert_eq!(summary.sprint.committed_points, Some(8));
    }

    #[test]
    fn cancelling_a_sprint_returns_work_and_records_no_velocity() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let sprint = store.start_sprint(board.id, "s1", 7, None).unwrap();
        let done = store
            .create_item(board.id, &new_item("done", Some(3)), Some(sprint.id))
            .unwrap();
        let open = store
            .create_item(board.id, &new_item("open", Some(2)), Some(sprint.id))
            .unwrap();
        walk_to_done(&mut store, board.id, &done.key);

        assert!(matches!(
            store.cancel_sprint(board.id, "  "),
            Err(StoreError::CancelReasonRequired)
        ));
        let summary = store.cancel_sprint(board.id, "pivot").unwrap();
        assert_eq!(summary.sprint.state, SprintState::Cancelled);
        assert_eq!(summary.sprint.velocity_points, None);
        assert_eq!(summary.sprint.cancel_reason.as_deref(), Some("pivot"));
        assert_eq!(summary.carryover_keys, vec![open.key.clone()]);
        let open = store.get_item(board.id, &open.key).unwrap().unwrap();
        assert_eq!(open.sprint_id, None);
        let events = store.events_for_item(open.id).unwrap();
        assert!(
            events
                .iter()
                .any(|event| event.is(EventKind::SprintCancelled))
        );
        assert!(store.current_sprint(board.id).unwrap().is_none());
        // A new sprint can start right away.
        store.start_sprint(board.id, "s2", 7, None).unwrap();
        // Edits to the cancelled sprint are refused like a closed one.
        assert!(
            store
                .update_sprint(board.id, sprint.id, &SprintEdit::default())
                .is_err()
        );
    }

    #[test]
    fn overdue_sprints_are_reported_or_auto_closed() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let sprint = store.start_sprint(board.id, "s1", 7, None).unwrap();
        store
            .backdate_sprint(sprint.id, "2026-01-01", "2026-01-07")
            .unwrap();
        let today: Date = "2026-01-10".parse().unwrap();
        let config = crate::config::Config::default();
        let outcome = crate::service::flow::enforce_timebox(&mut store, &board, &config, today)
            .unwrap()
            .expect("overdue");
        assert!(
            outcome.message().contains("3 day(s) ago"),
            "{}",
            outcome.message()
        );
        assert!(store.current_sprint(board.id).unwrap().is_some());

        let mut config = crate::config::Config::default();
        config.sprint.auto_close = true;
        let outcome = crate::service::flow::enforce_timebox(&mut store, &board, &config, today)
            .unwrap()
            .expect("closed");
        assert!(matches!(
            outcome,
            crate::service::flow::TimeboxOutcome::Closed(_)
        ));
        assert!(store.current_sprint(board.id).unwrap().is_none());
    }

    #[test]
    fn reopening_done_work_from_a_closed_sprint_joins_the_active_sprint() {
        let mut store = store();
        let board = board(&mut store);
        let first = store
            .start_sprint(board.id, "sprint-1", 7, None)
            .expect("sprint 1");
        let item = store
            .create_item(board.id, &new_item("shipped", Some(3)), Some(first.id))
            .expect("item");
        walk_to_done(&mut store, board.id, &item.key);
        store.close_sprint(board.id).expect("close sprint 1");
        let second = store
            .start_sprint(board.id, "sprint-2", 7, None)
            .expect("sprint 2");

        let reopened = store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("reopen");

        assert_eq!(reopened.status, Status::InProgress);
        assert_eq!(reopened.sprint_id, Some(second.id));
        // The closed sprint keeps the velocity it recorded at close.
        let first = store.sprint_by_id(first.id).expect("get").expect("sprint");
        assert_eq!(first.velocity_points, Some(3));
    }

    #[test]
    fn reopening_done_work_without_an_active_sprint_returns_it_to_the_backlog() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 7, None)
            .expect("sprint");
        let item = store
            .create_item(board.id, &new_item("shipped", Some(3)), Some(sprint.id))
            .expect("item");
        walk_to_done(&mut store, board.id, &item.key);
        store.close_sprint(board.id).expect("close");

        let reopened = store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("reopen");

        assert_eq!(reopened.sprint_id, None);
    }

    #[test]
    fn done_work_in_the_active_sprint_stays_there_when_reopened() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 7, None)
            .expect("sprint");
        let item = store
            .create_item(board.id, &new_item("shipped", Some(3)), Some(sprint.id))
            .expect("item");
        walk_to_done(&mut store, board.id, &item.key);

        let reopened = store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("reopen");

        assert_eq!(reopened.sprint_id, Some(sprint.id));
    }

    #[test]
    fn restoring_cancelled_work_from_a_closed_sprint_lands_in_the_product_backlog() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 7, None)
            .expect("sprint");
        let item = store
            .create_item(board.id, &new_item("dropped", Some(2)), Some(sprint.id))
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Cancelled)
            .expect("cancel");
        store.close_sprint(board.id).expect("close");
        store
            .start_sprint(board.id, "sprint-2", 7, None)
            .expect("sprint 2");

        let restored = store
            .move_items(board.id, std::slice::from_ref(&item.key), Status::Backlog)
            .expect("restore")
            .remove(0);

        assert_eq!(restored.status, Status::Backlog);
        assert_eq!(restored.sprint_id, None);
        let backlog = store
            .list_items(
                board.id,
                ItemFilter {
                    sprint: SprintFilter::Backlog,
                    ..ItemFilter::default()
                },
            )
            .expect("backlog");
        assert!(backlog.iter().any(|candidate| candidate.key == item.key));
    }

    #[test]
    fn closing_a_sprint_ends_pending_review_rounds_of_carried_over_work() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 7, None)
            .expect("sprint");
        let item = store
            .create_item(board.id, &new_item("in review", Some(3)), Some(sprint.id))
            .expect("item");
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            store.move_item(board.id, &item.key, status).expect("move");
        }
        let review = start_test_review(&mut store, board.id, &item.key);

        store.close_sprint(board.id).expect("close");

        assert!(
            pending_review(&store.conn, item.id)
                .expect("pending")
                .is_none()
        );
        let rounds = store.reviews_for_item(item.id).expect("rounds");
        let round = rounds
            .iter()
            .find(|round| round.id == review.id)
            .expect("round");
        assert_eq!(round.state, ReviewState::Cancelled);
        let superseded: Option<String> = store
            .conn
            .query_row(
                "SELECT superseded_at FROM item_review WHERE id = ?1",
                [review.id],
                |row| row.get(0),
            )
            .expect("superseded_at");
        assert!(superseded.is_some());
    }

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
    fn migration_returns_work_stranded_in_closed_sprints_to_the_backlog() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 7, None)
            .expect("sprint");
        let stranded = store
            .create_item(board.id, &new_item("stranded", Some(3)), Some(sprint.id))
            .expect("stranded");
        let shipped = store
            .create_item(board.id, &new_item("shipped", Some(2)), Some(sprint.id))
            .expect("shipped");
        let parked = store
            .create_item(board.id, &new_item("parked", Some(1)), Some(sprint.id))
            .expect("parked");
        walk_to_done(&mut store, board.id, &shipped.key);
        store
            .move_item(board.id, &parked.key, Status::Ready)
            .expect("ready");
        store.archive_item(board.id, &parked.key).expect("archive");
        store.close_sprint(board.id).expect("close");
        // Recreate what older versions left behind: in-flight work that was
        // reopened inside the closed sprint.
        store
            .conn
            .execute(
                "UPDATE item SET sprint_id = ?1, status = 'in_progress', agent_name = 'claude'
                 WHERE id = ?2",
                params![sprint.id, stranded.id],
            )
            .expect("strand");
        store
            .conn
            .pragma_update(None, "user_version", 14)
            .expect("downgrade");

        migrations::migrate(&store.conn).expect("migrate");

        let stranded = store
            .get_item(board.id, &stranded.key)
            .expect("get")
            .expect("stranded");
        assert_eq!(stranded.status, Status::Backlog);
        assert_eq!(stranded.sprint_id, None);
        assert_eq!(stranded.agent_name, None);
        let events = store.events_for_item(stranded.id).expect("events");
        assert!(
            events
                .iter()
                .any(|event| event.kind == "sprint_closed"
                    && event.to_status == Some(Status::Backlog))
        );
        // Finished and archived work keeps its closed-sprint snapshot.
        let shipped = store
            .get_item(board.id, &shipped.key)
            .expect("get")
            .expect("shipped");
        assert_eq!(shipped.sprint_id, Some(sprint.id));
        let parked = store
            .get_item(board.id, &parked.key)
            .expect("get")
            .expect("parked");
        assert_eq!(parked.sprint_id, Some(sprint.id));
        assert_eq!(parked.status, Status::Ready);
    }

    #[test]
    fn unarchiving_in_flight_work_from_a_closed_sprint_returns_it_to_the_backlog() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 7, None)
            .expect("sprint");
        let item = store
            .create_item(board.id, &new_item("parked", Some(5)), Some(sprint.id))
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("in progress");
        store.archive_item(board.id, &item.key).expect("archive");
        store.close_sprint(board.id).expect("close");

        let restored = store
            .unarchive_item(board.id, &item.key)
            .expect("unarchive");

        assert_eq!(restored.archived_at, None);
        assert_eq!(restored.status, Status::Backlog);
        assert_eq!(restored.sprint_id, None);
    }

    #[test]
    fn archived_done_items_still_count_as_velocity() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 7, None)
            .expect("sprint");
        let item = store
            .create_item(board.id, &new_item("delivered", Some(5)), Some(sprint.id))
            .expect("item");
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            store.move_item(board.id, &item.key, status).expect("move");
        }
        store.archive_item(board.id, &item.key).expect("archive");

        let summary = store.close_sprint(board.id).expect("close");
        assert_eq!(summary.done_count, 1);
        assert_eq!(summary.done_points, 5);
        assert_eq!(summary.archived_count, 0);
        assert_eq!(summary.sprint.velocity_points, Some(5));

        // Restoring a delivered item keeps it attached to the closed sprint.
        let restored = store.unarchive_item(board.id, &item.key).expect("restore");
        assert_eq!(restored.status, Status::Done);
        assert_eq!(restored.sprint_id, Some(sprint.id));
        let last = store
            .last_closed_sprint(board.id)
            .expect("last closed sprint")
            .expect("exists");
        assert_eq!(last.velocity_points, Some(5));
    }

    #[test]
    fn archive_event_records_the_previous_status() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("review me", Some(1)), None)
            .expect("item");
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            store.move_item(board.id, &item.key, status).expect("move");
        }
        store.archive_item(board.id, &item.key).expect("archive");

        let events = store
            .events_for_board(board.id)
            .expect("events")
            .remove(&item.id)
            .expect("item events");
        let archived = events
            .iter()
            .find(|event| event.kind == "archived")
            .expect("archived event");
        assert_eq!(archived.note.as_deref(), Some("from review"));
    }

    #[test]
    fn closing_a_sprint_releases_links_and_tabs() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store.start_sprint(board.id, "s1", 7, None).expect("sprint");
        let item = store
            .create_item(board.id, &new_item("carry me", Some(2)), Some(sprint.id))
            .expect("item");
        store.move_item(board.id, &item.key, Status::Ready).unwrap();
        store
            .start_item_link(
                board.id,
                &item.key,
                "w9",
                "w9:p1",
                Some("w9:t1"),
                "scrum-s-1",
            )
            .expect("link");

        let summary = store.close_sprint(board.id).expect("close");

        assert_eq!(summary.carryover.len(), 1);
        assert_eq!(summary.carryover[0].tab_id.as_deref(), Some("w9:t1"));

        let stored = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(stored.status, Status::Backlog);
        assert_eq!(stored.workspace_id, None);
        assert_eq!(stored.pane_id, None);
        assert_eq!(stored.tab_id, None);
        assert_eq!(stored.agent_name, None);
        assert!(!stored.awaiting_agent_work);
    }

    #[test]
    fn unlink_keeps_a_human_block_but_clears_an_agent_block() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("blocked", Some(2)), None)
            .expect("item");
        store.move_item(board.id, &item.key, Status::Ready).unwrap();
        store
            .start_item_link(board.id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
            .unwrap();
        store
            .move_item(board.id, &item.key, Status::Blocked)
            .unwrap();

        // Human-owned block survives an unlink.
        let unlinked = store
            .unlink_item(board.id, &item.key)
            .expect("unlink human");
        assert_eq!(unlinked.status, Status::Blocked);
        assert_eq!(unlinked.blocked_by, Some(BlockedBy::Human));

        // Agent-owned block: return to In Progress (which clears the human
        // block), link a pane, and let sync block it.
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .unwrap();
        store
            .link_item(
                board.id,
                &item.key,
                Some("w9"),
                Some("w9:p1"),
                None,
                Some("scrum-s-1"),
            )
            .unwrap();
        store
            .apply_agent_states(
                board.id,
                &[AgentStateUpdate {
                    pane_id: Some("w9:p1".to_string()),
                    agent_name: Some("scrum-s-1".to_string()),
                    status: "blocked".to_string(),
                }],
            )
            .unwrap();

        let blocked = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(blocked.status, Status::Blocked);
        assert_eq!(blocked.blocked_by, Some(BlockedBy::Agent));

        let unlinked = store.unlink_item(board.id, &item.key).unwrap();
        assert_eq!(unlinked.blocked_by, None);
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
                std::slice::from_ref(&reused.key),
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
            .start_sprint_with_plan(board.id, "next", 7, None, &[], &["S-99".to_string()])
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
            .start_sprint_with_plan(
                board.id,
                "next",
                7,
                None,
                &[],
                std::slice::from_ref(&done.key),
            )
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
            .append_items_to_sprint(
                board.id,
                &[new_item("fresh", Some(1))],
                std::slice::from_ref(&reused.key),
            )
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

    #[test]
    fn adds_removes_and_reports_dependencies() {
        let mut store = store();
        let board = board(&mut store);
        let blocker = store
            .create_item(board.id, &new_item("blocker", Some(3)), None)
            .expect("blocker");
        let blocked = store
            .create_item(board.id, &new_item("blocked", Some(2)), None)
            .expect("blocked");

        store
            .add_dependency(board.id, &blocked.key, &blocker.key)
            .expect("add");
        store
            .add_dependency(board.id, &blocked.key, &blocker.key)
            .expect("idempotent add");

        assert_eq!(
            store.list_dependencies(board.id).expect("deps"),
            vec![ItemDependency {
                blocker_key: blocker.key.clone(),
                blocked_key: blocked.key.clone(),
            }]
        );
        let (blocked_by, _) = store
            .dependencies_for_item(board.id, &blocked.key)
            .expect("blocked by");
        assert_eq!(blocked_by[0].key, blocker.key);
        let (_, blocks) = store
            .dependencies_for_item(board.id, &blocker.key)
            .expect("blocks");
        assert_eq!(blocks[0].key, blocked.key);
        let open = store
            .open_blockers(board.id, &blocked.key)
            .expect("open blockers");
        assert_eq!(open[0].key, blocker.key);

        let events = store.events_for_item(blocked.id).expect("events");
        assert!(events.iter().any(|event| event.kind == "dependency_added"
            && event.note.as_deref() == Some("blocked by S-1")));

        store
            .remove_dependency(board.id, &blocked.key, &blocker.key)
            .expect("remove");
        assert!(store.list_dependencies(board.id).expect("deps").is_empty());
        assert!(
            store
                .open_blockers(board.id, &blocked.key)
                .expect("open")
                .is_empty()
        );
        assert!(matches!(
            store.remove_dependency(board.id, &blocked.key, &blocker.key),
            Err(StoreError::DependencyNotFound(_, _))
        ));
    }

    #[test]
    fn rejects_self_dependencies_and_cycles() {
        let mut store = store();
        let board = board(&mut store);
        let first = store
            .create_item(board.id, &new_item("first", None), None)
            .expect("first");
        let second = store
            .create_item(board.id, &new_item("second", None), None)
            .expect("second");

        assert!(matches!(
            store.add_dependency(board.id, &first.key, &first.key),
            Err(StoreError::DependencySelf(_))
        ));

        store
            .add_dependency(board.id, &second.key, &first.key)
            .expect("first blocks second");
        assert!(matches!(
            store.add_dependency(board.id, &first.key, &second.key),
            Err(StoreError::DependencyCycle(_, _))
        ));
        assert_eq!(
            store.list_dependencies(board.id).expect("deps").len(),
            1,
            "a rejected dependency must not be inserted"
        );
    }

    #[test]
    fn ready_items_skip_open_blockers() {
        let mut store = store();
        let board = board(&mut store);
        let blocker = store
            .create_item(board.id, &new_item("blocker", Some(3)), None)
            .expect("blocker");
        let blocked = store
            .create_item(board.id, &new_item("blocked", Some(2)), None)
            .expect("blocked");
        for key in [&blocker.key, &blocked.key] {
            store
                .move_item(board.id, key, Status::Ready)
                .expect("ready");
        }
        store
            .add_dependency(board.id, &blocked.key, &blocker.key)
            .expect("depend");

        let ready = store.list_ready_items(board.id).expect("ready");
        assert_eq!(
            ready
                .iter()
                .map(|item| item.key.as_str())
                .collect::<Vec<_>>(),
            vec![blocker.key.as_str()]
        );

        for status in [Status::InProgress, Status::Review, Status::Done] {
            store
                .move_item(board.id, &blocker.key, status)
                .expect("finish blocker");
        }
        let ready = store.list_ready_items(board.id).expect("ready");
        assert!(
            ready.iter().any(|item| item.key == blocked.key),
            "a finished blocker unblocks the item"
        );
    }

    #[test]
    fn archives_and_unarchives_items() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("archive me", Some(1)), None)
            .expect("item");

        let filter = |include_archived| ItemFilter {
            status: None,
            sprint: SprintFilter::All,
            include_archived,
        };
        assert_eq!(store.list_items(board.id, filter(false)).unwrap().len(), 1);

        let archived = store.archive_item(board.id, &item.key).expect("archive");
        assert!(archived.archived_at.is_some());
        assert!(
            store
                .list_items(board.id, filter(false))
                .unwrap()
                .is_empty(),
            "archived items are hidden by default"
        );
        assert_eq!(store.list_items(board.id, filter(true)).unwrap().len(), 1);
        assert!(
            store.get_item(board.id, &item.key).unwrap().is_some(),
            "archived items are still addressable by key"
        );
        assert!(
            store
                .events_for_item(item.id)
                .unwrap()
                .iter()
                .any(|event| event.kind == "archived")
        );

        let unarchived = store
            .unarchive_item(board.id, &item.key)
            .expect("unarchive");
        assert!(unarchived.archived_at.is_none());
        assert_eq!(store.list_items(board.id, filter(false)).unwrap().len(), 1);
    }

    #[test]
    fn archived_blockers_do_not_block_ready_items() {
        let mut store = store();
        let board = board(&mut store);
        let blocker = store
            .create_item(board.id, &new_item("blocker", None), None)
            .expect("blocker");
        let blocked = store
            .create_item(board.id, &new_item("blocked", None), None)
            .expect("blocked");
        for key in [&blocker.key, &blocked.key] {
            store
                .move_item(board.id, key, Status::Ready)
                .expect("ready");
        }
        store
            .add_dependency(board.id, &blocked.key, &blocker.key)
            .expect("depend");

        assert!(
            !store
                .list_ready_items(board.id)
                .unwrap()
                .iter()
                .any(|item| item.key == blocked.key)
        );
        store
            .archive_item(board.id, &blocker.key)
            .expect("archive blocker");
        assert!(
            store
                .list_ready_items(board.id)
                .unwrap()
                .iter()
                .any(|item| item.key == blocked.key),
            "an archived blocker no longer blocks"
        );
        assert!(
            store
                .open_blockers(board.id, &blocked.key)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn archives_and_unarchives_boards() {
        let mut store = store();
        let board = board(&mut store);
        let board_id = board.id;

        let archived = store.archive_board(board_id).expect("archive");
        assert!(archived.archived_at.is_some());
        assert!(
            store
                .list_boards()
                .unwrap()
                .iter()
                .any(|candidate| candidate.id == board_id && candidate.archived_at.is_some())
        );

        let unarchived = store.unarchive_board(board.id).expect("unarchive");
        assert!(unarchived.archived_at.is_none());
    }

    #[test]
    fn moves_items_in_one_transaction() {
        let mut store = store();
        let board = board(&mut store);
        let first = store
            .create_item(board.id, &new_item("first", None), None)
            .expect("first");
        let second = store
            .create_item(board.id, &new_item("second", None), None)
            .expect("second");

        let moved = store
            .move_items(
                board.id,
                &[first.key.clone(), second.key.clone(), first.key.clone()],
                Status::Ready,
            )
            .expect("bulk move");
        assert_eq!(moved.len(), 2);
        assert!(moved.iter().all(|item| item.status == Status::Ready));

        // A bad transition rolls the whole batch back.
        let third = store
            .create_item(board.id, &new_item("third", None), None)
            .expect("third");
        let done = store
            .create_item(board.id, &new_item("done", None), None)
            .expect("done");
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            store
                .move_item(board.id, &done.key, status)
                .expect("finish");
        }
        let error = store
            .move_items(
                board.id,
                &[third.key.clone(), done.key.clone()],
                Status::Ready,
            )
            .expect_err("done -> ready is invalid");
        assert!(matches!(error, StoreError::Transition(_)));
        assert_eq!(
            store
                .get_item(board.id, &third.key)
                .expect("get")
                .expect("item")
                .status,
            Status::Backlog,
            "the rollback restores earlier items"
        );
    }

    #[test]
    fn reorders_items_inside_a_priority_group() {
        let mut store = store();
        let board = board(&mut store);
        let first = store
            .create_item(board.id, &new_item("first", None), None)
            .expect("first");
        let second = store
            .create_item(board.id, &new_item("second", None), None)
            .expect("second");
        let third = store
            .create_item(board.id, &new_item("third", None), None)
            .expect("third");
        store
            .move_items(
                board.id,
                &[first.key.clone(), second.key.clone(), third.key.clone()],
                Status::Ready,
            )
            .expect("ready");

        let keys = |store: &Store| {
            store
                .list_items(
                    board.id,
                    ItemFilter {
                        status: Some(Status::Ready),
                        sprint: SprintFilter::All,
                        include_archived: false,
                    },
                )
                .expect("items")
                .into_iter()
                .map(|item| item.key)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            keys(&store),
            vec![first.key.clone(), second.key.clone(), third.key.clone()]
        );

        store
            .reorder_item(board.id, &third.key, ReorderTarget::Top)
            .expect("top");
        assert_eq!(
            keys(&store),
            vec![third.key.clone(), first.key.clone(), second.key.clone()]
        );

        store
            .reorder_item(
                board.id,
                &third.key,
                ReorderTarget::After(second.key.clone()),
            )
            .expect("after");
        assert_eq!(
            keys(&store),
            vec![first.key.clone(), second.key.clone(), third.key.clone()]
        );

        store
            .move_item(board.id, &first.key, Status::Backlog)
            .expect("back to backlog");
        assert!(matches!(
            store.reorder_item(
                board.id,
                &third.key,
                ReorderTarget::After(first.key.clone())
            ),
            Err(StoreError::RankMismatch(_, _))
        ));
    }

    #[test]
    fn sets_clears_and_reports_parents() {
        let mut store = store();
        let board = board(&mut store);
        let parent = store
            .create_item(board.id, &new_item("parent", None), None)
            .expect("parent");
        let child = store
            .create_item(board.id, &new_item("child", None), None)
            .expect("child");

        let updated = store
            .set_parent(board.id, &child.key, Some(&parent.key))
            .expect("set parent");
        assert_eq!(updated.parent_id, Some(parent.id));

        let (found_parent, children) = store
            .hierarchy_for_item(board.id, &child.key)
            .expect("hierarchy");
        assert_eq!(found_parent.expect("parent").key, parent.key);
        assert!(children.is_empty());
        assert_eq!(
            store.children_of(board.id, &parent.key).expect("children")[0].key,
            child.key
        );
        assert!(
            store
                .events_for_item(child.id)
                .expect("events")
                .iter()
                .any(|event| event.kind == "parent_changed")
        );

        let cleared = store.set_parent(board.id, &child.key, None).expect("clear");
        assert_eq!(cleared.parent_id, None);
    }

    #[test]
    fn rejects_self_and_cyclic_parents() {
        let mut store = store();
        let board = board(&mut store);
        let first = store
            .create_item(board.id, &new_item("first", None), None)
            .expect("first");
        let second = store
            .create_item(board.id, &new_item("second", None), None)
            .expect("second");
        let third = store
            .create_item(board.id, &new_item("third", None), None)
            .expect("third");

        assert!(matches!(
            store.set_parent(board.id, &first.key, Some(&first.key)),
            Err(StoreError::ParentSelf(_))
        ));
        store
            .set_parent(board.id, &second.key, Some(&first.key))
            .expect("second under first");
        store
            .set_parent(board.id, &third.key, Some(&second.key))
            .expect("third under second");
        assert!(matches!(
            store.set_parent(board.id, &first.key, Some(&third.key)),
            Err(StoreError::ParentCycle(_, _))
        ));
        assert_eq!(
            store
                .get_item(board.id, &first.key)
                .expect("get")
                .expect("item")
                .parent_id,
            None,
            "a rejected parent change must not be stored"
        );
    }

    #[test]
    fn creates_items_with_due_and_time_tracking() {
        let mut store = store();
        let board = board(&mut store);
        let mut new = new_item("timed", Some(2));
        new.due_on = Some("2027-01-15".to_string());
        new.estimate_minutes = Some(90);
        new.spent_minutes = Some(30);

        let item = store.create_item(board.id, &new, None).expect("create");
        assert_eq!(item.due_on.as_deref(), Some("2027-01-15"));
        assert_eq!(item.estimate_minutes, Some(90));
        assert_eq!(item.spent_minutes, Some(30));

        let mut invalid = new_item("bad due", None);
        invalid.due_on = Some("tomorrow".to_string());
        assert!(matches!(
            store.create_item(board.id, &invalid, None),
            Err(StoreError::InvalidDueDate(_))
        ));
    }

    #[test]
    fn transfers_items_between_boards() {
        let mut store = store();
        let source_board = store
            .get_or_create_board("source", "Source", None)
            .expect("source board");
        let target_board = store
            .get_or_create_board("target", "Target", None)
            .expect("target board");
        let item = store
            .create_item(source_board.id, &new_item("transfer me", Some(3)), None)
            .expect("item");

        let copied = store
            .transfer_item(source_board.id, target_board.id, &item.key, true)
            .expect("copy");
        assert_eq!(copied.title, item.title);
        assert_eq!(copied.points, Some(3));
        assert_eq!(copied.sprint_id, None);
        assert!(
            store
                .get_item(source_board.id, &item.key)
                .expect("source")
                .expect("item")
                .archived_at
                .is_none(),
            "a copy leaves the source visible"
        );

        let moved = store
            .transfer_item(source_board.id, target_board.id, &item.key, false)
            .expect("move");
        assert_eq!(moved.title, item.title);
        let source = store
            .get_item(source_board.id, &item.key)
            .expect("source")
            .expect("item");
        assert!(source.archived_at.is_some(), "a move archives the source");
        assert!(matches!(
            store.transfer_item(source_board.id, source_board.id, &item.key, true),
            Err(StoreError::SameBoardTransfer)
        ));
    }

    #[test]
    fn cfd_counts_current_statuses_for_today() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 7, None)
            .expect("sprint");
        let first = store
            .create_item(board.id, &new_item("first", Some(5)), Some(sprint.id))
            .expect("first");
        store
            .create_item(board.id, &new_item("second", Some(3)), Some(sprint.id))
            .expect("second");
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            store
                .move_item(board.id, &first.key, status)
                .expect("move first");
        }

        let points = store
            .cfd_points(&sprint, ZonedDateTime::now().date())
            .expect("cfd");
        assert_eq!(points.len(), 1, "one day for a sprint starting today");
        let count = |status: Status| {
            points[0]
                .counts
                .iter()
                .find(|(candidate, _)| *candidate == status)
                .map(|(_, count)| *count)
        };
        assert_eq!(count(Status::Done), Some(1));
        assert_eq!(count(Status::Backlog), Some(1));
    }

    #[test]
    fn cfd_replay_uses_the_last_event_on_or_before_the_day() {
        let events = vec![
            (
                "2026-12-03T09:00:00Z".to_string(),
                Some(Status::Backlog),
                Status::Ready,
            ),
            (
                "2026-12-05T09:00:00Z".to_string(),
                Some(Status::Ready),
                Status::InProgress,
            ),
            (
                "2026-12-07T09:00:00Z".to_string(),
                Some(Status::InProgress),
                Status::Done,
            ),
        ];
        assert_eq!(
            status_on(&events, Status::Done, "2026-12-01"),
            Status::Backlog
        );
        assert_eq!(
            status_on(&events, Status::Done, "2026-12-04"),
            Status::Ready
        );
        assert_eq!(
            status_on(&events, Status::Done, "2026-12-05"),
            Status::InProgress
        );
        assert_eq!(status_on(&events, Status::Done, "2026-12-08"), Status::Done);
    }

    #[test]
    fn snapshots_sprint_points_per_day() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 7, None)
            .expect("sprint");
        let first = store
            .create_item(board.id, &new_item("first", Some(5)), Some(sprint.id))
            .expect("first");
        store
            .create_item(board.id, &new_item("second", Some(3)), Some(sprint.id))
            .expect("second");

        let snapshot = store
            .snapshot_sprint(board.id)
            .expect("snapshot")
            .expect("active sprint");
        assert_eq!(snapshot.remaining_points, 8);
        assert_eq!(snapshot.done_points, 0);

        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            store
                .move_item(board.id, &first.key, status)
                .expect("finish first");
        }
        let snapshot = store
            .snapshot_sprint(board.id)
            .expect("snapshot")
            .expect("active sprint");
        assert_eq!(snapshot.remaining_points, 3);
        assert_eq!(snapshot.done_points, 5);
        assert_eq!(
            store.list_snapshots(sprint.id).expect("snapshots").len(),
            1,
            "a second snapshot on the same day upserts"
        );

        store.close_sprint(board.id).expect("close");
        let snapshots = store.list_snapshots(sprint.id).expect("snapshots");
        assert_eq!(
            snapshots.last().expect("final snapshot").remaining_points,
            3
        );
        let closed = store
            .sprint_by_id(sprint.id)
            .expect("sprint")
            .expect("closed");
        assert_eq!(closed.committed_points, Some(8));
        assert_eq!(closed.velocity_points, Some(5));

        let timings = store.item_timings(board.id).expect("timings");
        assert_eq!(timings.len(), 1);
        assert_eq!(timings[0].key, "S-1");
        assert!(timings[0].lead_minutes.is_some());
        assert!(timings[0].cycle_minutes.is_some());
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
                .count_items_in_status(board.id, Status::InProgress)
                .expect("count"),
            2
        );
        store.archive_item(board.id, "S-1").expect("archive");
        assert_eq!(
            store
                .count_items_in_status(board.id, Status::InProgress)
                .expect("count"),
            1,
            "archived items do not count toward WIP"
        );
    }

    #[test]
    fn start_link_and_agent_sync() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("agent task", Some(3)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");

        let item = store
            .start_item_link(board.id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
            .expect("start link");
        assert_eq!(item.status, Status::InProgress);
        assert_eq!(item.workspace_id.as_deref(), Some("w9"));
        assert_eq!(item.pane_id.as_deref(), Some("w9:p1"));
        assert_eq!(item.agent_name.as_deref(), Some("scrum-s-1"));

        let update = |status: &str| AgentStateUpdate {
            pane_id: Some("w9:p1".to_string()),
            agent_name: Some("scrum-s-1".to_string()),
            status: status.to_string(),
        };

        let changes = store
            .apply_agent_states(board.id, &[update("blocked")])
            .expect("blocked sync");
        assert_eq!(changes.len(), 1);
        let item = store
            .get_item(board.id, &item.key)
            .expect("get")
            .expect("exists");
        assert_eq!(item.status, Status::Blocked);
        assert_eq!(item.blocked_by, Some(BlockedBy::Agent));

        store
            .apply_agent_states(board.id, &[update("working")])
            .expect("working sync");
        let item = store
            .get_item(board.id, &item.key)
            .expect("get")
            .expect("exists");
        assert_eq!(item.status, Status::InProgress);
        assert_eq!(item.blocked_by, None);

        store
            .apply_agent_states(board.id, &[update("done")])
            .expect("done sync");
        let item = store
            .get_item(board.id, &item.key)
            .expect("get")
            .expect("exists");
        assert_eq!(item.status, Status::Review);
        assert_eq!(item.blocked_by, None);

        let unlinked = store.unlink_item(board.id, &item.key).expect("unlink");
        assert_eq!(unlinked.workspace_id, None);
        assert_eq!(unlinked.pane_id, None);
        assert_eq!(unlinked.agent_name, None);
    }

    #[test]
    fn moving_back_to_ready_clears_the_agent_link() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("restart me", Some(3)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .start_item_link(board.id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
            .expect("start link");

        let ready = store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("back to ready");
        assert_eq!(ready.status, Status::Ready);
        assert_eq!(ready.workspace_id, None);
        assert_eq!(ready.pane_id, None);
        assert_eq!(ready.agent_name, None);

        // A done item reopened for more work also starts a new run.
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("in progress");
        store
            .link_item(
                board.id,
                &item.key,
                Some("w9"),
                Some("w9:p1"),
                None,
                Some("scrum-s-1"),
            )
            .expect("link");
        store
            .move_item(board.id, &item.key, Status::Review)
            .expect("review");
        store
            .move_item(board.id, &item.key, Status::Done)
            .expect("done");
        let reopened = store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("reopen");
        assert_eq!(reopened.status, Status::InProgress);
        assert_eq!(reopened.workspace_id, None);
        assert_eq!(reopened.pane_id, None);
        assert_eq!(reopened.agent_name, None);
    }

    #[test]
    fn idle_agent_finishes_after_the_settle_grace() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("idle task", Some(3)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .start_item_link(board.id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
            .expect("start link");

        let update = AgentStateUpdate {
            pane_id: Some("w9:p1".to_string()),
            agent_name: Some("scrum-s-1".to_string()),
            status: "idle".to_string(),
        };

        // Right after start the agent is idle before it picks up the prompt.
        let changes = store
            .apply_agent_states(board.id, std::slice::from_ref(&update))
            .expect("fresh idle sync");
        assert!(changes.is_empty());
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::InProgress);

        store
            .backdate_item(board.id, &item.key, "2020-01-01T00:00:00Z")
            .expect("backdate");
        let changes = store
            .apply_agent_states(board.id, std::slice::from_ref(&update))
            .expect("settled idle sync");
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].to, Status::Review);
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::Review);
        assert_eq!(item.blocked_by, None);
    }

    #[test]
    fn disappeared_agent_returns_item_to_review() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("gone task", Some(3)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .start_item_link(board.id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
            .expect("start link");

        // Fresh link: herdr may not list the agent yet, so do nothing.
        let changes = store.apply_agent_states(board.id, &[]).expect("fresh sync");
        assert!(changes.is_empty());

        store
            .backdate_item(board.id, &item.key, "2020-01-01T00:00:00Z")
            .expect("backdate");
        let changes = store.apply_agent_states(board.id, &[]).expect("gone sync");
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].to, Status::Review);
        assert_eq!(changes[0].agent_status, "gone");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::Review);
    }

    #[test]
    fn blocks_and_unblocks_items() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("block me", Some(2)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("in progress");

        let item = store
            .block_item(board.id, &item.key, Some("waiting on API key"))
            .expect("block");
        assert_eq!(item.status, Status::Blocked);
        assert_eq!(item.blocked_by, Some(BlockedBy::Human));

        let item = store
            .unblock_item(board.id, &item.key, Some("key arrived"))
            .expect("unblock");
        assert_eq!(item.status, Status::InProgress);
        assert_eq!(item.blocked_by, None);

        let ready = store
            .create_item(board.id, &new_item("too early", None), None)
            .expect("ready item");
        store
            .move_item(board.id, &ready.key, Status::Ready)
            .expect("ready");
        assert!(matches!(
            store.block_item(board.id, &ready.key, None),
            Err(StoreError::Transition(_))
        ));
        assert!(matches!(
            store.unblock_item(board.id, &ready.key, None),
            Err(StoreError::ItemNotBlocked(_))
        ));
    }

    #[test]
    fn updates_item_fields() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("original", Some(1)), None)
            .expect("item");

        let edit = ItemEdit {
            title: "updated title".to_string(),
            kind: ItemKind::Bug,
            priority: 1,
            points: Some(8),
            description: Some("new description".to_string()),
            acceptance: Some("new acceptance".to_string()),
            labels: vec!["a".to_string(), "b".to_string()],
            external_ref: None,
            due_on: Some(Some("2027-01-15".to_string())),
            estimate_minutes: Some(Some(90)),
            spent_minutes: Some(Some(45)),
        };
        let updated = store
            .update_item(board.id, &item.key, &edit)
            .expect("update");
        assert_eq!(updated.title, "updated title");
        assert_eq!(updated.kind, ItemKind::Bug);
        assert_eq!(updated.due_on.as_deref(), Some("2027-01-15"));
        assert_eq!(updated.estimate_minutes, Some(90));
        assert_eq!(updated.spent_minutes, Some(45));
        assert_eq!(updated.priority, 1);
        assert_eq!(updated.points, Some(8));
        assert_eq!(updated.description.as_deref(), Some("new description"));
        assert_eq!(updated.acceptance.as_deref(), Some("new acceptance"));
        assert_eq!(updated.labels, vec!["a".to_string(), "b".to_string()]);

        let events = store.events_for_item(item.id).expect("events");
        assert_eq!(events.last().expect("event").kind, "edited");

        let invalid = ItemEdit {
            title: "  ".to_string(),
            ..edit.clone()
        };
        assert!(matches!(
            store.update_item(board.id, &item.key, &invalid),
            Err(StoreError::Domain(DomainError::EmptyTitle))
        ));

        let invalid_due = ItemEdit {
            due_on: Some(Some("not-a-date".to_string())),
            ..edit
        };
        assert!(matches!(
            store.update_item(board.id, &item.key, &invalid_due),
            Err(StoreError::InvalidDueDate(_))
        ));
    }

    #[test]
    fn human_blocker_survives_agent_sync() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("manual block", Some(2)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("in progress");
        let item = store
            .move_item(board.id, &item.key, Status::Blocked)
            .expect("blocked");
        assert_eq!(item.blocked_by, Some(BlockedBy::Human));

        store
            .link_item(
                board.id,
                &item.key,
                Some("w1"),
                Some("w1:p1"),
                None,
                Some("reviewer"),
            )
            .expect("link");

        let update = |status: &str| AgentStateUpdate {
            pane_id: Some("w1:p1".to_string()),
            agent_name: Some("reviewer".to_string()),
            status: status.to_string(),
        };

        store
            .apply_agent_states(board.id, &[update("working")])
            .expect("working sync");
        let item = store
            .get_item(board.id, &item.key)
            .expect("get")
            .expect("exists");
        assert_eq!(item.status, Status::Blocked);
        assert_eq!(item.blocked_by, Some(BlockedBy::Human));

        store
            .apply_agent_states(board.id, &[update("done")])
            .expect("done sync");
        let item = store
            .get_item(board.id, &item.key)
            .expect("get")
            .expect("exists");
        assert_eq!(item.status, Status::Blocked);
        assert_eq!(item.blocked_by, Some(BlockedBy::Human));
    }

    #[test]
    fn persists_items_across_reopen() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("scrum.db");

        let item_key = {
            let mut store = Store::open(&path).expect("open");
            let board = board(&mut store);
            store
                .create_item(board.id, &new_item("persisted", Some(2)), None)
                .expect("item")
                .key
        };

        let store = Store::open(&path).expect("reopen");
        let board = store
            .board_by_slug("demo")
            .expect("board lookup")
            .expect("board exists");
        let item = store
            .get_item(board.id, &item_key)
            .expect("item lookup")
            .expect("item exists");
        assert_eq!(item.title, "persisted");
    }

    #[test]
    fn renames_boards_without_changing_the_slug() {
        let mut store = store();
        let board = board(&mut store);

        let renamed = store
            .rename_board(board.id, "  我的新项目  ")
            .expect("rename board");
        assert_eq!(renamed.name, "我的新项目");
        assert_eq!(renamed.slug, "demo");

        let found = store
            .board_by_slug("demo")
            .expect("lookup")
            .expect("board exists");
        assert_eq!(found.name, "我的新项目");
    }

    #[test]
    fn rejects_blank_board_names() {
        let mut store = store();
        let board = board(&mut store);

        assert!(matches!(
            store.rename_board(board.id, "   "),
            Err(StoreError::EmptyBoardName)
        ));
    }

    #[test]
    fn rework_move_survives_a_finished_agent() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("rework me", Some(3)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .start_item_link(
                board.id,
                &item.key,
                "w9",
                "w9:p1",
                Some("w9:t1"),
                "scrum-s-1",
            )
            .expect("start");

        let update = |status: &str| AgentStateUpdate {
            pane_id: Some("w9:p1".to_string()),
            agent_name: Some("scrum-s-1".to_string()),
            status: status.to_string(),
        };

        // The agent finishes: Review.
        store
            .apply_agent_states(board.id, &[update("done")])
            .expect("done");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::Review);

        // The human asks for changes.
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("rework");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert!(item.awaiting_agent_work, "rework flag must be set");

        // The old, finished agent must not undo the move.
        let changes = store
            .apply_agent_states(board.id, &[update("done")])
            .expect("done after rework");
        assert!(changes.is_empty(), "unexpected changes: {changes:?}");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::InProgress);

        // The agent picks it up again; that acknowledges the new run.
        store
            .apply_agent_states(board.id, &[update("working")])
            .expect("working");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert!(!item.awaiting_agent_work);

        // A later completion moves to Review again.
        store
            .apply_agent_states(board.id, &[update("done")])
            .expect("done again");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::Review);
    }

    #[test]
    fn unblocking_waits_for_the_agent_to_acknowledge() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("unblock me", Some(2)), None)
            .expect("item");
        store.move_item(board.id, &item.key, Status::Ready).unwrap();
        store
            .start_item_link(board.id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
            .unwrap();
        store
            .move_item(board.id, &item.key, Status::Blocked)
            .unwrap();
        store
            .unblock_item(board.id, &item.key, Some("resume"))
            .unwrap();

        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert!(item.awaiting_agent_work);

        let update = |status: &str| AgentStateUpdate {
            pane_id: Some("w9:p1".to_string()),
            agent_name: Some("scrum-s-1".to_string()),
            status: status.to_string(),
        };
        let changes = store
            .apply_agent_states(board.id, &[update("done")])
            .expect("stale done");
        assert!(changes.is_empty());
        assert_eq!(
            store.get_item(board.id, &item.key).unwrap().unwrap().status,
            Status::InProgress
        );
    }

    fn item_in_review(store: &mut Store, board_id: i64, title: &str) -> Item {
        let item = store
            .create_item(board_id, &new_item(title, Some(2)), None)
            .expect("item");
        store.move_item(board_id, &item.key, Status::Ready).unwrap();
        store
            .start_item_link(board_id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
            .expect("start link");
        store
            .move_item(board_id, &item.key, Status::Review)
            .expect("review");
        store.get_item(board_id, &item.key).unwrap().unwrap()
    }

    fn start_test_review(store: &mut Store, board_id: i64, key: &str) -> ItemReview {
        store
            .start_review(NewReview {
                board_id,
                key,
                reviewer_agent: "review-s-1",
                reviewer_pane: Some("w10:p1"),
                reviewer_workspace: Some("w10"),
                reviewer_tab: Some("w10:t1"),
                token: "secret-token",
                base_ref: None,
                head_ref: None,
            })
            .expect("start review")
    }

    #[test]
    fn review_approval_keeps_the_item_in_review_by_default() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "needs review");
        let review = start_test_review(&mut store, board.id, &item.key);
        assert_eq!(review.state, ReviewState::Pending);

        let outcome = store
            .finish_review(
                board.id,
                &item.key,
                ReviewVerdict::Approved,
                Some("tests pass"),
                "secret-token",
                false,
                &[],
            )
            .expect("finish");
        assert_eq!(outcome.review.state, ReviewState::Approved);
        assert_eq!(outcome.item.status, Status::Review);

        let events = store.events_for_item(item.id).expect("events");
        assert!(
            events
                .iter()
                .any(|event| event.kind == "review_approved" && event.note.is_some()),
            "missing review_approved event: {events:?}"
        );

        // The human gate is unchanged: Review -> Done still works.
        let done = store
            .move_item(board.id, &item.key, Status::Done)
            .expect("human accept");
        assert_eq!(done.status, Status::Done);
    }

    #[test]
    fn done_clears_the_implementation_link() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "accept me");
        assert!(item.workspace_id.is_some());

        let done = store
            .move_item(board.id, &item.key, Status::Done)
            .expect("human accept");
        assert!(done.workspace_id.is_none());
        assert!(done.pane_id.is_none());
        assert!(done.tab_id.is_none());
        assert!(done.agent_name.is_none());
    }

    #[test]
    fn finished_reviews_expose_their_tab_until_cleared() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "cleanup review");
        let review = start_test_review(&mut store, board.id, &item.key);
        store
            .finish_review(
                board.id,
                &item.key,
                ReviewVerdict::Approved,
                None,
                "secret-token",
                false,
                &[],
            )
            .expect("finish");

        let open = store.reviews_with_open_tabs(board.id).expect("open tabs");
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].reviewer_tab.as_deref(), Some("w10:t1"));

        store.clear_review_tab(review.id).expect("clear tab");
        assert!(store.reviews_with_open_tabs(board.id).unwrap().is_empty());
    }

    #[test]
    fn auto_done_accepts_an_approved_review() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "auto done");
        start_test_review(&mut store, board.id, &item.key);

        let outcome = store
            .finish_review(
                board.id,
                &item.key,
                ReviewVerdict::Approved,
                Some("looks good"),
                "secret-token",
                true,
                &[],
            )
            .expect("finish");
        assert_eq!(outcome.review.state, ReviewState::Approved);
        assert_eq!(outcome.item.status, Status::Done);
        assert!(outcome.item.completed_at.is_some());
    }

    #[test]
    fn rejection_keeps_the_item_in_review_with_a_note() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "reject me");
        start_test_review(&mut store, board.id, &item.key);

        let outcome = store
            .finish_review(
                board.id,
                &item.key,
                ReviewVerdict::Rejected,
                Some("missing timeout test"),
                "secret-token",
                true,
                &[],
            )
            .expect("finish");
        assert_eq!(outcome.review.state, ReviewState::Rejected);
        assert_eq!(outcome.item.status, Status::Review);
        assert!(outcome.review.note.as_deref().unwrap().contains("timeout"));

        let events = store.events_for_item(item.id).expect("events");
        let rejected = events
            .iter()
            .find(|event| event.kind == "review_rejected")
            .expect("review_rejected event");
        assert!(rejected.note.as_deref().unwrap().contains("review-s-1"));
    }

    #[test]
    fn finish_requires_the_reviewer_token() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "token guarded");
        start_test_review(&mut store, board.id, &item.key);

        let error = store
            .finish_review(
                board.id,
                &item.key,
                ReviewVerdict::Approved,
                None,
                "wrong-token",
                true,
                &[],
            )
            .expect_err("wrong token must fail");
        assert!(
            matches!(error, StoreError::ReviewTokenMismatch(_)),
            "unexpected error: {error}"
        );
        let review = store
            .current_review(item.id)
            .unwrap()
            .expect("current review");
        assert_eq!(review.state, ReviewState::Pending);
    }

    #[test]
    fn review_rejects_self_review_and_a_second_pending_round() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "self review");

        let error = store
            .start_review(NewReview {
                board_id: board.id,
                key: &item.key,
                reviewer_agent: "scrum-s-1",
                reviewer_pane: Some("w11:p1"),
                reviewer_workspace: Some("w11"),
                reviewer_tab: None,
                token: "t1",
                base_ref: None,
                head_ref: None,
            })
            .expect_err("self review must fail");
        assert!(
            matches!(error, StoreError::ReviewSelfAgent(_)),
            "unexpected error: {error}"
        );

        start_test_review(&mut store, board.id, &item.key);
        let error = store
            .start_review(NewReview {
                board_id: board.id,
                key: &item.key,
                reviewer_agent: "review-s-1-2",
                reviewer_pane: Some("w11:p1"),
                reviewer_workspace: Some("w11"),
                reviewer_tab: None,
                token: "t2",
                base_ref: None,
                head_ref: None,
            })
            .expect_err("second pending review must fail");
        assert!(
            matches!(error, StoreError::ReviewAlreadyPending(_)),
            "unexpected error: {error}"
        );

        store
            .cancel_review(board.id, &item.key, Some("retry"))
            .expect("cancel");
        start_test_review(&mut store, board.id, &item.key);
    }

    #[test]
    fn leaving_review_cancels_the_pending_round() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "move away");
        start_test_review(&mut store, board.id, &item.key);

        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("changes requested");
        let review = store.current_review(item.id).unwrap().unwrap();
        assert_eq!(review.state, ReviewState::Cancelled);
    }

    #[test]
    fn a_finished_round_from_an_earlier_review_visit_is_not_current() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "rework after rejection");
        start_test_review(&mut store, board.id, &item.key);
        store
            .finish_review(
                board.id,
                &item.key,
                ReviewVerdict::Rejected,
                Some("missing tests"),
                "secret-token",
                false,
                &[],
            )
            .expect("reject");

        // Request changes and send the item back through the flow. Coming back
        // to Review must not resurrect the rejection before a new round starts.
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("changes requested");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("back to ready");
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("restart");
        store
            .move_item(board.id, &item.key, Status::Review)
            .expect("finish work");

        assert!(store.current_review(item.id).unwrap().is_none());
        assert!(
            !store
                .current_reviews(board.id)
                .unwrap()
                .contains_key(&item.id)
        );
        // The old round is still available as history.
        assert_eq!(store.reviews_for_item(item.id).unwrap().len(), 1);

        let review = start_test_review(&mut store, board.id, &item.key);
        let current = store.current_review(item.id).unwrap().expect("new round");
        assert_eq!(current.id, review.id);
        assert_eq!(store.reviews_for_item(item.id).unwrap().len(), 2);
    }

    #[test]
    fn a_finalize_from_an_earlier_review_visit_is_not_current() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "reopened after finalize");
        start_test_finalize(&mut store, board.id, &item.key);
        store
            .finish_finalize(board.id, &item.key, "finalize-token", Some("merged"), None)
            .expect("finish");

        // Reopening a Done item and returning it to Review starts a new visit.
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("reopen");
        store
            .move_item(board.id, &item.key, Status::Review)
            .expect("back to review");

        assert!(store.current_finalize(item.id).unwrap().is_none());
        assert!(
            !store
                .current_finalizes(board.id)
                .unwrap()
                .contains_key(&item.id)
        );
        assert_eq!(store.finalizes_for_item(item.id).unwrap().len(), 1);
    }

    #[test]
    fn a_disappeared_reviewer_aborts_the_pending_round() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "gone reviewer");
        start_test_review(&mut store, board.id, &item.key);

        // Backdate the request so the settle grace has elapsed.
        store
            .conn
            .execute(
                "UPDATE item_review SET requested_at = '2026-01-01T00:00:00Z' WHERE item_id = ?1",
                [item.id],
            )
            .expect("backdate review");

        let aborted = store
            .abort_stale_reviews(board.id, &[])
            .expect("abort stale");
        assert_eq!(aborted, vec![item.key.clone()]);
        let review = store.current_review(item.id).unwrap().unwrap();
        assert_eq!(review.state, ReviewState::Cancelled);
        assert_eq!(review.note.as_deref(), Some("reviewer exited"));

        let events = store.events_for_item(item.id).expect("events");
        assert!(events.iter().any(|event| event.kind == "review_aborted"));
    }

    #[test]
    fn requesting_a_review_requires_review_status() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("not ready for review", None), None)
            .expect("item");

        let error = store
            .start_review(NewReview {
                board_id: board.id,
                key: &item.key,
                reviewer_agent: "review-s-1",
                reviewer_pane: None,
                reviewer_workspace: None,
                reviewer_tab: None,
                token: "t",
                base_ref: None,
                head_ref: None,
            })
            .expect_err("backlog item must not be reviewable");
        assert!(
            matches!(error, StoreError::ItemNotInReview(Status::Backlog)),
            "unexpected error: {error}"
        );
    }

    fn start_test_finalize(store: &mut Store, board_id: i64, key: &str) -> ItemFinalize {
        store
            .start_finalize(NewFinalize {
                board_id,
                key,
                agent: "finalize-s-1",
                pane_id: Some("w20:p1"),
                workspace_id: Some("w20"),
                tab_id: Some("w20:t1"),
                token: "finalize-token",
                base_ref: Some("main"),
                head_ref: Some("scrum/demo/s-1"),
                worktree_path: Some("/tmp/wt-s-1"),
                source_checkout: Some("/tmp/repo"),
            })
            .expect("start finalize")
    }

    #[test]
    fn finalize_moves_to_done_and_clears_the_implementation_link() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "finalize me");
        start_test_finalize(&mut store, board.id, &item.key);

        let outcome = store
            .finish_finalize(board.id, &item.key, "finalize-token", Some("merged"), None)
            .expect("finish");
        assert_eq!(outcome.finalize.state, FinalizeState::Completed);
        assert_eq!(outcome.item.status, Status::Done);
        assert!(outcome.item.completed_at.is_some());
        assert!(outcome.item.workspace_id.is_none());
        assert!(outcome.item.tab_id.is_none());
        assert!(outcome.item.pane_id.is_none());
        assert!(outcome.item.agent_name.is_none());

        let events = store.events_for_item(item.id).expect("events");
        assert!(
            events.iter().any(|event| event.kind == "finalized"),
            "missing finalized event: {events:?}"
        );
    }

    #[test]
    fn finished_finalizes_expose_their_tab_until_cleared() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "cleanup finalize");
        let finalize = start_test_finalize(&mut store, board.id, &item.key);
        store
            .finish_finalize(board.id, &item.key, "finalize-token", None, None)
            .expect("finish");

        let open = store.finalizes_with_open_tabs(board.id).expect("open tabs");
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].tab_id.as_deref(), Some("w20:t1"));

        store.clear_finalize_tab(finalize.id).expect("clear tab");
        assert!(store.finalizes_with_open_tabs(board.id).unwrap().is_empty());
    }

    #[test]
    fn finalize_requires_the_token_and_a_pending_round() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "token finalize");
        start_test_finalize(&mut store, board.id, &item.key);

        let error = store
            .finish_finalize(board.id, &item.key, "wrong", None, None)
            .expect_err("wrong token");
        assert!(
            matches!(error, StoreError::FinalizeTokenMismatch(_)),
            "unexpected error: {error}"
        );
        assert_eq!(
            store.current_finalize(item.id).unwrap().unwrap().state,
            FinalizeState::Pending
        );

        store
            .fail_finalize(board.id, &item.key, "finalize-token", Some("tests failed"))
            .expect("fail");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::Review);
        assert_eq!(
            store.current_finalize(item.id).unwrap().unwrap().state,
            FinalizeState::Failed
        );
        let error = store
            .finish_finalize(board.id, &item.key, "finalize-token", None, None)
            .expect_err("no pending after failure");
        assert!(
            matches!(error, StoreError::FinalizeNotFound(_)),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn a_pending_review_blocks_finalize_start() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "review owns it");
        start_test_review(&mut store, board.id, &item.key);

        let error = store
            .start_finalize(NewFinalize {
                board_id: board.id,
                key: &item.key,
                agent: "finalize-s-1",
                pane_id: None,
                workspace_id: None,
                tab_id: None,
                token: "t",
                base_ref: None,
                head_ref: None,
                worktree_path: None,
                source_checkout: None,
            })
            .expect_err("review must finish first");
        assert!(
            matches!(error, StoreError::PendingReviewBlocksFinalize(_)),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn leaving_review_cancels_the_pending_finalize() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "move away from finalize");
        start_test_finalize(&mut store, board.id, &item.key);

        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("changes requested");
        assert_eq!(
            store.current_finalize(item.id).unwrap().unwrap().state,
            FinalizeState::Cancelled
        );
    }

    #[test]
    fn a_pending_finalize_blocks_review_start() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "finalize owns it");
        start_test_finalize(&mut store, board.id, &item.key);

        let error = store
            .start_review(NewReview {
                board_id: board.id,
                key: &item.key,
                reviewer_agent: "review-s-1",
                reviewer_pane: None,
                reviewer_workspace: None,
                reviewer_tab: None,
                token: "t",
                base_ref: None,
                head_ref: None,
            })
            .expect_err("finalize must finish first");
        assert!(
            matches!(error, StoreError::PendingFinalizeBlocksReview(_)),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn a_disappeared_finalizer_aborts_the_pending_round() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "gone finalizer");
        start_test_finalize(&mut store, board.id, &item.key);

        store
            .conn
            .execute(
                "UPDATE item_finalize SET requested_at = '2026-01-01T00:00:00Z' WHERE item_id = ?1",
                [item.id],
            )
            .expect("backdate finalize");

        let aborted = store
            .abort_stale_finalizes(board.id, &[])
            .expect("abort stale");
        assert_eq!(aborted, vec![item.key.clone()]);
        let finalize = store.current_finalize(item.id).unwrap().unwrap();
        assert_eq!(finalize.state, FinalizeState::Cancelled);
        assert_eq!(finalize.note.as_deref(), Some("finalizer exited"));
        let events = store.events_for_item(item.id).expect("events");
        assert!(events.iter().any(|event| event.kind == "finalize_aborted"));
    }
}
