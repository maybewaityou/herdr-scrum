//! SQLite-backed persistence for boards, items, sprints and their history.
//!
//! The [`Store`] type is defined here; its operations are grouped by domain
//! in the child modules, each adding an `impl Store` block.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::Timestamp;
use rusqlite::{Connection, OpenFlags, TransactionBehavior};

use crate::store::migrations;

mod agent_tests;
mod agents;
mod asked_changes;
mod auto_review;
mod awaited;
mod base_branches;
mod boards;
mod change_requests;
mod checks;
mod completion;
mod copy;
mod delete_board;
mod dispatch_progress;
mod dispatch_queue;
mod dispatches;
mod error;
mod events;
mod facilitator;
mod finalize;
mod finished_elsewhere;
mod focus_requests;
mod follow_ups;
mod goals;
mod hand_over;
mod herdr_runs;
mod hub;
mod items;
mod joined_boards;
mod leftovers;
mod machine_aliases;
mod machine_choice;
mod machine_colors;
mod machine_commits;
mod machines;
mod merge_ahead;
mod merge_queue;
mod messages;
mod metrics;
mod prompts;
mod received;
mod refine;
mod relations;
mod report_attempts;
mod restore;
mod reviews;
mod rework;
mod rework_elsewhere;
mod said_away;
mod saved_progress;
mod sent_progress;
mod sessions;
mod shared_boards;
mod shown_agents;
mod shown_queue;
mod sprint_close;
mod sprint_documents;
mod sprint_plan;
mod sprints;
mod start_queue;
mod started_here;
mod steps;
mod take_back;
mod told_agents;
mod transitions;
mod turns;
mod upgrade_backup;
mod waiting;

#[cfg(test)]
mod test_support;
#[cfg(test)]
mod upgrading;

pub use self::agent_tests::Tester;
pub use self::agents::{AgentStateUpdate, AgentSyncChange, RecordedAgent};
pub use self::auto_review::{FirstStep, NextStep, TakeOver, Unmerged};
pub use self::completion::{IncomingReport, NewReport, RecordedReport};
pub use self::dispatch_progress::Starting;
pub use self::error::StoreError;
pub use self::finalize::{FinalizeOutcome, NewFinalize};
pub use self::focus_requests::FocusedDispatch;
pub use self::hand_over::{HandOver, NotThere, WentOn, WorkGoesOn};
pub use self::herdr_runs::{
    HerdrRun, IdOf, RecordedId, SeenAgent, SeenWorkspace, SeenWorkspaces, original_id, workspace_of,
};
pub use self::items::{ItemFilter, ReorderTarget};
pub use self::joined_boards::NewJoin;
pub use self::leftovers::AgentPane;
pub use self::machines::AtWork;
pub use self::merge_ahead::{AheadAgent, BuiltOn, NewMergeAhead};
pub use self::merge_queue::NewMerge;
pub use self::messages::Handling;
pub use self::metrics::{CycleTime, ItemTiming};
pub use self::prompts::ReceivedPrompt;
pub use self::relations::{DependencyRule, ItemDependency, dependency_rule};
pub use self::restore::RestorePayload;
pub use self::reviews::{EntryVerdicts, NewReview};
pub use self::rework::{NewAgentLink, NewRework};
pub use self::rework_elsewhere::{LastRework, OpenRework, ReceivedRework};
pub use self::said_away::{ItemHere, Told};
pub use self::saved_progress::{ArrivedProgress, ProgressElsewhere};
pub use self::sent_progress::{DueProgress, KnownProgress};
pub use self::sprint_close::SprintCloseSummary;
pub use self::sprint_plan::{PlanDependency, PlanItemRef, ReusedItem, SprintPlanWrite};
pub use self::sprints::{SprintEdit, SprintFilter};
pub use self::start_queue::{NewQueuedStart, NewStarts, StartAt};
pub use self::take_back::ItemElsewhere;
#[cfg(test)]
pub use self::test_support::{
    StoredColumn, board_with_every_column, columns_of_board, connect_to_sample_hub,
    dispatched_to_mini, link_in_session, rate_hard, received_from_mac,
};

/// How long to wait for another process that holds the database.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// The tab of a finished step of an item, which nobody uses any more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnusedTab {
    /// What the tab was opened for.
    pub id: i64,
    pub item_id: i64,
    pub workspace_id: Option<String>,
    pub tab_id: String,
}

/// What has been written in the database by some moment, see [`Store::written`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Written {
    by_others: i64,
    here: u64,
}

pub struct Store {
    conn: Connection,
    path: Option<PathBuf>,
    copies: copy::Remembered,
    /// See [`Self::is_copy`].
    is_copy: bool,
}

fn parse_rfc3339(value: &str) -> Option<Timestamp> {
    value.parse::<Timestamp>().ok()
}

fn now_rfc3339() -> String {
    rfc3339(Timestamp::now())
}

/// In this form, comparing two as text compares the times.
fn rfc3339(at: Timestamp) -> String {
    at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn clean_text(text: Option<&str>) -> Option<String> {
    text.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_string())
}

impl Store {
    /// Open the database at `path`, creating or upgrading it if necessary.
    ///
    /// An upgrade cannot be undone, so it only starts once the database has
    /// been backed up next to it.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        if migrations::is_current(&conn)? {
            return Self::from_conn(conn, Some(path.to_path_buf()));
        }

        // Processes that migrate at the same time would each run every step.
        // SQLite's own lock cannot cover all steps: some of them commit, and
        // rebuilding a table switches foreign keys off, which only works
        // outside a transaction. The version is read again under the lock, so
        // whoever had to wait finds nothing left to back up or migrate.
        let lock = File::create(path.with_extension("migrate.lock"))?;
        lock.lock()?;
        let version = migrations::schema_version(&conn)?;
        // Version 0 is a database that was only just created.
        let upgrades = version > 0 && !migrations::is_current(&conn)?;
        if upgrades {
            upgrade_backup::create(&conn, path, version)?;
        }
        let store = Self::from_conn(conn, Some(path.to_path_buf()))?;
        if upgrades {
            // Only now: retries of an upgrade that keeps failing must not push
            // out the backup from before the first attempt.
            upgrade_backup::prune(path);
        }
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        Self::from_conn(conn, None)
    }

    /// Open the database in the plugin's state directory.
    ///
    /// Opening migrates the schema, and the installed release may not know the
    /// new one. A debug build therefore never opens the live board by default.
    pub fn open_default() -> Result<Self, StoreError> {
        Self::open(&Self::default_path()?)
    }

    /// Open the database in the plugin's state directory for a command that only
    /// reads. If there is none yet, nothing is created: an empty one in memory takes
    /// its place. An older one is upgraded, because it cannot be read otherwise.
    pub fn open_default_for_reading() -> Result<Self, StoreError> {
        let path = Self::default_path()?;
        if path.exists() {
            Self::open(&path)
        } else {
            Self::open_in_memory()
        }
    }

    /// Open the database in the plugin's state directory only to look
    /// something up: it is neither created nor upgraded. `None` if there is
    /// none yet.
    pub fn open_default_read_only() -> Result<Option<Self>, StoreError> {
        let path = Self::default_path()?;
        if !path.exists() {
            return Ok(None);
        }
        let conn = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        Ok(Some(Self {
            conn,
            path: Some(path),
            copies: copy::Remembered::default(),
            is_copy: false,
        }))
    }

    fn default_path() -> Result<PathBuf, StoreError> {
        let path = crate::config::db_path();
        if cfg!(debug_assertions) && !crate::config::state_dir_is_set() {
            return Err(StoreError::LiveBoardInDebugBuild(path));
        }
        Ok(path)
    }

    fn from_conn(
        #[cfg_attr(not(test), expect(unused_mut))] mut conn: Connection,
        path: Option<PathBuf>,
    ) -> Result<Self, StoreError> {
        conn.busy_timeout(BUSY_TIMEOUT)?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        // WAL is a best effort: in-memory databases do not support it.
        let _ = conn.execute_batch("PRAGMA journal_mode = WAL;");
        #[cfg(test)]
        test_support::fill_if_new(&mut conn)?;
        migrations::migrate(&conn)?;
        Ok(Self {
            conn,
            path,
            copies: copy::Remembered::default(),
            is_copy: false,
        })
    }

    /// Whether this is a copy of the board of another Machine. That one has written down what only
    /// its Herdr and its processes know, and those of this computer say nothing about the board.
    pub fn is_copy(&self) -> bool {
        self.is_copy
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

    /// Have all that `read` reads from this store be from one moment, whatever other processes
    /// write in the meantime. They do not have to wait for it. It must not write anything.
    pub fn at_one_moment<T>(
        &self,
        read: impl FnOnce(&Self) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        // Its first query takes the snapshot, and dropping it ends that.
        let _snapshot = self.conn.unchecked_transaction()?;
        read(self)
    }

    /// A number that changes once another connection has committed a write. The
    /// writes of this store leave it as it is. Only values from the same store can
    /// be compared.
    pub fn data_version(&self) -> Result<i64, StoreError> {
        Ok(self
            .conn
            .query_row("PRAGMA data_version", [], |row| row.get(0))?)
    }

    /// The same value for as long as nobody writes, neither another connection nor this store. Only
    /// values from the same store can be compared.
    pub fn written(&self) -> Result<Written, StoreError> {
        Ok(Written {
            by_others: self.data_version()?,
            here: self.conn.total_changes(),
        })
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

    use crate::domain::{EventKind, ItemKind, NewItem, Status};
    use crate::store::migrations;
    use crate::store::sqlite::delete_board::tests::{board_with_everything, contents};
    use crate::store::sqlite::test_support::*;

    #[test]
    fn what_others_write_meanwhile_is_not_read_at_one_moment() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("scrum.db");
        let mut store = Store::open(&path).expect("open");
        let board = board(&mut store);
        let mut other = Store::open(&path).expect("open again");
        let mut add = |title: &str| {
            let item = other.create_item(board.id, &new_item(title, None), None);
            item.expect("they do not have to wait").id
        };
        let first = add("first");

        let (items, later) = store
            .at_one_moment(|store| {
                let items = store.events_for_board(board.id)?;
                add("second");
                Ok((items, store.events_for_board(board.id)?))
            })
            .expect("read");

        for read in [items, later] {
            assert_eq!(read.into_keys().collect::<Vec<_>>(), [first]);
        }
        let now = store.events_for_board(board.id).expect("read again");
        assert_eq!(now.len(), 2);
    }

    #[test]
    fn every_event_kind_literal_in_store_sql_is_known() {
        // Event inserts that spell the kind inside the SQL text must use a
        // kind `EventKind` knows, so reports and the UI can rely on it.
        // Every file of the store, so a new submodule cannot slip past.
        const SOURCES: &[&str] = &[
            include_str!("mod.rs"),
            include_str!("agents.rs"),
            include_str!("auto_review.rs"),
            include_str!("boards.rs"),
            include_str!("checks.rs"),
            include_str!("completion.rs"),
            include_str!("copy.rs"),
            include_str!("delete_board.rs"),
            include_str!("dispatches.rs"),
            include_str!("dispatch_progress.rs"),
            include_str!("dispatch_queue.rs"),
            include_str!("error.rs"),
            include_str!("events.rs"),
            include_str!("finalize.rs"),
            include_str!("merge_queue.rs"),
            include_str!("follow_ups.rs"),
            include_str!("goals.rs"),
            include_str!("hub.rs"),
            include_str!("items.rs"),
            include_str!("joined_boards.rs"),
            include_str!("machine_commits.rs"),
            include_str!("machines.rs"),
            include_str!("messages.rs"),
            include_str!("metrics.rs"),
            include_str!("received.rs"),
            include_str!("relations.rs"),
            include_str!("restore.rs"),
            include_str!("reviews.rs"),
            include_str!("rework.rs"),
            include_str!("shared_boards.rs"),
            include_str!("sprint_close.rs"),
            include_str!("sprint_plan.rs"),
            include_str!("sprints.rs"),
            include_str!("start_queue.rs"),
            include_str!("transitions.rs"),
            include_str!("turns.rs"),
            include_str!("upgrade_backup.rs"),
            include_str!("waiting.rs"),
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

    /// Their lock would slow the unit tests down; see `.cargo/config.toml`.
    #[test]
    fn sqlite_is_built_without_memory_statistics() {
        let store = Store::open_in_memory().expect("store");
        let off: bool = store
            .conn
            .query_row(
                "SELECT sqlite_compileoption_used('DEFAULT_MEMSTATUS=0')",
                [],
                |row| row.get(0),
            )
            .expect("compile options");
        assert!(off, "LIBSQLITE3_FLAGS of .cargo/config.toml did not apply");
    }

    #[test]
    fn migrates_v1_databases_to_shared_workspace_columns() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("v1.db");
        v1_database(&path);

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
        forbid_infra(&store);
        forbid(&store, "auto_review", "'checking_quota',");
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
    fn migration_v30_keeps_the_shared_workspaces() {
        let mut store = store();
        let board = board(&mut store);
        store.get_or_create_board("other", "Other", None).unwrap();
        store
            .conn
            .execute_batch(
                "UPDATE board SET workspace_id = 'w9' WHERE slug = 'demo';
                 DROP TABLE board_workspace;
                 PRAGMA user_version = 29;",
            )
            .expect("downgrade");

        migrations::migrate(&store.conn).expect("migrate");

        let workspaces: Vec<Option<String>> = store
            .list_boards()
            .unwrap()
            .into_iter()
            .map(|board| board.workspace_id)
            .collect();
        assert_eq!(workspaces, [Some("w9".to_string()), None]);
        assert!(store.claim_board_workspace(board.id, "w9").unwrap());
    }

    /// Go back to v56, which has no kind `infra`.
    fn forbid_infra(store: &Store) {
        forbid(store, "item", "'infra',");
        let version = store.conn.pragma_update(None, "user_version", 56);
        version.expect("downgrade");
    }

    /// Take a `value` out of the constraint of a `table`, as it was before some version.
    fn forbid(store: &Store, table: &str, value: &str) {
        let old = "UPDATE sqlite_schema SET sql = replace(sql, ?1, '')
                   WHERE name = ?2 AND instr(sql, ?1)";
        store
            .conn
            .execute_batch("PRAGMA writable_schema = ON")
            .expect("allow it");
        let changed = store.conn.execute(old, [value, table]);
        assert_eq!(changed.expect("the old constraint"), 1);
        store
            .conn
            .execute_batch("PRAGMA writable_schema = RESET")
            .expect("downgrade");
    }

    #[test]
    fn migration_v66_adds_the_kind_of_every_reviewer_there_was() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("scrum.db");
        let mut store = Store::open(&path).expect("open");
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "work");
        let asking = store.start_auto_review(item.id, Some("abc"), FirstStep::Asking);
        let asking = asking.expect("start");
        let round = start_test_review_for(&mut store, board.id, &item.key, Some(asking.id));
        forbid(&store, "auto_review", "'checking_quota',");
        store
            .conn
            .execute_batch(
                "ALTER TABLE item_review DROP COLUMN agent_kind;
                 ALTER TABLE item_review DROP COLUMN instead_of_json;
                 PRAGMA user_version = 63;",
            )
            .expect("downgrade");
        let check_quota = "UPDATE auto_review SET step = 'checking_quota'";
        store.conn.execute(check_quota, []).expect_err("not in v63");
        drop(store);

        let store = Store::open(&path).expect("upgrade");

        let upgraded = store.review_by_id(round.id).expect("look up");
        let upgraded = upgraded.expect("kept");
        assert_eq!(upgraded.agent_kind.as_deref(), Some("claude"));
        assert_eq!(upgraded.instead_of, None);
        let review = store.current_auto_review(item.id).unwrap().expect("kept");
        assert_eq!(review.commit.as_deref(), Some("abc"));
        store.conn.execute(check_quota, []).expect("a step of v66");
        let second = store.conn.execute(
            "INSERT INTO auto_review (item_id, requested_at) VALUES (?1, '')",
            [item.id],
        );
        second.expect_err("only one is current");
    }

    #[test]
    fn migration_v57_allows_infra_and_keeps_everything_there_is() {
        let schema = |store: &Store| -> Vec<String> {
            let sql = "SELECT concat_ws(' ', type, name, tbl_name, sql) FROM sqlite_schema
                       ORDER BY type, name";
            let mut stmt = store.conn.prepare(sql).expect("prepare");
            let rows = stmt.query_map([], |row| row.get(0)).expect("query");
            rows.collect::<Result<_, _>>().expect("schema")
        };
        let new = NewItem {
            kind: ItemKind::Infra,
            ..new_item("faster builds", None)
        };
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("scrum.db");
        let mut store = Store::open(&path).expect("open");
        board_with_everything(&mut store, "other");
        let board = board_with_everything(&mut store, "demo");
        forbid_infra(&store);
        let refused = store.create_item(board.id, &new, None);
        assert!(refused.unwrap_err().to_string().contains("CHECK"));
        let (rows, tables) = (contents(&store), schema(&store));
        drop(store);

        let mut store = Store::open(&path).expect("upgrade");
        let version = migrations::schema_version(&store.conn).expect("version");
        assert_eq!(version, migrations::SCHEMA_VERSION);
        assert_eq!(contents(&store), rows);
        // Every index is there, and the constraint is all that has changed.
        let upgraded = schema(&store);
        assert_ne!(upgraded, tables);
        let without = |sql: &String| sql.replace("'infra',", "");
        assert_eq!(upgraded.iter().map(without).collect::<Vec<_>>(), tables);
        let number = |sql: &str| -> i64 {
            let number = store.conn.query_row(sql, [], |row| row.get(0));
            number.expect(sql)
        };
        assert_eq!(number("SELECT count(*) FROM pragma_foreign_key_check"), 0);
        assert_eq!(number("PRAGMA foreign_keys"), 1);

        let item = store.create_item(board.id, &new, None).expect("create");
        assert_eq!(item.kind, ItemKind::Infra);
        // The copy for other Machines has it as well.
        let copy = store.copy_of_board(board.id).expect("copy");
        let copy = Store::open_copy(&copy.database).expect("open the copy");
        let copied = copy.get_item(board.id, &item.key).expect("get");
        assert_eq!(copied.expect("the item").kind, ItemKind::Infra);
    }

    #[test]
    fn migration_v26_keeps_the_automatic_reviews_there_are() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "work");
        store
            .start_auto_review(item.id, Some("abc"), FirstStep::Asking)
            .expect("start");
        // What v25 had. SQLite cannot change a CHECK, so the table is made anew.
        let table: String = store
            .conn
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE name = 'auto_review'",
                [],
                |row| row.get(0),
            )
            .expect("table");
        let old = table
            .replacen("auto_review", "auto_review_old", 1)
            .replace("'checking_quota',", "")
            .replace("'accepting',", "");
        assert_ne!(old, table.replacen("auto_review", "auto_review_old", 1));
        store
            .conn
            .execute_batch(&format!(
                "{old};
                 INSERT INTO auto_review_old SELECT * FROM auto_review;
                 DROP TABLE auto_review;
                 ALTER TABLE auto_review_old RENAME TO auto_review;
                 CREATE UNIQUE INDEX one_current_auto_review
                   ON auto_review(item_id) WHERE superseded_at IS NULL;
                 ALTER TABLE item_review DROP COLUMN head_commit;
                 ALTER TABLE item_finalize DROP COLUMN reviewed_commit;
                 PRAGMA user_version = 25;"
            ))
            .expect("downgrade");
        let accept = "UPDATE auto_review SET step = 'accepting'";
        store.conn.execute(accept, []).expect_err("not in v25");

        migrations::migrate(&store.conn).expect("migrate");

        let review = store.current_auto_review(item.id).unwrap().expect("kept");
        assert_eq!(review.commit.as_deref(), Some("abc"));
        assert!(review.is_waiting());
        store.conn.execute(accept, []).expect("a step of v26");
        let round = start_test_review(&mut store, board.id, &item.key);
        assert_eq!(round.commit, None);
        let second = store.conn.execute(
            "INSERT INTO auto_review (item_id, requested_at) VALUES (?1, '')",
            [item.id],
        );
        second.expect("the review of a human ended the first one");
        let third = store.conn.execute(
            "INSERT INTO auto_review (item_id, requested_at) VALUES (?1, '')",
            [item.id],
        );
        third.expect_err("only one is current");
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
                        migrate_every_step();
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
