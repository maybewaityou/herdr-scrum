//! Tests of the versions that have a file of their own, with a list made up for them.

use std::path::{Path, PathBuf};
use std::process::Command;

use rusqlite::Connection;

use super::{
    LAST_IN_THIS_FILE, VERSIONS, Version, add_columns, last_number, migrate_through,
    schema_version, widen_check,
};

/// What a version may do: add a table, add to one that is there, and rebuild one that others refer
/// to. Each step notes that it was taken.
const MADE_UP: &[Version] = &[
    Version {
        name: "v72",
        upgrade: |conn| {
            conn.execute_batch("CREATE TABLE taken (step TEXT); INSERT INTO taken VALUES ('v72');")
        },
    },
    Version {
        name: "v73",
        upgrade: |conn| {
            add_columns(conn, &[("item", "colour", "TEXT")])?;
            conn.execute_batch(
                "CREATE TABLE palette (colour TEXT); INSERT INTO taken VALUES ('v73');",
            )
        },
    },
    Version {
        name: "v74",
        upgrade: |conn| {
            widen_check(
                conn,
                "item",
                "CHECK(kind IN ('story','task','bug','infra','spike','improvement'))",
                "CHECK(kind IN ('story','task','bug','infra','spike','improvement','chore'))",
            )?;
            conn.execute_batch("INSERT INTO taken VALUES ('v74');")
        },
    },
];

fn open(path: &Path) -> Connection {
    let conn = Connection::open(path).expect("open");
    conn.execute_batch("PRAGMA foreign_keys = ON;")
        .expect("foreign keys");
    conn
}

/// A database of 0.3.0, whose items have a history, reviews and dependencies.
fn v20_database(path: &Path) -> Connection {
    let conn = open(path);
    conn.execute_batch(include_str!("../../../tests/fixtures/scrum-v20.sql"))
        .expect("v20 database");
    conn
}

fn version(conn: &Connection) -> i64 {
    schema_version(conn).expect("version")
}

/// The steps that were taken, in their order.
fn taken(conn: &Connection) -> String {
    let sql = "SELECT group_concat(step, ' ' ORDER BY rowid) FROM taken";
    conn.query_row(sql, [], |row| row.get(0)).expect("taken")
}

fn count(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0))
        .unwrap_or_else(|error| panic!("{sql}: {error}"))
}

#[test]
fn the_listed_versions_follow_those_of_the_file() {
    let temp = tempfile::tempdir().expect("tempdir");
    let new = open(&temp.path().join("new.db"));
    let old = v20_database(&temp.path().join("old.db"));
    let (items, events) = (
        "SELECT COUNT(*) FROM item",
        "SELECT COUNT(*) FROM item_event",
    );
    let before = (count(&old, items), count(&old, events));

    for conn in [&new, &old] {
        migrate_through(conn, MADE_UP).expect("migrate");

        assert_eq!(version(conn), last_number(MADE_UP));
        assert_eq!(taken(conn), "v72 v73 v74");
        // `v74` has switched them off for a moment.
        assert_eq!(count(conn, "PRAGMA foreign_keys"), 1);

        migrate_through(conn, MADE_UP).expect("nothing is left to do");
        assert_eq!(taken(conn), "v72 v73 v74");
    }
    assert_eq!((count(&old, items), count(&old, events)), before);
    old.execute("UPDATE item SET kind = 'chore', colour = 'red'", [])
        .expect("what the versions have added");
}

#[test]
fn after_a_step_that_failed_the_next_attempt_goes_on_from_there() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("scrum.db");
    let conn = v20_database(&path);
    conn.execute_batch("CREATE TABLE palette (mine TEXT);")
        .expect("what is in the way of v73");
    drop(conn);

    for _ in 0..2 {
        let conn = open(&path);
        let error = migrate_through(&conn, MADE_UP).expect_err("v73 must fail");
        assert!(error.to_string().contains("palette"), "{error}");
        assert_eq!(version(&conn), 72);
        assert_eq!(taken(&conn), "v72");
    }

    let conn = open(&path);
    conn.execute_batch("DROP TABLE palette;")
        .expect("clear the way");
    migrate_through(&conn, MADE_UP).expect("go on");
    assert_eq!(version(&conn), 74);
    assert_eq!(taken(&conn), "v72 v73 v74");
}

#[test]
fn a_database_of_a_newer_build_is_left_alone() {
    let conn = Connection::open_in_memory().expect("open");
    conn.pragma_update(None, "user_version", 75).expect("newer");

    migrate_through(&conn, MADE_UP).expect("nothing to do");

    assert_eq!(version(&conn), 75);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM sqlite_schema"), 0);
}

/// The first of `versions` that does not have the number after the one before it.
fn misnumbered(versions: &[Version]) -> Option<&'static str> {
    (LAST_IN_THIS_FILE + 1..)
        .zip(versions)
        .find(|(expected, version)| version.number() != *expected)
        .map(|(_, version)| version.name)
}

#[test]
fn the_versions_are_numbered_one_by_one() {
    assert_eq!(
        misnumbered(VERSIONS),
        None,
        "give it the number after that of the line before it in `versions!`"
    );

    let wrong = |names: &[&'static str]| {
        let versions = names.iter().map(|name| Version {
            name,
            upgrade: |_| Ok(()),
        });
        misnumbered(&versions.collect::<Vec<_>>())
    };
    assert_eq!(wrong(&["v72", "v73", "v74"]), None);
    assert_eq!(wrong(&["v72", "v74"]), Some("v74"), "a gap");
    assert_eq!(wrong(&["v72", "v73", "v73"]), Some("v73"), "twice");
    assert_eq!(wrong(&["v73", "v72"]), Some("v73"), "the wrong order");
    assert_eq!(wrong(&["v71", "v72"]), Some("v71"), "one of the file");
}

/// The files next to this one, which has to be among them.
fn files() -> Vec<PathBuf> {
    let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/src/store/migrations");
    let files: Vec<PathBuf> = std::fs::read_dir(directory)
        .expect("directory")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.extension().is_some_and(|it| it == "rs"))
        .collect();
    assert!(files.iter().any(|path| path.ends_with("tests.rs")));
    files
}

/// The compiler says nothing about a file that no list names, and no database would get there.
#[test]
fn every_version_with_a_file_is_listed() {
    for path in files() {
        let name = path.file_stem().and_then(|stem| stem.to_str());
        let name = name.expect("UTF-8");
        assert!(
            name == "tests" || VERSIONS.iter().any(|version| version.name == name),
            "add the line `{name},` to `versions!` in src/store/migrations.rs"
        );
    }
}

/// `cargo fmt` does not find modules that a macro declares.
#[test]
fn the_files_of_the_versions_are_formatted() {
    let mut rustfmt = Command::new("rustfmt");
    rustfmt.args(["--check", "--edition", "2024"]).args(files());
    let output = crate::process::output(&mut rustfmt).expect("run rustfmt");
    assert!(
        output.status.success(),
        "run `rustfmt --edition 2024 src/store/migrations/*.rs`\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
