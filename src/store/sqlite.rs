use std::collections::HashMap;
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use chrono::{Days, Local, SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;

use super::migrations;
use crate::domain::{
    BlockedBy, Board, DomainError, Item, ItemEvent, ItemKind, NewItem, Sprint, SprintState, Status,
    TransitionError, ensure_transition,
};

const ITEM_COLUMNS: &str = "id, board_id, key, kind, title, description, acceptance, status, \
                            priority, points, sprint_id, workspace_id, pane_id, agent_name, \
                            blocked_by, labels, external_ref, created_at, updated_at, completed_at";

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        Self::from_conn(conn)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        Self::from_conn(conn)
    }

    pub fn open_default() -> Result<Self, StoreError> {
        Self::open(&crate::config::db_path())
    }

    fn from_conn(conn: Connection) -> Result<Self, StoreError> {
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        // WAL is a best effort: in-memory databases do not support it.
        let _ = conn.execute_batch("PRAGMA journal_mode = WAL;");
        migrations::migrate(&conn)?;
        Ok(Self { conn })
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

    pub fn board_by_slug(&self, slug: &str) -> Result<Option<Board>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, slug, name, repo_root, created_at, archived_at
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
                "SELECT id, slug, name, repo_root, created_at, archived_at
                 FROM board WHERE id = ?1",
                [id],
                map_board,
            )
            .optional()?)
    }

    pub fn board_by_slug_or_id(&self, value: &str) -> Result<Option<Board>, StoreError> {
        if let Ok(id) = value.parse::<i64>()
            && let Some(board) = self.board_by_id(id)?
        {
            return Ok(Some(board));
        }
        self.board_by_slug(value)
    }

    pub fn list_boards(&self) -> Result<Vec<Board>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, slug, name, repo_root, created_at, archived_at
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

        let tx = self.conn.transaction()?;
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
                sprint_id, workspace_id, pane_id, agent_name, blocked_by, labels, external_ref,
                created_at, updated_at, completed_at)
             VALUES
               (?1, ?2, ?3, ?4, ?5, ?6, 'backlog', ?7, ?8,
                ?9, ?10, ?11, ?12, NULL, ?13, NULL,
                ?14, ?14, NULL)",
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
                new.agent_name.as_deref(),
                labels,
                now,
            ],
        )?;
        let id = tx.last_insert_rowid();

        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, 'created', NULL, 'backlog', ?3)",
            params![id, now, new.title.trim()],
        )?;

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
             ORDER BY priority ASC, id ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params![board_id, status, sprint_mode, current_sprint_id],
            map_item,
        )?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row?);
        }
        Ok(items)
    }

    pub fn move_item(&mut self, board_id: i64, key: &str, to: Status) -> Result<Item, StoreError> {
        let tx = self.conn.transaction()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        ensure_transition(item.status, to)?;

        let now = now_rfc3339();
        let blocked_by = (to == Status::Blocked).then_some(BlockedBy::Human.as_str());
        let completed_at = (to == Status::Done).then(|| now.clone());

        tx.execute(
            "UPDATE item
             SET status = ?1, blocked_by = ?2, completed_at = ?3, updated_at = ?4
             WHERE id = ?5",
            params![to.as_str(), blocked_by, completed_at, now, item.id],
        )?;
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, 'moved', ?3, ?4, NULL)",
            params![item.id, now, item.status.as_str(), to.as_str()],
        )?;

        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    pub fn start_sprint(
        &mut self,
        board_id: i64,
        name: &str,
        days: u32,
        goal: Option<&str>,
    ) -> Result<Sprint, StoreError> {
        if !(1..=90).contains(&days) {
            return Err(StoreError::InvalidSprintDays(days));
        }
        if let Some(active) = self.current_sprint(board_id)? {
            return Err(StoreError::ActiveSprintExists(active.name));
        }

        let today = Local::now().date_naive();
        let ends = today
            .checked_add_days(Days::new(u64::from(days - 1)))
            .ok_or(StoreError::InvalidSprintDays(days))?;
        let now = now_rfc3339();

        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO sprint
               (board_id, name, goal, starts_on, ends_on, state, velocity_points,
                created_at, closed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'active', NULL, ?6, NULL)",
            params![
                board_id,
                name,
                goal,
                today.format("%Y-%m-%d").to_string(),
                ends.format("%Y-%m-%d").to_string(),
                now,
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;

        self.sprint_by_id(id)?
            .ok_or_else(|| StoreError::NoActiveSprint(board_id))
    }

    pub fn current_sprint(&self, board_id: i64) -> Result<Option<Sprint>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, board_id, name, goal, starts_on, ends_on, state,
                        velocity_points, created_at, closed_at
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
                        velocity_points, created_at, closed_at
                 FROM sprint WHERE id = ?1",
                [id],
                map_sprint,
            )
            .optional()?)
    }

    pub fn close_sprint(&mut self, board_id: i64) -> Result<SprintCloseSummary, StoreError> {
        let tx = self.conn.transaction()?;
        let sprint = tx
            .query_row(
                "SELECT id, board_id, name, goal, starts_on, ends_on, state,
                        velocity_points, created_at, closed_at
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

        let carryover: Vec<(i64, String, String)> = {
            let mut stmt = tx.prepare(
                "SELECT id, key, status FROM item
                 WHERE sprint_id = ?1 AND status NOT IN ('done', 'cancelled')",
            )?;
            let rows = stmt.query_map([sprint.id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        let now = now_rfc3339();
        let mut carryover_keys = Vec::new();
        for (item_id, key, status) in carryover {
            tx.execute(
                "UPDATE item
                 SET sprint_id = NULL, status = 'backlog', blocked_by = NULL, updated_at = ?1
                 WHERE id = ?2",
                params![now, item_id],
            )?;
            tx.execute(
                "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
                 VALUES (?1, ?2, 'sprint_closed', ?3, 'backlog', ?4)",
                params![item_id, now, status, sprint.name],
            )?;
            carryover_keys.push(key);
        }

        tx.execute(
            "UPDATE sprint
             SET state = 'closed', velocity_points = ?1, closed_at = ?2
             WHERE id = ?3",
            params![done_points, now, sprint.id],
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
            carryover_keys,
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
}

fn query_item(conn: &Connection, board_id: i64, key: &str) -> rusqlite::Result<Option<Item>> {
    conn.query_row(
        &format!("SELECT {ITEM_COLUMNS} FROM item WHERE board_id = ?1 AND key = ?2"),
        params![board_id, key],
        map_item,
    )
    .optional()
}

fn map_board(row: &Row<'_>) -> rusqlite::Result<Board> {
    Ok(Board {
        id: row.get("id")?,
        slug: row.get("slug")?,
        name: row.get("name")?,
        repo_root: row.get("repo_root")?,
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
        agent_name: row.get("agent_name")?,
        blocked_by,
        labels,
        external_ref: row.get("external_ref")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        completed_at: row.get("completed_at")?,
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

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ItemFilter {
    pub status: Option<Status>,
    pub sprint: SprintFilter,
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
    pub carryover_keys: Vec<String>,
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

    #[error("item not found: {0}")]
    ItemNotFound(String),

    #[error("no active sprint on board {0}")]
    NoActiveSprint(i64),

    #[error("an active sprint already exists: {0}")]
    ActiveSprintExists(String),

    #[error("sprint length must be 1..=90 days, got {0}")]
    InvalidSprintDays(u32),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        Store::open_in_memory().expect("in-memory store")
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
            workspace_id: None,
            pane_id: None,
            agent_name: None,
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
}
