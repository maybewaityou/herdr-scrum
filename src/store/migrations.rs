//! The schema of the database, and the steps that bring an older database up to it.
//!
//! Those up to v71 are in this file and frozen. Each later version has a file of its own, which
//! `versions!` lists.

use rusqlite::Connection;

#[cfg(test)]
mod tests;

/// Declare the module of each version, and collect them in [`VERSIONS`].
macro_rules! versions {
    ($($name:ident,)*) => {
        $(mod $name;)*
        const VERSIONS: &[Version] = &[
            $(Version { name: stringify!($name), upgrade: $name::upgrade }),*
        ];
    };
}

versions! {
    // Those after v71 in order, one per line: `v72,` is the one in `migrations/v72.rs`.
    v72,
    v73,
    v74,
    v75,
    v76,
    v77,
    v78,
    v79,
    v80,
    v81,
    v82,
}

/// The last version whose step is in this file.
const LAST_IN_THIS_FILE: i64 = 71;

/// The version that [`migrate`] brings a database to.
pub const SCHEMA_VERSION: i64 = last_number(VERSIONS);

/// A version of the schema that has a file of its own.
///
/// The `//!` comment there says what the version adds, and whether a backup, a restore and a copy
/// for other Machines have it.
struct Version {
    /// The name of its module, such as `v72`. The number is taken from it.
    name: &'static str,
    /// Bring a database there from the version before. [`migrate`] records the number afterwards.
    ///
    /// Some of it or all of it may have been done already, if an earlier attempt was interrupted
    /// or a test has put the database back to an older version. `add_columns`, `widen_check` and
    /// `IF NOT EXISTS` allow for that.
    ///
    /// This does not run in a transaction, because `widen_check` switches foreign keys off, which
    /// only works outside of one. Changes that belong together need a transaction of their own.
    upgrade: fn(&Connection) -> Result<(), rusqlite::Error>,
}

impl Version {
    const fn number(&self) -> i64 {
        let (_, number) = self.name.split_at(1);
        match i64::from_str_radix(number, 10) {
            Ok(number) => number,
            Err(_) => panic!("the module of a version is named after its number, such as `v72`"),
        }
    }
}

const fn last_number(versions: &[Version]) -> i64 {
    match versions.last() {
        Some(version) => version.number(),
        None => LAST_IN_THIS_FILE,
    }
}

pub fn schema_version(conn: &Connection) -> Result<i64, rusqlite::Error> {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
}

/// Whether `migrate` has nothing to do. A newer build may have gone further.
pub fn is_current(conn: &Connection) -> Result<bool, rusqlite::Error> {
    Ok(schema_version(conn)? >= SCHEMA_VERSION)
}

pub fn migrate(conn: &Connection) -> Result<(), rusqlite::Error> {
    migrate_through(conn, VERSIONS)
}

/// Take the steps of this file and then those of `later`, as far as the database does not have
/// them. If one fails, the database stays at the version before it, and the next attempt goes on
/// from there.
fn migrate_through(conn: &Connection, later: &[Version]) -> Result<(), rusqlite::Error> {
    let version = schema_version(conn)?;

    if version < 1 {
        conn.execute_batch(SCHEMA_V1)?;
        conn.pragma_update(None, "user_version", 1)?;
    }

    if version < 2 {
        conn.execute_batch(SCHEMA_V2)?;
        conn.pragma_update(None, "user_version", 2)?;
    }

    if version < 3 {
        conn.execute_batch(SCHEMA_V3)?;
        conn.pragma_update(None, "user_version", 3)?;
    }

    if version < 4 {
        conn.execute_batch(SCHEMA_V4)?;
        conn.pragma_update(None, "user_version", 4)?;
    }

    if version < 5 {
        conn.execute_batch(SCHEMA_V5)?;
        conn.pragma_update(None, "user_version", 5)?;
    }

    if version < 6 {
        conn.execute_batch(SCHEMA_V6)?;
        conn.pragma_update(None, "user_version", 6)?;
    }

    if version < 7 {
        conn.execute_batch(SCHEMA_V7)?;
        conn.pragma_update(None, "user_version", 7)?;
    }

    if version < 8 {
        conn.execute_batch(SCHEMA_V8)?;
        conn.pragma_update(None, "user_version", 8)?;
    }

    if version < 9 {
        conn.execute_batch(SCHEMA_V9)?;
        conn.pragma_update(None, "user_version", 9)?;
    }

    if version < 10 {
        conn.execute_batch(SCHEMA_V10)?;
        conn.pragma_update(None, "user_version", 10)?;
    }

    if version < 11 {
        conn.execute_batch(SCHEMA_V11)?;
        conn.pragma_update(None, "user_version", 11)?;
    }

    if version < 12 {
        conn.execute_batch(SCHEMA_V12)?;
        conn.pragma_update(None, "user_version", 12)?;
    }

    if version < 13 {
        conn.execute_batch(SCHEMA_V13)?;
        conn.pragma_update(None, "user_version", 13)?;
    }

    if version < 14 {
        conn.execute_batch(SCHEMA_V14)?;
        conn.pragma_update(None, "user_version", 14)?;
    }

    if version < 15 {
        conn.execute_batch(SCHEMA_V15)?;
        conn.pragma_update(None, "user_version", 15)?;
    }

    if version < 16 {
        add_columns(conn, SCHEMA_V16_COLUMNS)?;
        conn.pragma_update(None, "user_version", 16)?;
    }

    if version < 17 {
        widen_check(
            conn,
            "item",
            "CHECK(kind IN ('story','task','bug','spike'))",
            "CHECK(kind IN ('story','task','bug','spike','improvement'))",
        )?;
        add_columns(conn, SCHEMA_V17_COLUMNS)?;
        conn.pragma_update(None, "user_version", 17)?;
    }

    if version < 18 {
        conn.execute_batch(SCHEMA_V18)?;
        conn.pragma_update(None, "user_version", 18)?;
    }

    if version < 19 {
        widen_check(
            conn,
            "sprint",
            "CHECK(state IN ('planned','active','closed'))",
            "CHECK(state IN ('planned','active','closed','cancelled'))",
        )?;
        add_columns(conn, SCHEMA_V19_COLUMNS)?;
        conn.pragma_update(None, "user_version", 19)?;
    }

    if version < 20 {
        add_columns(conn, SCHEMA_V20_COLUMNS)?;
        conn.execute_batch(SCHEMA_V20)?;
        conn.pragma_update(None, "user_version", 20)?;
    }

    if version < 21 {
        add_columns(conn, SCHEMA_V21_COLUMNS)?;
        conn.pragma_update(None, "user_version", 21)?;
    }

    if version < 22 {
        conn.execute_batch(SCHEMA_V22)?;
        conn.pragma_update(None, "user_version", 22)?;
    }

    if version < 23 {
        conn.execute_batch(SCHEMA_V23)?;
        conn.pragma_update(None, "user_version", 23)?;
    }

    if version < 24 {
        add_columns(conn, SCHEMA_V24_COLUMNS)?;
        conn.pragma_update(None, "user_version", 24)?;
    }

    if version < 25 {
        add_columns(conn, SCHEMA_V25_COLUMNS)?;
        conn.execute_batch(SCHEMA_V25)?;
        conn.pragma_update(None, "user_version", 25)?;
    }

    if version < 26 {
        widen_check(
            conn,
            "auto_review",
            "CHECK(step IN ('checking','asking','reviewing','returning','approved','stopped'))",
            "CHECK(step IN ('checking','asking','reviewing','returning','accepting','approved','stopped'))",
        )?;
        add_columns(conn, SCHEMA_V26_COLUMNS)?;
        conn.pragma_update(None, "user_version", 26)?;
    }

    if version < 27 {
        add_columns(conn, SCHEMA_V27_COLUMNS)?;
        conn.pragma_update(None, "user_version", 27)?;
    }

    if version < 28 {
        add_columns(conn, SCHEMA_V28_COLUMNS)?;
        conn.pragma_update(None, "user_version", 28)?;
    }

    if version < 29 {
        add_columns(conn, SCHEMA_V29_COLUMNS)?;
        conn.execute(
            &format!("UPDATE item_event AS e SET by_human = 1 WHERE {BY_HUMAN_BEFORE_V29}"),
            [],
        )?;
        conn.pragma_update(None, "user_version", 29)?;
    }

    if version < 30 {
        conn.execute_batch(SCHEMA_V30)?;
        conn.pragma_update(None, "user_version", 30)?;
    }

    if version < 31 {
        conn.execute_batch(SCHEMA_V31)?;
        conn.pragma_update(None, "user_version", 31)?;
    }

    if version < 32 {
        widen_check(
            conn,
            "item_finalize",
            "CHECK(state IN ('pending','completed','failed','cancelled'))",
            "CHECK(state IN ('queued','pending','completed','failed','cancelled'))",
        )?;
        add_columns(conn, SCHEMA_V32_COLUMNS)?;
        conn.execute_batch(SCHEMA_V32)?;
        conn.pragma_update(None, "user_version", 32)?;
    }

    if version < 33 {
        conn.execute_batch(SCHEMA_V33)?;
        conn.pragma_update(None, "user_version", 33)?;
    }

    if version < 34 {
        conn.execute_batch(SCHEMA_V34)?;
        conn.pragma_update(None, "user_version", 34)?;
    }

    if version < 35 {
        add_columns(conn, SCHEMA_V35_COLUMNS)?;
        conn.pragma_update(None, "user_version", 35)?;
    }

    if version < 36 {
        conn.execute_batch(SCHEMA_V36)?;
        conn.pragma_update(None, "user_version", 36)?;
    }

    if version < 37 {
        conn.execute_batch(SCHEMA_V37)?;
        conn.pragma_update(None, "user_version", 37)?;
    }

    if version < 38 {
        add_columns(conn, SCHEMA_V38_COLUMNS)?;
        conn.pragma_update(None, "user_version", 38)?;
    }

    if version < 39 {
        conn.execute_batch(SCHEMA_V39)?;
        conn.pragma_update(None, "user_version", 39)?;
    }

    if version < 40 {
        add_columns(conn, SCHEMA_V40_COLUMNS)?;
        conn.execute_batch(SCHEMA_V40)?;
        conn.pragma_update(None, "user_version", 40)?;
    }

    if version < 41 {
        conn.execute_batch(SCHEMA_V41)?;
        conn.pragma_update(None, "user_version", 41)?;
    }

    if version < 42 {
        conn.execute_batch(SCHEMA_V42)?;
        conn.pragma_update(None, "user_version", 42)?;
    }

    if version < 43 {
        add_columns(conn, SCHEMA_V43_COLUMNS)?;
        conn.pragma_update(None, "user_version", 43)?;
    }

    if version < 44 {
        add_columns(conn, SCHEMA_V44_COLUMNS)?;
        conn.pragma_update(None, "user_version", 44)?;
    }

    if version < 45 {
        add_columns(conn, SCHEMA_V45_COLUMNS)?;
        conn.pragma_update(None, "user_version", 45)?;
    }

    if version < 46 {
        conn.execute_batch(SCHEMA_V46)?;
        conn.pragma_update(None, "user_version", 46)?;
    }

    if version < 47 {
        conn.execute_batch(SCHEMA_V47)?;
        conn.pragma_update(None, "user_version", 47)?;
    }

    if version < 48 {
        add_columns(conn, SCHEMA_V48_COLUMNS)?;
        conn.pragma_update(None, "user_version", 48)?;
    }

    if version < 49 {
        add_columns(conn, SCHEMA_V49_COLUMNS)?;
        conn.pragma_update(None, "user_version", 49)?;
    }

    if version < 50 {
        add_columns(conn, SCHEMA_V50_COLUMNS)?;
        conn.pragma_update(None, "user_version", 50)?;
    }

    if version < 51 {
        add_columns(conn, SCHEMA_V51_COLUMNS)?;
        conn.pragma_update(None, "user_version", 51)?;
    }

    if version < 52 {
        add_columns(conn, SCHEMA_V52_COLUMNS)?;
        conn.execute_batch(SCHEMA_V52)?;
        conn.pragma_update(None, "user_version", 52)?;
    }

    if version < 53 {
        add_columns(conn, SCHEMA_V53_COLUMNS)?;
        conn.pragma_update(None, "user_version", 53)?;
    }

    if version < 54 {
        add_columns(conn, SCHEMA_V54_COLUMNS)?;
        conn.execute_batch(SCHEMA_V54)?;
        conn.pragma_update(None, "user_version", 54)?;
    }

    if version < 55 {
        add_columns(conn, SCHEMA_V55_COLUMNS)?;
        conn.execute_batch(SCHEMA_V55)?;
        conn.pragma_update(None, "user_version", 55)?;
    }

    if version < 56 {
        conn.execute_batch(SCHEMA_V56)?;
        conn.pragma_update(None, "user_version", 56)?;
    }

    // v57 (M17) widens `item.kind` with `infra`, for changes to tools, CI, builds and
    // deployment. Nothing that is there changes.
    if version < 57 {
        widen_check(
            conn,
            "item",
            "CHECK(kind IN ('story','task','bug','spike','improvement'))",
            "CHECK(kind IN ('story','task','bug','infra','spike','improvement'))",
        )?;
        conn.pragma_update(None, "user_version", 57)?;
    }

    if version < 58 {
        add_columns(conn, SCHEMA_V58_COLUMNS)?;
        conn.pragma_update(None, "user_version", 58)?;
    }

    // v59 (M17) records why a Machine's Base Branch did not follow, as it tells the Main
    // Machine, and what this computer told the Main Machine last about it.
    if version < 59 {
        add_columns(conn, SCHEMA_V59_COLUMNS)?;
        conn.pragma_update(None, "user_version", 59)?;
    }

    if version < 60 {
        add_columns(conn, SCHEMA_V60_COLUMNS)?;
        conn.pragma_update(None, "user_version", 60)?;
    }

    if version < 61 {
        add_columns(conn, SCHEMA_V61_COLUMNS)?;
        conn.execute_batch(SCHEMA_V61)?;
        conn.pragma_update(None, "user_version", 61)?;
    }

    if version < 62 {
        add_columns(conn, SCHEMA_V62_COLUMNS)?;
        conn.execute_batch(SCHEMA_V62)?;
        conn.pragma_update(None, "user_version", 62)?;
    }

    if version < 63 {
        conn.execute_batch(SCHEMA_V63)?;
        conn.pragma_update(None, "user_version", 63)?;
    }

    if version < 64 {
        add_columns(conn, SCHEMA_V64_COLUMNS)?;
        conn.pragma_update(None, "user_version", 64)?;
    }

    if version < 65 {
        conn.execute_batch(SCHEMA_V65)?;
        conn.pragma_update(None, "user_version", 65)?;
    }

    if version < 66 {
        widen_check(
            conn,
            "auto_review",
            "CHECK(step IN ('checking','asking','reviewing','returning','accepting','approved','stopped'))",
            "CHECK(step IN ('checking','asking','reviewing','checking_quota','returning','accepting','approved','stopped'))",
        )?;
        add_columns(conn, SCHEMA_V66_COLUMNS)?;
        conn.execute_batch(SCHEMA_V66)?;
        conn.pragma_update(None, "user_version", 66)?;
    }

    if version < 67 {
        widen_check(
            conn,
            "finalizer_test",
            "finalize_id INTEGER NOT NULL REFERENCES item_finalize(id)",
            "finalize_id INTEGER REFERENCES item_finalize(id)",
        )?;
        add_columns(conn, SCHEMA_V67_COLUMNS)?;
        conn.execute_batch(SCHEMA_V67)?;
        conn.pragma_update(None, "user_version", 67)?;
    }

    if version < 68 {
        add_columns(conn, SCHEMA_V68_COLUMNS)?;
        conn.execute_batch(SCHEMA_V68)?;
        conn.pragma_update(None, "user_version", 68)?;
    }

    if version < 69 {
        add_columns(conn, SCHEMA_V69_COLUMNS)?;
        widen_check(
            conn,
            "finalizer_test",
            "CHECK((review_id IS NULL) <> (finalize_id IS NULL))",
            "CHECK((review_id IS NULL) + (finalize_id IS NULL) + (item_id IS NULL) = 2)",
        )?;
        conn.execute_batch(SCHEMA_V69)?;
        conn.pragma_update(None, "user_version", 69)?;
    }

    if version < 70 {
        widen_check(
            conn,
            "hub",
            "CHECK(stopped IN ('revoked','protocol'))",
            "CHECK(stopped IN ('revoked','protocol','unusable'))",
        )?;
        add_columns(conn, SCHEMA_V70_COLUMNS)?;
        conn.pragma_update(None, "user_version", 70)?;
    }

    if version < 71 {
        conn.execute_batch(SCHEMA_V71)?;
        conn.pragma_update(None, "user_version", 71)?;
    }

    for step in later {
        if version < step.number() {
            (step.upgrade)(conn)?;
            conn.pragma_update(None, "user_version", step.number())?;
        }
    }

    Ok(())
}

const SCHEMA_V1: &str = r#"
CREATE TABLE IF NOT EXISTS board (
  id INTEGER PRIMARY KEY,
  slug TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  repo_root TEXT,
  created_at TEXT NOT NULL,
  archived_at TEXT
);

CREATE TABLE IF NOT EXISTS sprint (
  id INTEGER PRIMARY KEY,
  board_id INTEGER NOT NULL REFERENCES board(id),
  name TEXT NOT NULL,
  goal TEXT,
  starts_on TEXT NOT NULL,
  ends_on TEXT NOT NULL,
  state TEXT NOT NULL CHECK(state IN ('planned','active','closed')),
  velocity_points INTEGER,
  created_at TEXT NOT NULL,
  closed_at TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS one_active_sprint
  ON sprint(board_id) WHERE state = 'active';

CREATE TABLE IF NOT EXISTS item (
  id INTEGER PRIMARY KEY,
  board_id INTEGER NOT NULL REFERENCES board(id),
  key TEXT NOT NULL,
  kind TEXT NOT NULL CHECK(kind IN ('story','task','bug','spike')),
  title TEXT NOT NULL,
  description TEXT,
  acceptance TEXT,
  status TEXT NOT NULL CHECK(status IN ('backlog','ready','in_progress','blocked','review','done','cancelled')),
  priority INTEGER NOT NULL DEFAULT 3,
  points INTEGER,
  sprint_id INTEGER REFERENCES sprint(id),
  workspace_id TEXT,
  pane_id TEXT,
  agent_name TEXT,
  blocked_by TEXT CHECK(blocked_by IN ('agent','human')),
  labels TEXT,
  external_ref TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  completed_at TEXT,
  UNIQUE(board_id, key)
);
CREATE INDEX IF NOT EXISTS idx_item_board_status ON item(board_id, status);
CREATE INDEX IF NOT EXISTS idx_item_sprint ON item(sprint_id);

CREATE TABLE IF NOT EXISTS item_event (
  id INTEGER PRIMARY KEY,
  item_id INTEGER NOT NULL REFERENCES item(id),
  at TEXT NOT NULL,
  kind TEXT NOT NULL,
  from_status TEXT,
  to_status TEXT,
  note TEXT,
  payload_json TEXT
);
CREATE INDEX IF NOT EXISTS idx_event_item ON item_event(item_id, id);
"#;

/// v2 adds shared-workspace bookkeeping: the board's single workspace and
/// the per-item tab created inside it.
const SCHEMA_V2: &str = r#"
ALTER TABLE board ADD COLUMN workspace_id TEXT;
ALTER TABLE item ADD COLUMN tab_id TEXT;
"#;

/// v3 records that a human asked for rework while the previous agent run is
/// still linked. The next agent observation (`working`/`blocked`) clears it.
const SCHEMA_V3: &str = r#"
ALTER TABLE item ADD COLUMN awaiting_agent_work INTEGER NOT NULL DEFAULT 0;
"#;

/// v4 links a sprint to its requirements document and records an optional
/// capacity for planning.
const SCHEMA_V4: &str = r#"
ALTER TABLE sprint ADD COLUMN requirements_path TEXT;
ALTER TABLE sprint ADD COLUMN capacity_points INTEGER;
"#;

/// v5 records static item-to-item dependencies: `blocker` must finish before
/// `blocked` is ready to start.
const SCHEMA_V5: &str = r#"
CREATE TABLE item_dependency (
  blocker_id INTEGER NOT NULL REFERENCES item(id),
  blocked_id INTEGER NOT NULL REFERENCES item(id),
  created_at TEXT NOT NULL,
  PRIMARY KEY (blocker_id, blocked_id),
  CHECK (blocker_id <> blocked_id)
);
CREATE INDEX idx_dependency_blocked ON item_dependency(blocked_id);
"#;

/// v6 adds soft archiving for items. Archived items stay in the database and
/// are hidden from normal lists; boards already had `archived_at`.
const SCHEMA_V6: &str = r#"
ALTER TABLE item ADD COLUMN archived_at TEXT;
"#;

/// v7 adds a manual rank inside each status/priority group. Lower ranks come
/// first; equal ranks fall back to id.
const SCHEMA_V7: &str = r#"
ALTER TABLE item ADD COLUMN rank INTEGER NOT NULL DEFAULT 0;
"#;

/// v8 adds a self-referencing parent for epics/subtasks. Any item may be a
/// parent; the kind does not change.
const SCHEMA_V8: &str = r#"
ALTER TABLE item ADD COLUMN parent_id INTEGER REFERENCES item(id);
CREATE INDEX idx_item_parent ON item(parent_id);
"#;

/// v9 adds a due date and simple estimate/spent tracking in minutes.
const SCHEMA_V9: &str = r#"
ALTER TABLE item ADD COLUMN due_on TEXT;
ALTER TABLE item ADD COLUMN estimate_minutes INTEGER;
ALTER TABLE item ADD COLUMN spent_minutes INTEGER;
"#;

/// v10 records one remaining/done point snapshot per sprint per day.
const SCHEMA_V10: &str = r#"
CREATE TABLE sprint_snapshot (
  sprint_id INTEGER NOT NULL REFERENCES sprint(id),
  day TEXT NOT NULL,
  remaining_points INTEGER NOT NULL,
  done_points INTEGER NOT NULL,
  PRIMARY KEY (sprint_id, day)
);
"#;

/// v11 records how many points were committed when the sprint closed, so
/// velocity can be compared with what was planned.
const SCHEMA_V11: &str = r#"
ALTER TABLE sprint ADD COLUMN committed_points INTEGER;
"#;

/// v12 adds agent review rounds. A review is independent from the item's
/// implementation link: it carries its own pane/agent/workspace and a token,
/// so the implementing agent cannot forge an approval. The partial unique
/// index allows at most one open (pending) review per item while keeping the
/// finished rounds as history.
const SCHEMA_V12: &str = r#"
CREATE TABLE item_review (
  id INTEGER PRIMARY KEY,
  item_id INTEGER NOT NULL REFERENCES item(id),
  reviewer_agent TEXT NOT NULL,
  reviewer_pane TEXT,
  reviewer_workspace TEXT,
  reviewer_tab TEXT,
  token TEXT NOT NULL,
  base_ref TEXT,
  head_ref TEXT,
  requested_at TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'pending'
    CHECK(state IN ('pending','approved','rejected','cancelled')),
  note TEXT,
  finished_at TEXT
);
CREATE INDEX idx_review_item ON item_review(item_id, id);
CREATE UNIQUE INDEX one_pending_review
  ON item_review(item_id) WHERE state = 'pending';
"#;

/// v13 adds the finalize round used when an item leaves Review for Done.
/// The merge is performed by a configured finalizer agent; the finish command
/// verifies it, removes the worktree, moves the item to Done, then closes the
/// implementation surfaces. One pending round per item.
const SCHEMA_V13: &str = r#"
CREATE TABLE item_finalize (
  id INTEGER PRIMARY KEY,
  item_id INTEGER NOT NULL REFERENCES item(id),
  agent TEXT NOT NULL,
  pane_id TEXT,
  workspace_id TEXT,
  tab_id TEXT,
  token TEXT NOT NULL,
  base_ref TEXT,
  head_ref TEXT,
  worktree_path TEXT,
  source_checkout TEXT,
  requested_at TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'pending'
    CHECK(state IN ('pending','completed','failed','cancelled')),
  note TEXT,
  finished_at TEXT
);
CREATE INDEX idx_finalize_item ON item_finalize(item_id, id);
CREATE UNIQUE INDEX one_pending_finalize
  ON item_finalize(item_id) WHERE state = 'pending';
"#;

/// v14 scopes review and finalize rounds to one Review visit.
///
/// A finished round used to stay "current" forever: after rework sent an item
/// from Review back through Ready/In Progress, the previous rejection was
/// shown again as soon as the item reached Review, before a new round had even
/// started. Leaving Review now stamps `superseded_at` on every round of that
/// visit, so a round only describes the visit it was requested in. The
/// migration backfills existing databases from the event log: any round
/// requested before the item last entered Review is superseded.
const SCHEMA_V14: &str = r#"
ALTER TABLE item_review ADD COLUMN superseded_at TEXT;
ALTER TABLE item_finalize ADD COLUMN superseded_at TEXT;

UPDATE item_review
SET superseded_at = (
  SELECT MAX(e.at) FROM item_event e
  WHERE e.item_id = item_review.item_id
    AND e.to_status = 'review'
    AND e.from_status IS NOT NULL
    AND e.from_status <> 'review'
)
WHERE requested_at < (
  SELECT MAX(e.at) FROM item_event e
  WHERE e.item_id = item_review.item_id
    AND e.to_status = 'review'
    AND e.from_status IS NOT NULL
    AND e.from_status <> 'review'
);

UPDATE item_finalize
SET superseded_at = (
  SELECT MAX(e.at) FROM item_event e
  WHERE e.item_id = item_finalize.item_id
    AND e.to_status = 'review'
    AND e.from_status IS NOT NULL
    AND e.from_status <> 'review'
)
WHERE requested_at < (
  SELECT MAX(e.at) FROM item_event e
  WHERE e.item_id = item_finalize.item_id
    AND e.to_status = 'review'
    AND e.from_status IS NOT NULL
    AND e.from_status <> 'review'
);
"#;

/// v15 repairs work stranded in closed sprints.
///
/// A closed sprint only holds Done/Cancelled work: `sprint close` returns the
/// rest to the backlog. Older versions let an item be reopened (Done -> In
/// Progress), restored (Cancelled -> Backlog) or unarchived while it still
/// pointed at its closed sprint, so it vanished from both the sprint view and
/// the product backlog. Apply the carryover `sprint close` would have done.
/// Archived items keep their closed-sprint snapshot, as at close time.
const SCHEMA_V15: &str = r#"
BEGIN;
CREATE TEMP TABLE stranded AS
SELECT i.id, i.status, s.name AS sprint_name
FROM item i JOIN sprint s ON s.id = i.sprint_id
WHERE s.state = 'closed'
  AND i.status NOT IN ('done', 'cancelled')
  AND i.archived_at IS NULL;

INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
SELECT id, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), 'sprint_closed', status, 'backlog',
       sprint_name || ' (repaired)'
FROM stranded;

UPDATE item
SET sprint_id = NULL, status = 'backlog', blocked_by = NULL,
    workspace_id = NULL, pane_id = NULL, tab_id = NULL, agent_name = NULL,
    awaiting_agent_work = 0,
    updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
WHERE id IN (SELECT id FROM stranded);

DROP TABLE stranded;
COMMIT;
"#;

/// Replace a CHECK constraint by rebuilding `table` (SQLite cannot alter one). It does the same
/// for any other constraint that is only to allow more, such as `NOT NULL`.
///
/// Follows SQLite's documented rebuild procedure: with foreign keys off, create
/// a copy of the table from its current definition with the constraint
/// replaced, copy the rows, drop the original, rename the copy, recreate its
/// indexes, then verify foreign keys. Idempotent: a table that already carries
/// `new_check` (or has no CHECK on that column) is left alone.
fn widen_check(
    conn: &Connection,
    table: &str,
    old_check: &str,
    new_check: &str,
) -> Result<(), rusqlite::Error> {
    let sql: String = conn.query_row(
        "SELECT sql FROM sqlite_schema WHERE type = 'table' AND name = ?1",
        [table],
        |row| row.get(0),
    )?;
    if sql.contains(new_check) {
        return Ok(());
    }
    if !sql.contains(old_check) {
        // A table without this column's CHECK (hand-made legacy fixtures)
        // already accepts the new values; a different CHECK is a surprise.
        let marker = &old_check[..old_check.find(" IN").unwrap_or(old_check.len())];
        if !sql.contains(marker) {
            return Ok(());
        }
        return Err(migration_error(format!(
            "migration: {table} does not contain the expected constraint {old_check}"
        )));
    }
    let temp = format!("{table}__rebuild");
    let header_end = sql.find('(').unwrap_or(0);
    let create = format!(
        "CREATE TABLE {temp} {}",
        sql[header_end..].replacen(old_check, new_check, 1)
    );
    let indexes: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT sql FROM sqlite_schema
             WHERE type = 'index' AND tbl_name = ?1 AND sql IS NOT NULL",
        )?;
        stmt.query_map([table], |row| row.get(0))?
            .collect::<Result<_, _>>()?
    };

    conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
    let result = (|| {
        conn.execute_batch("BEGIN IMMEDIATE;")?;
        conn.execute_batch(&create)?;
        conn.execute_batch(&format!(
            "INSERT INTO {temp} SELECT * FROM {table};
             DROP TABLE {table};
             ALTER TABLE {temp} RENAME TO {table};"
        ))?;
        for index in &indexes {
            conn.execute_batch(index)?;
        }
        let violations: i64 =
            conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })?;
        if violations > 0 {
            return Err(migration_error(format!(
                "migration: rebuilding {table} left {violations} foreign key violation(s)"
            )));
        }
        conn.execute_batch("COMMIT;")
    })();
    if result.is_err() {
        let _ = conn.execute_batch("ROLLBACK;");
    }
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    result
}

fn migration_error(message: String) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
        Some(message),
    )
}

/// Add columns that do not exist yet.
///
/// `ALTER TABLE ... ADD COLUMN` is not idempotent, and a database can be
/// re-migrated from an older `user_version` (tests do this to replay repair
/// migrations), so newer migrations add columns through this helper.
fn add_columns(conn: &Connection, columns: &[(&str, &str, &str)]) -> Result<(), rusqlite::Error> {
    for (table, column, declaration) in columns {
        let exists: bool = conn.query_row(
            &format!("SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE name = ?1"),
            [column],
            |row| row.get::<_, i64>(0).map(|count| count > 0),
        )?;
        if !exists {
            conn.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN {column} {declaration};"
            ))?;
        }
    }
    Ok(())
}

/// v16 adds the M8 quality commitments.
///
/// - `item_review.dod_json`: the reviewer's per-entry Definition of Done
///   verdicts, recorded with the review round.
/// - `item.goal_item`: whether the item directly serves its Sprint Goal.
/// - `sprint.goal_met` / `goal_note`: the Sprint Goal outcome recorded when
///   the sprint closes (`yes`, `partial` or `no`).
/// - `sprint.goal_items_done` / `goal_items_total`: goal-item progress frozen
///   at close, before unfinished goal items return to the backlog.
const SCHEMA_V16_COLUMNS: &[(&str, &str, &str)] = &[
    ("item_review", "dod_json", "TEXT"),
    ("item", "goal_item", "INTEGER NOT NULL DEFAULT 0"),
    (
        "sprint",
        "goal_met",
        "TEXT CHECK(goal_met IN ('yes','partial','no'))",
    ),
    ("sprint", "goal_note", "TEXT"),
    ("sprint", "goal_items_done", "INTEGER"),
    ("sprint", "goal_items_total", "INTEGER"),
];

/// v17 (M9) widens `item.kind` with `improvement` (retrospective action items,
/// see `widen_check`) and records the merge commit a finalize produced, so the
/// Sprint Review can anchor the Increment to commits.
const SCHEMA_V17_COLUMNS: &[(&str, &str, &str)] = &[("item_finalize", "merge_commit", "TEXT")];

/// v18 (M10) adds the Product Goal: one active goal per board, with achieved
/// and abandoned goals kept as history.
const SCHEMA_V18: &str = r#"
CREATE TABLE IF NOT EXISTS product_goal (
  id INTEGER PRIMARY KEY,
  board_id INTEGER NOT NULL REFERENCES board(id),
  text TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'active'
    CHECK(state IN ('active','achieved','abandoned')),
  created_at TEXT NOT NULL,
  closed_at TEXT,
  note TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS one_active_product_goal
  ON product_goal(board_id) WHERE state = 'active';
"#;

/// v19 (M11) lets a sprint be cancelled (rebuilds `sprint` to widen its state
/// CHECK) and records mid-sprint scope changes frozen at close.
const SCHEMA_V19_COLUMNS: &[(&str, &str, &str)] = &[
    ("sprint", "cancel_reason", "TEXT"),
    ("sprint", "scope_added_points", "INTEGER"),
    ("sprint", "scope_removed_points", "INTEGER"),
];

/// v20 (M12) records when a sprint's Review and Retrospective were held, and
/// gives the Facilitator a table for its board-level reminder marks. The
/// marks are not domain records: they are not backed up or restored.
const SCHEMA_V20_COLUMNS: &[(&str, &str, &str)] = &[
    ("sprint", "review_held_at", "TEXT"),
    ("sprint", "retro_held_at", "TEXT"),
];

const SCHEMA_V20: &str = r#"
CREATE TABLE IF NOT EXISTS facilitator_mark (
  board_id INTEGER NOT NULL REFERENCES board(id),
  key TEXT NOT NULL,
  value TEXT NOT NULL,
  at TEXT NOT NULL,
  PRIMARY KEY (board_id, key)
);
"#;

/// v21 (M13) records the Base Branch an item's worktree was cut from, so the
/// merge goes back there whatever the configuration says by then.
const SCHEMA_V21_COLUMNS: &[(&str, &str, &str)] = &[("item", "base_branch", "TEXT")];

/// v22 (M14) adds the check rounds of Automatic Review: runs of an item's
/// Definition of Done checks, one open round per item at most.
///
/// `head_commit` is what the round checks and `opened_at` when a process set
/// out to open its tab. The results are `dod_checked` events. Like review and
/// finalize rounds, check rounds are about the running Herdr session, so they
/// are not backed up or restored.
const SCHEMA_V22: &str = r#"
CREATE TABLE IF NOT EXISTS item_check (
  id INTEGER PRIMARY KEY,
  item_id INTEGER NOT NULL REFERENCES item(id),
  requested_at TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'pending'
    CHECK(state IN ('pending','running','passed','failed','cancelled')),
  opened_at TEXT,
  workspace_id TEXT,
  tab_id TEXT,
  head_commit TEXT,
  note TEXT,
  finished_at TEXT,
  superseded_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_check_item ON item_check(item_id, id);
CREATE UNIQUE INDEX IF NOT EXISTS one_open_check
  ON item_check(item_id) WHERE state IN ('pending','running');
"#;

/// v23 (M14) adds how far Automatic Review has come with an item: one row per
/// visit to Review, the current one without `superseded_at`.
///
/// `head_commit` is what the current step judges, `review_id` the round of the
/// Reviewer it started, and `reason` what the item goes back with. `opened_at`
/// is when a process set out to do the step, in the tab `tab_id`. A stopped one
/// has a `stop_cause`, and `announced_at` once the human was told. Like the
/// rounds it coordinates, it is about the running Herdr session, so it is not
/// backed up or restored. The history keeps the Reworks, which limit it, but
/// after a restore not the commits they were about: the next report is then
/// reviewed in any case.
const SCHEMA_V23: &str = r#"
CREATE TABLE IF NOT EXISTS auto_review (
  id INTEGER PRIMARY KEY,
  item_id INTEGER NOT NULL REFERENCES item(id),
  requested_at TEXT NOT NULL,
  step TEXT NOT NULL DEFAULT 'checking'
    CHECK(step IN ('checking','asking','reviewing','returning','approved','stopped')),
  head_commit TEXT,
  review_id INTEGER REFERENCES item_review(id),
  reason TEXT,
  stop_cause TEXT,
  note TEXT,
  opened_at TEXT,
  workspace_id TEXT,
  tab_id TEXT,
  announced_at TEXT,
  superseded_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_auto_review_item ON auto_review(item_id, id);
CREATE UNIQUE INDEX IF NOT EXISTS one_current_auto_review
  ON auto_review(item_id) WHERE superseded_at IS NULL;
"#;

/// v24 (M14) records the Reviewer's verdict on each acceptance criterion, next
/// to those on the Definition of Done. Like the rest of a review round, they are
/// not backed up or restored.
const SCHEMA_V24_COLUMNS: &[(&str, &str, &str)] = &[("item_review", "criteria_json", "TEXT")];

/// v25 (M14) lets one process at a time claim to notify the human of an event,
/// and records since when a Reviewer or Finalizer is Waiting for Approval.
///
/// `item_event.announced_at` is when the human was notified of an event, or when
/// it happened if they knew of it anyway. It takes over from the column of that
/// name in `auto_review`, which is not used any more. What happened before the
/// upgrade is no news. A backup has the events without it, and those count as
/// known after a restore. Review and finalize rounds are not in a backup.
const SCHEMA_V25_COLUMNS: &[(&str, &str, &str)] = &[
    ("item_event", "announced_at", "TEXT"),
    ("item_review", "waiting_since", "TEXT"),
    ("item_finalize", "waiting_since", "TEXT"),
];

const SCHEMA_V25: &str = "UPDATE item_event SET announced_at = at WHERE announced_at IS NULL;";

/// v26 (M14) lets Automatic Review accept what a Reviewer approved: the step
/// `accepting` in `auto_review`, which begins together with the approval. A
/// review that a human asked for gets a row there as well, once it is approved.
///
/// `item_review.head_commit` is what the Reviewer was started on. Nothing else is
/// accepted without a human. `item_finalize.reviewed_commit` is that commit for a
/// round that no human asked for: whatever else is on the branch, apart from
/// merges, is not merged. Like the rest of these rounds, none of it is backed up
/// or restored. Whether an item was accepted without a human is in its history,
/// which is.
const SCHEMA_V26_COLUMNS: &[(&str, &str, &str)] = &[
    ("item_review", "head_commit", "TEXT"),
    ("item_finalize", "reviewed_commit", "TEXT"),
];

/// v27 (M14) records in `item_finalize` when a pending round came to need the
/// human, because its Finalizer had ended its turn without a result: `stopped_at`.
/// It is empty again once the Finalizer goes on.
///
/// `briefed_at` is when the Finalizer had its brief. Until then it is idle because
/// it is still being started. Rounds from before the upgrade do not have it. Like
/// the rest of these rounds, neither is backed up or restored.
const SCHEMA_V27_COLUMNS: &[(&str, &str, &str)] = &[
    ("item_finalize", "briefed_at", "TEXT"),
    ("item_finalize", "stopped_at", "TEXT"),
];

/// v28 (M14) records in which Herdr session a round has its agent or its tab, as
/// the socket of that session. It need not be the one of the item: a human can
/// start a Reviewer or a Finalizer from any session, and a Rework can take the item
/// to another one while the tabs of its rounds are still open.
///
/// Rounds from before the upgrade do not have it, and are taken to be where the item
/// is. Like the rest of these rounds, it is not backed up or restored.
const SCHEMA_V28_COLUMNS: &[(&str, &str, &str)] = &[
    ("item_review", "herdr_socket", "TEXT"),
    ("item_finalize", "herdr_socket", "TEXT"),
    ("item_check", "herdr_socket", "TEXT"),
    ("auto_review", "herdr_socket", "TEXT"),
];

/// v29 (M15) records in `item_event.by_human` that the human did what an event is
/// about, so that it is not their turn because of it. `announced_at` does not tell:
/// it has only seconds, so an event that they were notified of at once looks the
/// same. A backup carries it, and a restore of one without it does what the upgrade
/// does.
const SCHEMA_V29_COLUMNS: &[(&str, &str, &str)] =
    &[("item_event", "by_human", "INTEGER NOT NULL DEFAULT 0")];

/// SQL condition: the event `e`, from before v29 or a backup without `by_human`, is
/// taken to be what the human did.
///
/// They knew of that from the start, so `announced_at` is `at`. What somebody else
/// did has that too if it is from before v25, was restored, or was announced within
/// the same second. Then it depends on what the event is:
///
/// - A block is theirs, so that what they blocked never waits for them. One that the
///   agent declared is left out with it until the next event.
/// - A cancelled review is theirs as well. The item waits for what it did before.
/// - A Completion Report is that of the agent, if one was linked at the time. To be
///   wrong about it would hide work that waits to be accepted.
pub const BY_HUMAN_BEFORE_V29: &str = "e.announced_at = e.at AND (
       e.kind IN ('blocked', 'review_cancelled')
       OR (e.kind = 'completion_reported' AND NOT COALESCE((
         SELECT link.kind IN ('started', 'linked') FROM item_event link
         WHERE link.item_id = e.item_id AND link.id < e.id
           AND (link.kind IN ('started', 'linked', 'unlinked', 'moved_to_board')
                OR link.to_status IN ('backlog', 'ready', 'done', 'cancelled'))
         ORDER BY link.id DESC LIMIT 1), 0)))";

/// v30 (M15) records the shared workspace of a board for each Herdr session, by the
/// socket of the session. Every session numbers its workspaces from 1, so an id says
/// nothing in another one. This takes over from `board.workspace_id`, which is not
/// used any more.
///
/// What was recorded before the upgrade does not say in which session it is. It has an
/// empty `herdr_socket` and belongs to any, until one of them claims a workspace. Like
/// the column before it, none of this is backed up or restored.
const SCHEMA_V30: &str = r#"
CREATE TABLE IF NOT EXISTS board_workspace (
  board_id INTEGER NOT NULL REFERENCES board(id),
  herdr_socket TEXT NOT NULL,
  workspace_id TEXT NOT NULL,
  PRIMARY KEY (board_id, herdr_socket)
);
INSERT OR IGNORE INTO board_workspace (board_id, herdr_socket, workspace_id)
  SELECT id, '', workspace_id FROM board WHERE workspace_id IS NOT NULL;
"#;

/// v31 (M15) adds Follow-ups: what a Reviewer or a Developer Agent left on the item
/// `item_id` for later, and what the human decided about it. `filed_id` is the item that
/// was made of it, so that this happens only once.
///
/// They are about the product and not about a running Herdr session, so unlike the rounds
/// they come from, they are backed up and restored.
const SCHEMA_V31: &str = r#"
CREATE TABLE IF NOT EXISTS follow_up (
  id INTEGER PRIMARY KEY,
  item_id INTEGER NOT NULL REFERENCES item(id),
  text TEXT NOT NULL,
  source TEXT NOT NULL CHECK(source IN ('developer','reviewer')),
  agent TEXT,
  created_at TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'open' CHECK(state IN ('open','filed','dismissed')),
  filed_id INTEGER REFERENCES item(id),
  settled_at TEXT,
  CHECK((state = 'filed') = (filed_id IS NOT NULL))
);
CREATE INDEX IF NOT EXISTS idx_follow_up_item ON follow_up(item_id, id);
CREATE INDEX IF NOT EXISTS idx_follow_up_filed ON follow_up(filed_id);
"#;

/// v32 (M15) adds the Merge Queue: a round of `item_finalize` can be `queued`, which
/// means that the item is accepted and waits for its turn to be merged. The queue has
/// the order of the ids. When its turn comes, the same row becomes the pending round.
/// Like that one, a queued round is the only open one of its item.
///
/// `opened_at` is when a process set out to start the Finalizer, in the tab
/// `start_tab_id` unless it does that itself. `due_at` is since when the round could have
/// been started in the Herdr session of its item. `agent_kind` and `agent_args` are the
/// agent that the human chose, if it is not the one in the settings.
///
/// Merges that are under way during the upgrade stay as they are, also if there are
/// several. Like the rest of these rounds, none of this is backed up or restored: a
/// restored item is in Review and can be accepted again.
const SCHEMA_V32_COLUMNS: &[(&str, &str, &str)] = &[
    ("item_finalize", "opened_at", "TEXT"),
    ("item_finalize", "due_at", "TEXT"),
    ("item_finalize", "agent_kind", "TEXT"),
    ("item_finalize", "agent_args", "TEXT"),
    ("item_finalize", "start_workspace_id", "TEXT"),
    ("item_finalize", "start_tab_id", "TEXT"),
];

const SCHEMA_V32: &str = r#"
DROP INDEX IF EXISTS one_pending_finalize;
CREATE UNIQUE INDEX IF NOT EXISTS one_open_finalize
  ON item_finalize(item_id) WHERE state IN ('queued','pending');
"#;

/// The Start Queue: the Ready items that a human wants started once their dependencies
/// are Done and In Progress has room. A `queued` row is an item in the queue, which has
/// the order of the ids. The row stays when the item leaves the queue, until the tab that
/// started its agent is closed.
///
/// `agent_kind` and `agent_args` (JSON, NULL for those in the settings) are the agent that
/// the human chose, and `herdr_socket` is the Herdr session in which they did. `opened_at`
/// is when a process set out to start the agent, in the tab `start_tab_id` unless it does
/// that itself. `due_at` is since when that session could have done it.
///
/// None of this is backed up or restored: a restored item is still Ready, and a human
/// decides again when it is started.
const SCHEMA_V33: &str = r#"
CREATE TABLE IF NOT EXISTS queued_start (
  id INTEGER PRIMARY KEY,
  item_id INTEGER NOT NULL REFERENCES item(id),
  agent_kind TEXT NOT NULL,
  agent_args TEXT,
  herdr_socket TEXT NOT NULL,
  queued_at TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'queued'
    CHECK(state IN ('queued','started','failed','cancelled')),
  due_at TEXT,
  opened_at TEXT,
  start_workspace_id TEXT,
  start_tab_id TEXT,
  ended_at TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS one_queued_start
  ON queued_start(item_id) WHERE state = 'queued';
"#;

/// v34 (M15) records since when a Herdr session cannot be reached whose agents an item
/// waits for. Every sync is a process of its own, and only one after about two minutes
/// takes those agents for gone: during an update of Herdr, its socket is away for a moment
/// while the agents go on. The row is removed once the session answers again, or nobody
/// waits for it any more.
///
/// It is about the sessions of a computer and not about a board, so deleting a board does
/// not touch it, and it is not backed up or restored.
const SCHEMA_V34: &str = r#"
CREATE TABLE IF NOT EXISTS unreachable_session (
  herdr_socket TEXT PRIMARY KEY,
  since TEXT NOT NULL
);
"#;

/// v35 (M16) adds the name of the Machine that an item is assigned to. NULL is for the
/// computer with the board, as before.
///
/// It says where the human wants the work to be done and nothing about a link, so it is
/// backed up and restored, and goes with an item to another board.
const SCHEMA_V35_COLUMNS: &[(&str, &str, &str)] = &[("item", "machine", "TEXT")];

/// v36 (M16) records the connection of this computer to the Hub, and the Machines that the
/// Hub listed last. `hub` has a row while there is a connection. Its token, the signing key
/// and the address are not here but in a file that only the user can read.
///
/// `stopped` is why nothing is asked of the Hub any more, and `stopped_protocol` is the
/// version of the protocol that was spoken then: a build with another one tries again.
///
/// All of this belongs to the computer and not to a board, so it is not backed up or
/// restored, and deleting a board does not touch it.
const SCHEMA_V36: &str = r#"
CREATE TABLE IF NOT EXISTS hub (
  id INTEGER PRIMARY KEY CHECK(id = 1),
  machine_id TEXT NOT NULL,
  name TEXT NOT NULL,
  can_invite INTEGER NOT NULL,
  listed_at TEXT,
  stopped TEXT CHECK(stopped IN ('revoked','protocol')),
  stopped_protocol INTEGER,
  CHECK((stopped = 'protocol') = (stopped_protocol IS NOT NULL) OR stopped IS NULL)
);
CREATE TABLE IF NOT EXISTS machine (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  platform TEXT,
  program_version TEXT,
  last_seen_at TEXT,
  online INTEGER NOT NULL
);
"#;

/// v37 (M16) records which boards this computer shares through the Hub, as their Main
/// Machine. `hub_board_id` is what the Hub calls such a board. `copied_at` is when the
/// newest copy was made that the Hub has, and `copied_sha256` says what is in it, so that no
/// second one is sent with the same. `problem` is why there is no newer one although
/// somebody waits for it: since `failed_at`, and until the next attempt at `retry_at`.
///
/// Whether a board is shared is between this computer and the Hub, so it is not backed up
/// or restored: a restored board is another one, and the human has not shared it.
const SCHEMA_V37: &str = r#"
CREATE TABLE IF NOT EXISTS shared_board (
  board_id INTEGER PRIMARY KEY REFERENCES board(id),
  hub_board_id TEXT NOT NULL,
  copied_at TEXT,
  copied_sha256 TEXT,
  problem TEXT,
  failed_at TEXT,
  retry_at TEXT,
  CHECK((problem IS NULL) = (failed_at IS NULL) AND (problem IS NULL) = (retry_at IS NULL))
);
"#;

/// v38 (M16) marks the items that always have a worktree of their own, whatever
/// `workspace_mode` their board has: those that another Machine works on. No item is marked
/// at first.
///
/// It says how an item is worked on and nothing about a link, so like `machine` it is backed
/// up and restored, and goes with an item to another board.
const SCHEMA_V38_COLUMNS: &[(&str, &str, &str)] =
    &[("item", "always_worktree", "INTEGER NOT NULL DEFAULT 0")];

/// v39 (M16) adds the messages between this computer and the other Machines.
///
/// `outgoing_message` has those that the Hub does not have yet, in the order of `seq`. A row
/// is written together with the change that it tells of, and goes once the Hub has it. If
/// the Hub refuses it for good, it stays as `refused` for a while, for `hub status`.
/// `problem` is why the last attempt failed, at `failed_at`.
///
/// `incoming_message` has those that have arrived, in the order of `seq`. One is `waiting`,
/// with its `payload`, until it has taken effect. What it changes is written together with its
/// new state, and the row stays for a while, so that none takes effect twice. `at` is when the
/// state was recorded. `note` says more about it, for one that is `waiting` why it could not
/// be handled at `at`. The id of a `forged` one says nothing: whoever made it up may have taken
/// that of another message.
///
/// `machine_commits` has what another Machine has last said about the commits it has, as a
/// JSON array.
///
/// Boards and Machines are named here as the Hub names them. All of this is between this
/// computer and the Hub, so none of it is backed up or restored.
const SCHEMA_V39: &str = r#"
CREATE TABLE IF NOT EXISTS outgoing_message (
  seq INTEGER PRIMARY KEY,
  id TEXT NOT NULL UNIQUE,
  hub_board_id TEXT NOT NULL,
  to_machine TEXT NOT NULL,
  kind TEXT NOT NULL,
  key TEXT,
  sent_at TEXT NOT NULL,
  file TEXT,
  payload TEXT NOT NULL,
  refused INTEGER NOT NULL DEFAULT 0,
  problem TEXT,
  failed_at TEXT,
  retry_at TEXT,
  CHECK((problem IS NULL) = (failed_at IS NULL) AND (problem IS NULL) = (retry_at IS NULL)),
  CHECK(NOT refused OR problem IS NOT NULL)
);
CREATE TABLE IF NOT EXISTS incoming_message (
  seq INTEGER PRIMARY KEY,
  id TEXT NOT NULL,
  hub_board_id TEXT NOT NULL,
  from_machine TEXT NOT NULL,
  kind TEXT NOT NULL,
  key TEXT,
  sent_at TEXT NOT NULL,
  file TEXT,
  payload TEXT,
  state TEXT NOT NULL CHECK(state IN ('waiting','done','ignored','problem','forged')),
  at TEXT NOT NULL,
  note TEXT,
  retry_at TEXT,
  CHECK((state = 'waiting') = (payload IS NOT NULL))
);
CREATE UNIQUE INDEX IF NOT EXISTS one_incoming_message
  ON incoming_message(id) WHERE state <> 'forged';
CREATE INDEX IF NOT EXISTS idx_incoming_message_state ON incoming_message(state);
CREATE TABLE IF NOT EXISTS machine_commits (
  hub_board_id TEXT NOT NULL,
  machine_id TEXT NOT NULL,
  commits TEXT NOT NULL,
  at TEXT NOT NULL,
  PRIMARY KEY (hub_board_id, machine_id)
);
"#;

/// For a Machine that takes long to get a copy of a Shared Board, `next_copy_at` says when
/// the next one may take its place at the Hub.
const SCHEMA_V40_COLUMNS: &[(&str, &str, &str)] = &[("shared_board", "next_copy_at", "TEXT")];

/// v40 (M16) records which boards of other Machines this computer has joined. In the
/// repository of `board_id`, a copy of that board is shown in place of its own board, which
/// has no items. `hub_board_id` is what the Hub calls it, `slug` is its slug on its Main
/// Machine, and `main_machine_id` is who has to have signed a copy. `is_new` says that the
/// own board was only made for this, so that leaving takes it away again.
///
/// The copies are files next to the database: an open board would load everything again
/// whenever the copy of another one arrives.
///
/// Like a Shared Board, this is between the computer and the Hub, so it is not backed up or
/// restored.
const SCHEMA_V40: &str = r#"
CREATE TABLE IF NOT EXISTS joined_board (
  board_id INTEGER PRIMARY KEY REFERENCES board(id),
  hub_board_id TEXT NOT NULL UNIQUE,
  slug TEXT NOT NULL,
  main_machine_id TEXT NOT NULL,
  main_machine TEXT NOT NULL,
  is_new INTEGER NOT NULL
);
"#;

/// v41 (M16) adds the Dispatches, as each of the two computers has them on record. In both
/// tables, `seq` is the order in which they were recorded.
///
/// `dispatch` is on the Main Machine and has every time that an item was given to another
/// Machine. `id` is that of the `start` message, `machine_id` what the Hub calls the Machine,
/// and `machine` its name. `reported_at` is when the last Completion Report came, which does not
/// end a Dispatch, because a Rework belongs to it as well. `outcome` is how it has ended, and
/// `reason` why the agent could not be started.
///
/// `received_dispatch` is on the other Machine. `payload` and `file` are what came with the
/// `start` message from `main_machine`, and `item_id` is the item on the board of this computer,
/// once there is one. A Dispatch is superseded when another one of the same item comes, however
/// far it has got.
///
/// Both have at most one row for an item that counts, which the unique indexes make sure of
/// whatever processes do at the same time.
///
/// Neither is backed up or restored. A restored board is another one that is not shared, so
/// nobody would answer for its Dispatches: its items keep their Machine and that they always
/// have a worktree, and can be dispatched again. In the same way a backup knows nothing of the
/// agents of this computer. A copy for the other Machines has both, because they show where an
/// item is.
const SCHEMA_V41: &str = r#"
CREATE TABLE IF NOT EXISTS dispatch (
  seq INTEGER PRIMARY KEY,
  id TEXT NOT NULL UNIQUE,
  item_id INTEGER NOT NULL REFERENCES item(id),
  machine_id TEXT NOT NULL,
  machine TEXT NOT NULL,
  base_branch TEXT NOT NULL,
  base_commit TEXT NOT NULL,
  dispatched_at TEXT NOT NULL,
  started_at TEXT,
  reported_at TEXT,
  ended_at TEXT,
  outcome TEXT CHECK(outcome IN ('not_started','withdrawn','replaced',
                                 'done','cancelled','taken_back')),
  reason TEXT,
  CHECK((ended_at IS NULL) = (outcome IS NULL)),
  CHECK((reason IS NOT NULL) = (outcome IS 'not_started'))
);
CREATE UNIQUE INDEX IF NOT EXISTS one_open_dispatch
  ON dispatch(item_id) WHERE ended_at IS NULL;
CREATE TABLE IF NOT EXISTS received_dispatch (
  seq INTEGER PRIMARY KEY,
  id TEXT NOT NULL UNIQUE,
  hub_board_id TEXT NOT NULL,
  main_machine TEXT NOT NULL,
  key TEXT NOT NULL,
  payload TEXT NOT NULL,
  file TEXT,
  item_id INTEGER REFERENCES item(id),
  step TEXT NOT NULL CHECK(step IN ('waiting','started','not_started','reported','ended')),
  stop_reason TEXT CHECK(stop_reason IN ('done','cancelled','taken_back')),
  received_at TEXT NOT NULL,
  superseded_at TEXT,
  CHECK((stop_reason IS NOT NULL) = (step = 'ended'))
);
CREATE UNIQUE INDEX IF NOT EXISTS one_current_received_dispatch
  ON received_dispatch(hub_board_id, key) WHERE superseded_at IS NULL;
CREATE INDEX IF NOT EXISTS idx_received_dispatch_item ON received_dispatch(item_id);
"#;

/// v42 (M16) records how the Base Branch gets from the Main Machine to the others.
///
/// `sent_base` is about the boards that this computer shares: what it has sent last to each
/// Machine that has joined one. `head` is the commit that `branch` was at, `message_id` is the
/// message that says so, and `built_on` has the commits that the Machine had told of until
/// then, as a JSON array. `unsure` says that the message may have no effect any more, so the
/// next step finds out.
///
/// `received_base` is about the boards that it has joined: the newest message, which replaces
/// the one before. The branch here is to follow it at `try_at`, which is NULL once it has.
/// `told` has the commits that the Main Machine was told of after that, and `problem` is what
/// went wrong the last time.
///
/// Like the messages, this is between the computer and the Hub, so it is not backed up or
/// restored.
const SCHEMA_V42: &str = r#"
CREATE TABLE IF NOT EXISTS sent_base (
  hub_board_id TEXT NOT NULL,
  machine_id TEXT NOT NULL,
  branch TEXT NOT NULL,
  head TEXT NOT NULL,
  message_id TEXT NOT NULL,
  built_on TEXT NOT NULL,
  sent_at TEXT NOT NULL,
  unsure INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (hub_board_id, machine_id)
);
CREATE TABLE IF NOT EXISTS received_base (
  hub_board_id TEXT PRIMARY KEY,
  branch TEXT NOT NULL,
  head TEXT NOT NULL,
  file TEXT,
  message_id TEXT NOT NULL,
  try_at TEXT,
  told TEXT,
  problem TEXT
);
"#;

/// v43 (M16) adds the branch of an item that another Machine has dispatched to this computer.
/// The Main Machine names it after its own board, which can be called something else here.
///
/// A restored item does without it, as it does without its Dispatch: the board that it is on
/// then is another one, and its items must not share the branches of this one.
const SCHEMA_V43_COLUMNS: &[(&str, &str, &str)] = &[("item", "branch", "TEXT")];

/// v44 (M16) records what a Dispatch waits for until its agent has started: `sent_at` is when the
/// Hub got the `start` message, from which on the Machine has some time to pick it up, and
/// `lacks_commits` says that the Machine has answered that its Bundle was not enough. `agent` is
/// the kind that was asked for, because the item is dispatched once more then.
const SCHEMA_V44_COLUMNS: &[(&str, &str, &str)] = &[
    ("dispatch", "sent_at", "TEXT"),
    ("dispatch", "lacks_commits", "INTEGER NOT NULL DEFAULT 0"),
    ("dispatch", "agent", "TEXT"),
];

/// v45 (M16) adds what the two computers of a Dispatch have said and heard about its agent. An
/// earlier version has not told anything, so there is nothing to fill in.
///
/// `dispatch.agent_status` is how the agent is, as its Machine said last. That was written at
/// `agent_status_at`, and the last message about an Impediment there at `impediment_at`. What
/// was written before has no effect if it comes later.
///
/// `received_dispatch.told_status` is what this computer has told the Main Machine last about
/// the agent, and `told_at` when its last message about the agent or an Impediment was written.
///
/// Like the rest of the two tables, none of it is backed up or restored.
const SCHEMA_V45_COLUMNS: &[(&str, &str, &str)] = &[
    ("dispatch", "agent_status", "TEXT"),
    ("dispatch", "agent_status_at", "TEXT"),
    ("dispatch", "impediment_at", "TEXT"),
    ("received_dispatch", "told_status", "TEXT"),
    ("received_dispatch", "told_at", "TEXT"),
];

/// v46 (M16) records the attempts of the Main Machine to take in a Completion Report from
/// another one. The report itself is an `incoming_message`, which waits until an attempt has
/// succeeded.
///
/// Neither a backup nor the copy of a board for other Machines has them: they are about
/// processes and tabs of this computer, and the messages are not in there either.
const SCHEMA_V46: &str = r#"
CREATE TABLE IF NOT EXISTS report_attempt (
  id INTEGER PRIMARY KEY,
  item_id INTEGER NOT NULL REFERENCES item(id),
  message TEXT NOT NULL,
  begun_at TEXT NOT NULL,
  ended_at TEXT,
  workspace_id TEXT,
  tab_id TEXT,
  herdr_socket TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS one_open_report_attempt
  ON report_attempt(item_id) WHERE ended_at IS NULL;
"#;

/// v47 (M16) adds what the human has written on the Main Machine for agents of this computer,
/// until these have it, in the order of `seq`. `id` is that of the `prompt` message, and
/// `dispatch` that of the Dispatch that it belongs to.
///
/// It is not backed up or restored, for the same reason as the Dispatches. The Main Machine has
/// no rows, so a copy of its board has none either.
const SCHEMA_V47: &str = r#"
CREATE TABLE IF NOT EXISTS received_prompt (
  seq INTEGER PRIMARY KEY,
  id TEXT NOT NULL UNIQUE,
  dispatch TEXT NOT NULL,
  item_id INTEGER NOT NULL REFERENCES item(id),
  text TEXT NOT NULL,
  received_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_received_prompt_item ON received_prompt(item_id);
"#;

/// v48 (M16) adds what the two Machines have to remember about an item that was reported.
///
/// `dispatch.rework` is what the last `rework` message contained, whose id is `rework_message`,
/// until the Machine has answered or reported again. `reworks_sent` says how often it was sent,
/// because the Machine may lack commits of its Bundle.
///
/// `received_dispatch.reported_commit` is the commit of the last Completion Report. Everything
/// up to there is at the Main Machine, so its branch can go once the item is finished. `rework`
/// is what is still to be begun, `rework_file` its Bundle, and `rework_begun_at` is when a
/// process set out to do it.
///
/// As for both tables, a backup leaves it out.
const SCHEMA_V48_COLUMNS: &[(&str, &str, &str)] = &[
    ("dispatch", "rework", "TEXT"),
    ("dispatch", "rework_message", "TEXT"),
    ("dispatch", "reworks_sent", "INTEGER NOT NULL DEFAULT 0"),
    ("received_dispatch", "reported_commit", "TEXT"),
    ("received_dispatch", "rework", "TEXT"),
    ("received_dispatch", "rework_file", "TEXT"),
    ("received_dispatch", "rework_begun_at", "TEXT"),
];

/// v49 (M16) records which Machines had joined a Shared Board when the Hub last said so: a JSON
/// array of their ids, NULL until then. The Start Queue dispatches nothing to one that has left.
const SCHEMA_V49_COLUMNS: &[(&str, &str, &str)] = &[("shared_board", "machine_ids", "TEXT")];

/// v50 (M16) records since when each Machine has been online without a Live Connection. The Hub
/// only says whether it is without one now. Like the rest of the table, this is not backed up or
/// restored.
const SCHEMA_V50_COLUMNS: &[(&str, &str, &str)] = &[("machine", "without_live_since", "TEXT")];

/// v51 adds how hard an item is to get right, as [`crate::domain::Difficulty`] names it. NULL
/// says that nobody has told. A backup has it with the rest of the item.
const SCHEMA_V51_COLUMNS: &[(&str, &str, &str)] = &[("item", "difficulty", "TEXT")];

/// v52 (M16) records how far the work on an item has come at another Machine.
///
/// `saved_progress` is about the items that this computer has dispatched. Up to three rows
/// belong to one, by their `state`: what has `arrived` in a message and whose commits still have
/// to be taken out of its `file`, what is `saved` at the ref of the item, and, once that is
/// `over`, that the ref still has to be removed. `is_settled` says that nothing is left to do for
/// one that is saved: its item was taken back, and its commits are on the branch of the item, or
/// cannot be. `dispatch.awaits_last` says that the Machine was asked for a last one.
///
/// `sent_progress` is about the items that this computer has got from another one, by their
/// Dispatches: what it has told last (`tree` is that of what was not committed), when it is to
/// look again, and what went wrong. `last` is `wanted` from the moment when the Main Machine has
/// asked for the last one until that is written, and `not_begun` says that no agent had started
/// by then. `progress_message` has the messages with it, so that an earlier one can be withdrawn
/// from the Hub once that has the next one. `is_gone` says that nobody has to do so any more.
///
/// In both, `left_out` says that something was not committed and too large to be sent.
///
/// Like the Dispatches, neither is backed up or restored: the refs belong to one computer, and
/// the Machine sends the next one by itself. The copies for other Machines leave them out too,
/// because they change every few minutes although the board does not.
const SCHEMA_V52_COLUMNS: &[(&str, &str, &str)] =
    &[("dispatch", "awaits_last", "INTEGER NOT NULL DEFAULT 0")];

const SCHEMA_V52: &str = r#"
CREATE TABLE IF NOT EXISTS saved_progress (
  item_id INTEGER NOT NULL REFERENCES item(id),
  state TEXT NOT NULL CHECK(state IN ('arrived','saved','over')),
  dispatch TEXT NOT NULL,
  commit_id TEXT NOT NULL,
  changes TEXT,
  left_out INTEGER NOT NULL,
  at TEXT NOT NULL,
  last INTEGER NOT NULL,
  file TEXT,
  is_settled INTEGER NOT NULL DEFAULT 0,
  problem TEXT,
  failed_at TEXT,
  retry_at TEXT,
  is_unusable INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (item_id, state)
);
CREATE TABLE IF NOT EXISTS sent_progress (
  dispatch TEXT PRIMARY KEY REFERENCES received_dispatch(id),
  commit_id TEXT,
  tree TEXT,
  left_out INTEGER NOT NULL DEFAULT 0,
  sent_at TEXT,
  look_again_at TEXT,
  last TEXT CHECK(last IN ('wanted','sent','given_up')),
  not_begun INTEGER NOT NULL DEFAULT 0,
  attempts INTEGER NOT NULL DEFAULT 0,
  not_understood INTEGER NOT NULL DEFAULT 0,
  problem TEXT
);
CREATE TABLE IF NOT EXISTS progress_message (
  seq INTEGER PRIMARY KEY,
  id TEXT NOT NULL UNIQUE,
  dispatch TEXT NOT NULL REFERENCES received_dispatch(id),
  file TEXT,
  is_sent INTEGER NOT NULL DEFAULT 0,
  is_gone INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_progress_message_dispatch ON progress_message(dispatch);
"#;

/// v53 (M16) records whether the Start Queue is to choose the Machine of an item. That was decided
/// when the item was queued: those that wait since before that start on this computer. Like the
/// rest of the table, this is not backed up or restored.
const SCHEMA_V53_COLUMNS: &[(&str, &str, &str)] =
    &[("queued_start", "anywhere", "INTEGER NOT NULL DEFAULT 0")];

/// v54 (M16) records which Machines are not there, and what becomes of the work that they had.
///
/// `away_machine` has those that the human has sent away, by their ids in the Hub. The table
/// `machine` is written anew with every list from the Hub. Its new columns are what
/// [`crate::domain::Absence`] goes on from.
///
/// `hand_over` has the items that were taken from such a Machine: the entry of the Start Queue
/// that each got for that (`turn`), and the Dispatch that has ended. The item is not started before
/// `waits_until` as long as the Machine may still tell how far the work has come. `went_to`,
/// `work_at` and `left_out` say how it went on, and `told_at` that the human has heard of it.
/// `queued_start.is_first` puts such an item before those that a human has queued.
///
/// `dispatch.is_chosen` says that the queue has chosen the Machine. Nobody knows that of the
/// earlier ones, so they count as the choice of the human, and are never handed over without them.
///
/// None of this is backed up or restored, like the tables that it belongs to. The copies for other
/// Machines have neither table.
const SCHEMA_V54_COLUMNS: &[(&str, &str, &str)] = &[
    ("machine", "absent_since", "TEXT"),
    ("machine", "absence_noticed_at", "TEXT"),
    ("machine", "back_since", "TEXT"),
    ("queued_start", "is_first", "INTEGER NOT NULL DEFAULT 0"),
    ("dispatch", "is_chosen", "INTEGER NOT NULL DEFAULT 0"),
];

const SCHEMA_V54: &str = r#"
CREATE TABLE IF NOT EXISTS away_machine (
  machine_id TEXT PRIMARY KEY,
  since TEXT NOT NULL,
  keep INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS hand_over (
  turn INTEGER PRIMARY KEY REFERENCES queued_start(id),
  item_id INTEGER NOT NULL REFERENCES item(id),
  dispatch TEXT NOT NULL REFERENCES dispatch(id),
  at TEXT NOT NULL,
  waits_until TEXT NOT NULL,
  went_to TEXT,
  work_at TEXT,
  left_out INTEGER NOT NULL DEFAULT 0,
  told_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_hand_over_item ON hand_over(item_id);
"#;

/// v55 (M16) records what this computer has told the Main Machines about being away.
///
/// `said_away` has the last statement about each board that it has joined: `message` is the id of
/// the message, and `away` is 0 if it says that this computer is back. `is_not_understood` says that
/// the Main Machine is too old for it, and `is_told` that the human has heard of that.
///
/// `progress_message.at` is the time that the message says the work is from. Nobody knows it of the
/// earlier ones.
///
/// Like the messages, this is between the computer and the Hub, so it is not backed up or restored,
/// and a copy for other Machines does not have it.
const SCHEMA_V55_COLUMNS: &[(&str, &str, &str)] = &[("progress_message", "at", "TEXT")];

const SCHEMA_V55: &str = r#"
CREATE TABLE IF NOT EXISTS said_away (
  hub_board_id TEXT PRIMARY KEY,
  message TEXT NOT NULL,
  away INTEGER NOT NULL,
  at TEXT NOT NULL,
  is_not_understood INTEGER NOT NULL DEFAULT 0,
  is_told INTEGER NOT NULL DEFAULT 0
);
"#;

/// v56 (M17) records the Steps that the Developer Agent of an item has last reported, see
/// [`crate::domain::Steps`]. An item without a row has reported none in this round of work.
///
/// They say how far an agent is at the moment, and a restored item has no agent. So a backup
/// leaves them out, and a restored board begins without any. A copy for other Machines has them,
/// because the board there shows them as well.
const SCHEMA_V56: &str = r#"
CREATE TABLE IF NOT EXISTS item_steps (
  item_id INTEGER PRIMARY KEY REFERENCES item(id),
  done INTEGER NOT NULL,
  total INTEGER NOT NULL,
  CHECK(total BETWEEN 1 AND 99 AND done BETWEEN 0 AND total)
);
"#;

/// v58 (M17) records for a dependency which branch still has to be merged into which Base Branch,
/// see [`crate::domain::UnmergedWork`]. Both are `NULL` if there is none, or if nobody has looked.
///
/// Only Git knows that, and whoever moves the Start Queue on looks first. It is in the database so
/// that everybody who shows the queue says the same, also with a copy on another Machine, which
/// has no such branch. A backup leaves it out, like the queue: it is about one repository now.
const SCHEMA_V58_COLUMNS: &[(&str, &str, &str)] = &[
    ("item_dependency", "unmerged_branch", "TEXT"),
    ("item_dependency", "unmerged_base", "TEXT"),
];

/// v59 (M17) adds why the Base Branch of a Machine did not follow, as the Machine tells its Main
/// Machine in `has`.
///
/// `machine_commits.not_followed` is the last `not_followed` object of that Machine, as JSON, or
/// NULL if its last `has` had none. `received_base.told_not_followed` is what this computer last
/// told its Main Machine, so that it says it again only when it changes.
///
/// Like the messages, this is between the computer and the Hub, so it is not backed up or
/// restored, and a copy for other Machines does not have it.
const SCHEMA_V59_COLUMNS: &[(&str, &str, &str)] = &[
    ("machine_commits", "not_followed", "TEXT"),
    ("received_base", "told_not_followed", "TEXT"),
];

/// v60 (M17) has a Rework wait on the other Machine for the commits that its agent has to merge.
///
/// `received_dispatch.rework_message` is the id of the last `rework` message, also once its Rework
/// has begun: the Main Machine may repeat it, and no agent may get it twice. `rework_lacks` is a
/// JSON array of the commits that the Rework waits for, NULL if it does not. The Main Machine has
/// been told of that, so it stays there until the Rework begins. It is empty if what the Main
/// Machine was told for an earlier Rework counts for this one.
///
/// `dispatch.rework_problem` says why the second message has gone without its Bundle, for the
/// human if the Machine still lacks commits then.
///
/// As for both tables, a backup leaves it out.
const SCHEMA_V60_COLUMNS: &[(&str, &str, &str)] = &[
    ("received_dispatch", "rework_message", "TEXT"),
    ("received_dispatch", "rework_lacks", "TEXT"),
    ("dispatch", "rework_problem", "TEXT"),
];

/// v61 (M17) records since when the Developer Agent of an item is Waiting for Approval while the
/// item is in Review. Reviewers and Finalizers have had that in their rounds since v25. The
/// agents of this computer are seen with the next sync. One at another Machine has said it
/// already and does not repeat it, so its item takes it over from the Dispatch.
///
/// It is about an agent that is there now, so it is not backed up or restored. A copy for other
/// Machines has it, because the board there shows the item in the same column.
const SCHEMA_V61_COLUMNS: &[(&str, &str, &str)] = &[("item", "agent_waiting_since", "TEXT")];

const SCHEMA_V61: &str = "
UPDATE item SET agent_waiting_since = (
  SELECT strftime('%Y-%m-%dT%H:%M:%SZ', d.agent_status_at) FROM dispatch d
  WHERE d.item_id = item.id AND d.ended_at IS NULL AND d.agent_status = 'blocked'
) WHERE status = 'review';
";

/// v62 (M17) adds Focus Requests, with which one Machine asks another to have Herdr show an agent
/// there.
///
/// `asked_focus` has those from this computer, by the id of the `focus` message. `state` says what
/// has become of one; `machine`, `code` and `reason` are from the answer. If the Main Machine has
/// passed it on for another Machine, `for_message` is what that one had sent, and `for_machine` its
/// id. A row stays for as long as an answer can come, so that nobody takes a late one for trouble
/// with the item.
///
/// `received_focus` has those that have arrived here, until somebody sets out to do them. The
/// times are by the clock of the Hub, and `hub.clock_ahead_ms` says by how much that of this
/// computer is ahead.
///
/// They are over within a minute and belong to the messages, so they are not backed up or
/// restored, and a copy for other Machines does not have them.
const SCHEMA_V62_COLUMNS: &[(&str, &str, &str)] = &[("hub", "clock_ahead_ms", "INTEGER")];

const SCHEMA_V62: &str = r#"
CREATE TABLE IF NOT EXISTS asked_focus (
  seq INTEGER PRIMARY KEY,
  id TEXT NOT NULL UNIQUE,
  hub_board_id TEXT NOT NULL,
  to_machine TEXT NOT NULL,
  key TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  state TEXT NOT NULL CHECK(state IN ('open','late','focused','not_focused','not_understood',
                                      'not_sent','not_picked_up','refused')),
  machine TEXT,
  code TEXT,
  reason TEXT,
  for_message TEXT,
  for_machine TEXT
);
CREATE TABLE IF NOT EXISTS received_focus (
  seq INTEGER PRIMARY KEY,
  id TEXT NOT NULL UNIQUE,
  hub_board_id TEXT NOT NULL,
  from_machine TEXT NOT NULL,
  key TEXT NOT NULL,
  dispatch TEXT,
  expires_at TEXT NOT NULL
);
"#;

/// v63 (M17) records the tests that a Finalizer runs with `item finalize test`. While one goes on,
/// a Finalizer that has ended its turn waits for it and has not stopped.
///
/// `started_at` is NULL until the process that runs the test can be told from one that is gone,
/// and `ended_at` until the test has ended or that process is gone.
///
/// They only count for a merge that goes on, on the computer where they run. So a backup and a
/// copy for other Machines leave them out.
const SCHEMA_V63: &str = r#"
CREATE TABLE IF NOT EXISTS finalizer_test (
  id INTEGER PRIMARY KEY,
  finalize_id INTEGER NOT NULL REFERENCES item_finalize(id),
  started_at TEXT,
  ended_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_finalizer_test_round ON finalizer_test(finalize_id);
"#;

/// v64 (M17) has a Machine tell its Main Machine how far an agent has come and which checks it has
/// under way, together with how the agent is.
///
/// `dispatch.agent_check` is the `check` object of the last `agent` message, as JSON, or NULL if it
/// had none. The Steps go to `item_steps`, like those of an agent of this computer.
/// `awaits_new_round` says that a Rework was sent and that the Machine has not said since that its
/// agent has it: until then, neither of the two is about the Rework.
///
/// `received_dispatch.told_steps` (such as `2/5`) and `told_check` (JSON) are what this computer has
/// told the Main Machine last. `told_agent_at` is when that was, by the clock of this computer.
/// `replaceable_message` is the id of the last `agent` message if only these two had changed. As
/// long as the Hub does not have it, the next one takes its place.
///
/// Like the rest of the two tables, none of it is backed up or restored. A copy for other Machines
/// has it, because the board there shows the same.
const SCHEMA_V64_COLUMNS: &[(&str, &str, &str)] = &[
    ("dispatch", "agent_check", "TEXT"),
    ("dispatch", "awaits_new_round", "INTEGER NOT NULL DEFAULT 0"),
    ("received_dispatch", "told_steps", "TEXT"),
    ("received_dispatch", "told_check", "TEXT"),
    ("received_dispatch", "told_agent_at", "TEXT"),
    ("received_dispatch", "replaceable_message", "TEXT"),
];

/// v65 (M17) records the items that are Prepared Ahead: the round `finalize_id` waits in the Merge
/// Queue, and is merged and tested on top of the one that is being merged, `after_id`.
///
/// `started_from` is the commit of the item, and `built_on` that of the item before it, which the
/// Base Branch does not have yet. Both are together in `checkout` only, on no branch. A round is
/// not prepared on the same `built_on` twice, and nothing with one of them is merged before the
/// Base Branch has it. `is_removed` says that nothing is left of it, neither the checkout nor a tab.
///
/// It is about checkouts and agents of one computer. So a backup and a copy for other Machines
/// leave it out.
const SCHEMA_V65: &str = r#"
CREATE TABLE IF NOT EXISTS merge_ahead (
  id INTEGER PRIMARY KEY,
  item_id INTEGER NOT NULL REFERENCES item(id),
  finalize_id INTEGER NOT NULL REFERENCES item_finalize(id),
  after_id INTEGER NOT NULL REFERENCES item_finalize(id),
  started_from TEXT NOT NULL,
  built_on TEXT NOT NULL,
  checkout TEXT NOT NULL,
  state TEXT NOT NULL CHECK(state IN ('starting','preparing','ready','failed','used','void')),
  started_at TEXT NOT NULL,
  briefed_at TEXT,
  agent TEXT,
  pane_id TEXT,
  workspace_id TEXT,
  tab_id TEXT,
  herdr_socket TEXT,
  token TEXT,
  start_tab_id TEXT,
  note TEXT,
  needs_rework INTEGER NOT NULL DEFAULT 0,
  is_removed INTEGER NOT NULL DEFAULT 0
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_merge_ahead_open
  ON merge_ahead(finalize_id) WHERE state IN ('starting','preparing','ready','failed');
CREATE INDEX IF NOT EXISTS idx_merge_ahead_item ON merge_ahead(item_id);
CREATE INDEX IF NOT EXISTS idx_merge_ahead_after ON merge_ahead(after_id);
"#;

/// v66 (M17) lets a fallback review while the configured Reviewer is short of its quota.
///
/// `item_review.agent_kind` is the kind of the Reviewer, which only the history had so far.
/// `instead_of_json` is why it is the fallback, as a `Shortage`. That has the numbers of one
/// window of the quota and nothing about the account. The step `checking_quota` of an Automatic
/// Review is for a Reviewer that has stopped without a verdict, maybe because of its quota.
///
/// Like the rest of a review round, all of it is not backed up or restored. The history is, and
/// it says who has reviewed and why. A copy for other Machines has the columns.
const SCHEMA_V66_COLUMNS: &[(&str, &str, &str)] = &[
    ("item_review", "agent_kind", "TEXT"),
    ("item_review", "instead_of_json", "TEXT"),
];

const SCHEMA_V66: &str = "
UPDATE item_review AS r SET agent_kind = (
  SELECT json_extract(e.payload_json, '$.agent_kind') FROM item_event e
  WHERE e.item_id = r.item_id AND e.kind = 'review_requested' AND e.at = r.requested_at
  ORDER BY e.id DESC LIMIT 1
) WHERE r.agent_kind IS NULL;
";

/// v67 (M18) records the tests that a Reviewer runs with `item review test` in the table of those
/// of a Finalizer, see v63. A test belongs to one review round or to one merge.
///
/// The table has kept its name, so a test that an older version runs during the update can still
/// say that it has ended.
const SCHEMA_V67_COLUMNS: &[(&str, &str, &str)] = &[(
    "finalizer_test",
    "review_id",
    "INTEGER REFERENCES item_review(id) CHECK((review_id IS NULL) <> (finalize_id IS NULL))",
)];

const SCHEMA_V67: &str = "
CREATE INDEX IF NOT EXISTS idx_finalizer_test_review ON finalizer_test(review_id);
";

/// v68 (M18) has the copies of a board say how the agents on its Main Machine are.
///
/// `seen_agent` is how each one was when a sync last looked, by the session that it is in.
/// `shown_agent` is what the copies say, since `at`, when `last_event` was the last one in the
/// history of the item. In both, `link` is the event that has linked the item to the agent, and
/// what they say only counts for that link. `status` is in the words of Herdr, or `gone`.
///
/// `item_check.shown_ahead` is what the copies say about the place of a round in the Check Queue,
/// and `shown_ahead_at` since when. It only counts while the round waits.
///
/// It is about agents and processes that are there now, so it is not backed up or restored. The
/// copies have all of it but `seen_agent`, which changes more often than they are to be sent.
const SCHEMA_V68_COLUMNS: &[(&str, &str, &str)] = &[
    ("item_check", "shown_ahead", "INTEGER"),
    ("item_check", "shown_ahead_at", "TEXT"),
];

const SCHEMA_V68: &str = r#"
CREATE TABLE IF NOT EXISTS seen_agent (
  item_id INTEGER PRIMARY KEY REFERENCES item(id),
  link INTEGER,
  herdr_socket TEXT NOT NULL,
  status TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS shown_agent (
  item_id INTEGER PRIMARY KEY REFERENCES item(id),
  link INTEGER,
  status TEXT NOT NULL,
  at TEXT NOT NULL,
  last_event INTEGER NOT NULL
);
"#;

/// v69 (M19) records what a Developer Agent runs with `item test` in the table of the tests of
/// Reviewers and Finalizers, see v63 and v67. Each one belongs to an item, a review round or a merge.
///
/// That of an item has no round of its own. `superseded_at` says that another round of work has
/// begun since, whose agent does not wait for it. It is NULL for the tests of the others.
const SCHEMA_V69_COLUMNS: &[(&str, &str, &str)] = &[
    ("finalizer_test", "item_id", "INTEGER REFERENCES item(id)"),
    ("finalizer_test", "superseded_at", "TEXT"),
];

const SCHEMA_V69: &str = "
CREATE INDEX IF NOT EXISTS idx_finalizer_test_item ON finalizer_test(item_id);
";

/// v70 (M21) records what a Hub refused for good, or that what answers there is not a Hub for
/// herdr-scrum. `stopped` has that reason, and `stopped_reason` says in words what happened and
/// what the human can do. Retrying such an error changes nothing, so the connection waits until
/// `hub connect`, `hub status` or an update has helped.
///
/// It belongs to the connection of this computer, so it is not backed up or restored, and a copy
/// for other Machines does not have it.
const SCHEMA_V70_COLUMNS: &[(&str, &str, &str)] = &[("hub", "stopped_reason", "TEXT")];

/// v71 (M20) has the copies of a board say what the human calls the Machines on its Main Machine.
///
/// It is what the settings there said when the last copy was made. They belong to the computer and
/// not to a board, so every copy has all of them, and deleting a board changes nothing. The
/// settings are not backed up or restored, and neither is this.
///
/// Without a rowid, the same aliases make the same bytes, in whatever order they were written.
const SCHEMA_V71: &str = "
CREATE TABLE IF NOT EXISTS machine_alias (
  name TEXT PRIMARY KEY,
  alias TEXT NOT NULL
) WITHOUT ROWID;
";
