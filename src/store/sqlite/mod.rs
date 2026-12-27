//! SQLite-backed persistence for boards, items, sprints and their history.
//!
//! The [`Store`] type is defined here; its operations are grouped by domain
//! in the child modules, each adding an `impl Store` block.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::Timestamp;
use rusqlite::{Connection, TransactionBehavior};

use crate::store::migrations;

mod agents;
mod boards;
mod completion;
mod error;
mod events;
mod facilitator;
mod finalize;
mod goals;
mod items;
mod metrics;
mod relations;
mod restore;
mod reviews;
mod rework;
mod sprint_close;
mod sprint_plan;
mod sprints;
mod transitions;

#[cfg(test)]
mod test_support;

pub use self::agents::{AgentStateUpdate, AgentSyncChange};
pub use self::error::StoreError;
pub use self::finalize::NewFinalize;
pub use self::items::{ItemEdit, ItemFilter, ReorderTarget};
pub use self::metrics::ItemTiming;
pub use self::relations::ItemDependency;
pub use self::restore::RestorePayload;
pub use self::reviews::NewReview;
pub use self::rework::{NewAgentLink, NewRework};
pub use self::sprint_close::SprintCloseSummary;
pub use self::sprints::{SprintEdit, SprintFilter};

/// How long to wait for another process that holds the database.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

pub struct Store {
    conn: Connection,
    path: Option<PathBuf>,
}

fn parse_rfc3339(value: &str) -> Option<Timestamp> {
    value.parse::<Timestamp>().ok()
}

fn now_rfc3339() -> String {
    Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn clean_text(text: Option<&str>) -> Option<String> {
    text.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_string())
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        // Processes that migrate at the same time would each run every step.
        // SQLite's own lock cannot cover all steps: some of them commit, and
        // rebuilding a table switches foreign keys off, which only works
        // outside a transaction. `migrate` reads the version again, so whoever
        // had to wait finds nothing left to do.
        let _lock = if migrations::is_current(&conn)? {
            None
        } else {
            let lock = File::create(path.with_extension("migrate.lock"))?;
            lock.lock()?;
            Some(lock)
        };
        Self::from_conn(conn, Some(path.to_path_buf()))
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        Self::from_conn(conn, None)
    }

    /// Open the database in the plugin's state directory.
    ///
    /// Opening migrates the schema, and the installed release may not know the
    /// new one. A debug build therefore never opens the live board by default.
    pub fn open_default() -> Result<Self, StoreError> {
        let path = crate::config::db_path();
        if cfg!(debug_assertions) && !crate::config::state_dir_is_set() {
            return Err(StoreError::LiveBoardInDebugBuild(path));
        }
        Self::open(&path)
    }

    fn from_conn(conn: Connection, path: Option<PathBuf>) -> Result<Self, StoreError> {
        conn.busy_timeout(BUSY_TIMEOUT)?;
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
}

#[cfg(test)]
mod tests {
    use super::*;

    use rusqlite::{Connection, params};

    use crate::domain::{EventKind, Status};
    use crate::store::migrations;
    use crate::store::sqlite::test_support::*;

    #[test]
    fn every_event_kind_literal_in_store_sql_is_known() {
        // Event inserts that spell the kind inside the SQL text must use a
        // kind `EventKind` knows, so reports and the UI can rely on it.
        // Every file of the store, so a new submodule cannot slip past.
        const SOURCES: &[&str] = &[
            include_str!("mod.rs"),
            include_str!("agents.rs"),
            include_str!("boards.rs"),
            include_str!("error.rs"),
            include_str!("events.rs"),
            include_str!("finalize.rs"),
            include_str!("goals.rs"),
            include_str!("items.rs"),
            include_str!("metrics.rs"),
            include_str!("relations.rs"),
            include_str!("restore.rs"),
            include_str!("reviews.rs"),
            include_str!("rework.rs"),
            include_str!("sprint_close.rs"),
            include_str!("sprint_plan.rs"),
            include_str!("sprints.rs"),
            include_str!("transitions.rs"),
        ];
        let source = SOURCES.concat();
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
        assert_eq!(item.base_branch, None, "nobody recorded where it started");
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
    fn a_new_database_can_be_opened_by_several_at_once() {
        for _ in 0..5 {
            let temp = tempfile::tempdir().expect("tempdir");
            let path = temp.path().join("scrum.db");
            let ready = std::sync::Barrier::new(8);

            std::thread::scope(|scope| {
                for _ in 0..8 {
                    scope.spawn(|| {
                        ready.wait();
                        let store = Store::open(&path).expect("open");
                        let version: i64 = store
                            .conn
                            .query_row("PRAGMA user_version", [], |row| row.get(0))
                            .expect("version");
                        assert_eq!(version, migrations::SCHEMA_VERSION);
                    });
                }
            });
        }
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
