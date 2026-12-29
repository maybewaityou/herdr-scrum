//! Backups of the whole database, made before an upgrade changes its schema.
//!
//! They lie next to the database, named `scrum-v<schema>-<time in UTC>.db`.
//! The caller holds the migration lock, so only one process works on them.

use std::path::{Path, PathBuf};

use jiff::civil::DateTime;
use jiff::{Timestamp, ToSpan, tz::TimeZone};
use rusqlite::Connection;
use rusqlite::backup::{Backup, StepResult};

use super::StoreError;
use crate::store::migrations::SCHEMA_VERSION;

/// How many backups to keep.
const KEEP: usize = 3;

const TIME_FORMAT: &str = "%Y%m%d-%H%M%S";

/// Back up the database that `conn` has open at `database`, which has the
/// schema `version`.
pub(super) fn create(conn: &Connection, database: &Path, version: i64) -> Result<(), StoreError> {
    // A process that dies halfway must not leave a file that looks complete.
    let partial = database.with_extension("backup.tmp");
    let result = remove_leftover(&partial)
        .and_then(|()| copy(conn, &partial))
        .and_then(|()| Ok(std::fs::rename(&partial, unused_path(database, version))?));
    result.map_err(|error| {
        let _ = std::fs::remove_file(&partial);
        StoreError::UpgradeBackupFailed {
            from: version,
            to: SCHEMA_VERSION,
            dir: directory(database).to_path_buf(),
            reason: error.to_string(),
        }
    })
}

/// Delete all but the newest backups. This is a best effort, because a backup
/// too many is no reason to keep the user from the board.
pub(super) fn prune(database: &Path) {
    let Ok(entries) = std::fs::read_dir(directory(database)) else {
        return;
    };
    let mut backups: Vec<(DateTime, PathBuf)> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter_map(|path| Some((backup_time(&path, database)?, path)))
        .collect();
    backups.sort();
    backups.reverse();
    for (_, path) in backups.iter().skip(KEEP) {
        let _ = std::fs::remove_file(path);
    }
}

fn remove_leftover(partial: &Path) -> Result<(), StoreError> {
    match std::fs::remove_file(partial) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

fn copy(conn: &Connection, to: &Path) -> Result<(), StoreError> {
    copy_into(conn, &mut Connection::open(to)?)
}

/// Copy the database as of one moment. Unlike a copy of the file, this includes
/// what other processes have committed to the WAL but not yet to the file, and
/// nothing that they commit in the meantime.
pub(super) fn copy_into(conn: &Connection, target: &mut Connection) -> Result<(), StoreError> {
    // All pages in one step, because the source is only locked within a step.
    match Backup::new(conn, target)?.step(-1)? {
        StepResult::Done => Ok(()),
        _ => Err(std::io::Error::other("the database is locked by another process").into()),
    }
}

/// The name for a backup made now. If it is taken, a later time keeps both the
/// earlier backup and the order.
fn unused_path(database: &Path, version: i64) -> PathBuf {
    let mut time = TimeZone::UTC.to_datetime(Timestamp::now());
    loop {
        let name = format!(
            "{}-v{version}-{}.db",
            stem(database),
            time.strftime(TIME_FORMAT)
        );
        let path = database.with_file_name(name);
        if !path.exists() {
            return path;
        }
        time = time.saturating_add(1.second());
    }
}

/// When the backup of `database` at `path` was made, or `None` if `path` is any
/// other file.
fn backup_time(path: &Path, database: &Path) -> Option<DateTime> {
    let (version, time) = path
        .file_name()?
        .to_str()?
        .strip_prefix(&stem(database))?
        .strip_prefix("-v")?
        .strip_suffix(".db")?
        .split_once('-')?;
    version.parse::<u32>().ok()?;
    DateTime::strptime(TIME_FORMAT, time).ok()
}

fn stem(database: &Path) -> String {
    let stem = database.file_stem().unwrap_or_default();
    stem.to_string_lossy().into_owned()
}

fn directory(database: &Path) -> &Path {
    database.parent().unwrap_or(Path::new("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::BTreeSet;
    use std::sync::Barrier;

    use crate::store::sqlite::Store;
    use crate::store::sqlite::test_support::v1_database;

    fn names(dir: &Path) -> BTreeSet<String> {
        std::fs::read_dir(dir)
            .expect("read dir")
            .map(|entry| entry.expect("entry").file_name())
            .map(|name| name.into_string().expect("utf-8 name"))
            .collect()
    }

    /// The backups of `database`, oldest first.
    fn backups(database: &Path) -> Vec<PathBuf> {
        let mut backups: Vec<_> = names(directory(database))
            .iter()
            .map(|name| database.with_file_name(name))
            .filter_map(|path| Some((backup_time(&path, database)?, path)))
            .collect();
        backups.sort();
        backups.into_iter().map(|(_, path)| path).collect()
    }

    fn number(database: &Path, sql: &str) -> i64 {
        Connection::open(database)
            .and_then(|conn| conn.query_row(sql, [], |row| row.get(0)))
            .unwrap_or_else(|error| panic!("{sql} on {}: {error}", database.display()))
    }

    fn schema(database: &Path) -> i64 {
        number(database, "PRAGMA user_version")
    }

    fn assert_intact(database: &Path) {
        let report: String = Connection::open(database)
            .and_then(|conn| conn.query_row("PRAGMA integrity_check", [], |row| row.get(0)))
            .expect("integrity check");
        assert_eq!(report, "ok");
    }

    #[test]
    fn an_upgrade_keeps_the_old_database_as_a_backup() {
        let temp = tempfile::tempdir().expect("tempdir");
        let database = temp.path().join("scrum.db");
        v1_database(&database);

        drop(Store::open(&database).expect("upgrade"));

        assert_eq!(schema(&database), SCHEMA_VERSION);
        let backups = backups(&database);
        let [backup] = backups.as_slice() else {
            panic!("expected one backup: {backups:?}");
        };
        let name = backup.file_name().and_then(|name| name.to_str()).unwrap();
        assert!(name.starts_with("scrum-v1-2"), "name: {name}");
        // One file is all there is to it, and nothing else is left behind.
        assert_eq!(
            names(temp.path()),
            BTreeSet::from(["scrum.db", "scrum.migrate.lock", name].map(String::from))
        );
        assert_eq!(schema(backup), 1);
        assert_eq!(number(backup, "SELECT COUNT(*) FROM item"), 1);
        assert_intact(backup);

        // Going back is copying the backup over the database.
        std::fs::copy(backup, &database).expect("go back");
        let store = Store::open(&database).expect("upgrade again");
        assert!(store.get_item(1, "S-1").expect("item").is_some());
    }

    #[test]
    fn new_and_current_databases_are_not_backed_up() {
        let temp = tempfile::tempdir().expect("tempdir");
        let database = temp.path().join("scrum.db");

        drop(Store::open(&database).expect("create"));
        drop(Store::open(&database).expect("reopen"));

        assert_eq!(backups(&database), Vec::<PathBuf>::new());
    }

    #[test]
    fn without_a_backup_there_is_no_upgrade() {
        let temp = tempfile::tempdir().expect("tempdir");
        let database = temp.path().join("scrum.db");
        v1_database(&database);
        let before = std::fs::read(&database).expect("read");
        // A directory in its place keeps the backup from being written.
        let obstacle = temp.path().join("scrum.backup.tmp");
        std::fs::create_dir(&obstacle).expect("obstacle");

        let Err(error) = Store::open(&database) else {
            panic!("must not upgrade without a backup");
        };

        let StoreError::UpgradeBackupFailed { reason, .. } = &error else {
            panic!("unexpected error: {error}");
        };
        assert!(!reason.is_empty());
        let message = error.to_string();
        for expected in [
            format!("not upgraded from schema v1 to v{SCHEMA_VERSION}"),
            temp.path().display().to_string(),
            reason.clone(),
        ] {
            assert!(message.contains(&expected), "no `{expected}`: {message}");
        }
        assert_eq!(std::fs::read(&database).expect("read"), before);
        assert_eq!(backups(&database), Vec::<PathBuf>::new());

        std::fs::remove_dir(&obstacle).expect("remove obstacle");
        drop(Store::open(&database).expect("upgrade"));
        assert_eq!(schema(&database), SCHEMA_VERSION);
    }

    #[test]
    fn what_a_killed_process_left_is_replaced() {
        let temp = tempfile::tempdir().expect("tempdir");
        let database = temp.path().join("scrum.db");
        v1_database(&database);
        std::fs::write(temp.path().join("scrum.backup.tmp"), "half a backup").expect("leftover");

        drop(Store::open(&database).expect("upgrade"));

        assert!(!names(temp.path()).contains("scrum.backup.tmp"));
        assert_intact(&backups(&database)[0]);
    }

    #[test]
    fn only_the_newest_backups_are_kept() {
        let temp = tempfile::tempdir().expect("tempdir");
        let database = temp.path().join("scrum.db");
        v1_database(&database);
        // The time decides, not the version: v9 sorts after v10 as text, and
        // going back to an old release makes its version the newest again.
        let old = [
            "scrum-v9-20260101-000000.db",
            "scrum-v10-20260201-000000.db",
            "scrum-v2-20260301-000000.db",
        ];
        let others = [
            "scrum-v9-20250101-000000.db.bak",
            "scrum-v9-20250101-000000-mine.db",
            "scrum-before-update.db",
            "other-v9-20250101-000000.db",
            "board-demo-20250101-000000.json",
        ];
        for name in old.iter().chain(&others) {
            std::fs::write(temp.path().join(name), "").expect("write");
        }

        drop(Store::open(&database).expect("upgrade"));

        let kept = backups(&database);
        assert_eq!(kept.len(), KEEP);
        assert_eq!(kept[0], temp.path().join(old[1]));
        assert_eq!(kept[1], temp.path().join(old[2]));
        let names = names(temp.path());
        for name in others {
            assert!(names.contains(name), "{name} is not ours to delete");
        }
    }

    #[test]
    fn a_failing_upgrade_does_not_push_out_the_first_backup() {
        let temp = tempfile::tempdir().expect("tempdir");
        let database = temp.path().join("scrum.db");
        v1_database(&database);
        // v5 creates this table, so the upgrade stops there every time.
        Connection::open(&database)
            .and_then(|conn| conn.execute_batch("CREATE TABLE item_dependency (id INTEGER);"))
            .expect("break the upgrade");

        for _ in 0..=KEEP {
            assert!(Store::open(&database).is_err(), "the upgrade must fail");
        }

        let backups = backups(&database);
        assert_eq!(backups.len(), KEEP + 1, "{backups:?}");
        assert_eq!(schema(&backups[0]), 1, "the state before the first attempt");
    }

    #[test]
    fn several_processes_make_one_backup() {
        for _ in 0..5 {
            let temp = tempfile::tempdir().expect("tempdir");
            let database = temp.path().join("scrum.db");
            v1_database(&database);
            let ready = Barrier::new(8);

            std::thread::scope(|scope| {
                for _ in 0..8 {
                    scope.spawn(|| {
                        ready.wait();
                        Store::open(&database).expect("open");
                    });
                }
            });

            let backups = backups(&database);
            assert_eq!(backups.len(), 1, "{backups:?}");
            assert_eq!(schema(&backups[0]), 1);
        }
    }

    #[test]
    fn a_backup_is_complete_while_another_process_writes() {
        const ITEMS: &str = "SELECT COUNT(*) FROM item";
        const EVENTS: &str = "SELECT COUNT(*) FROM item_event";

        let temp = tempfile::tempdir().expect("tempdir");
        let database = temp.path().join("scrum.db");
        v1_database(&database);
        // Every transaction adds an item together with its event.
        let write = |conn: &mut Connection, key: i64| {
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO item (board_id, key, kind, title, status, created_at, updated_at)
                 VALUES (1, 'W-' || ?1, 'task', hex(randomblob(4000)), 'ready', '', '')",
                [key],
            )?;
            let item = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO item_event (item_id, at, kind, note)
                 VALUES (?1, '', 'created', hex(randomblob(4000)))",
                [item],
            )?;
            tx.commit()
        };
        let mut writer = Connection::open(&database).expect("writer");
        writer
            .execute_batch("PRAGMA journal_mode = WAL; DELETE FROM item;")
            .expect("prepare");
        for key in 0..100 {
            write(&mut writer, key).expect("write");
        }

        let mut made = 0;
        std::thread::scope(|scope| {
            let writing = scope.spawn(|| {
                for key in 100..500 {
                    write(&mut writer, key).expect("write");
                }
            });
            let conn = Connection::open(&database).expect("open");
            while made == 0 || !writing.is_finished() {
                let before: i64 = conn
                    .query_row(ITEMS, [], |row| row.get(0))
                    .expect("count items");
                create(&conn, &database, 1).expect("back up");
                made += 1;
                let backup = backups(&database).pop().expect("backup");
                assert_intact(&backup);
                let items = number(&backup, ITEMS);
                assert!(items >= before, "{items} of {before} items");
                assert_eq!(items, number(&backup, EVENTS), "half a transaction");
            }
        });
        assert_eq!(backups(&database).len(), made, "none replaces another");
    }
}
