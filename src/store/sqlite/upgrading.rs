//! Tests that databases from older releases upgrade to the current schema.

use std::collections::BTreeMap;

use rusqlite::Connection;
use rusqlite::types::Value;

use super::Store;
use super::test_support::v20_database;
use crate::store::migrations::{self, SCHEMA_VERSION};

/// The tables of schema v20, the ones the fixture fills.
const V20_TABLES: [&str; 10] = [
    "board",
    "facilitator_mark",
    "item",
    "item_dependency",
    "item_event",
    "item_finalize",
    "item_review",
    "product_goal",
    "sprint",
    "sprint_snapshot",
];

/// What a schema looks like from the outside: the definitions of its tables and
/// indexes, and the columns and indexes of every table.
#[derive(Debug, PartialEq, Eq)]
struct SchemaShape {
    objects: Vec<(String, String)>,
    tables: Vec<(String, Vec<String>)>,
}

fn quote_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn quote_identifier(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

fn normalized_sql(sql: &str) -> String {
    sql.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn table_names(conn: &Connection) -> Vec<String> {
    conn.prepare(
        "SELECT name FROM sqlite_schema
         WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
         ORDER BY name",
    )
    .expect("prepare tables")
    .query_map([], |row| row.get(0))
    .expect("query tables")
    .collect::<Result<_, _>>()
    .expect("read tables")
}

fn column_names(conn: &Connection, table: &str) -> Vec<String> {
    let sql = format!(
        "SELECT name FROM pragma_table_info({}) ORDER BY cid",
        quote_literal(table)
    );
    conn.prepare(&sql)
        .expect("prepare columns")
        .query_map([], |row| row.get(0))
        .expect("query columns")
        .collect::<Result<_, _>>()
        .expect("read columns")
}

fn rows(conn: &Connection, table: &str, columns: &[String]) -> Vec<Vec<Value>> {
    let list = columns
        .iter()
        .map(|column| quote_identifier(column))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT {list} FROM {} ORDER BY rowid",
        quote_identifier(table)
    );
    let column_count = columns.len();
    conn.prepare(&sql)
        .expect("prepare rows")
        .query_map([], |row| {
            (0..column_count)
                .map(|index| row.get::<_, Value>(index))
                .collect::<Result<Vec<_>, _>>()
        })
        .expect("query rows")
        .collect::<Result<_, _>>()
        .expect("read rows")
}

fn count(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0))
        .unwrap_or_else(|error| panic!("{sql}: {error}"))
}

fn strings(conn: &Connection, sql: &str) -> Vec<String> {
    conn.prepare(sql)
        .unwrap_or_else(|error| panic!("{sql}: {error}"))
        .query_map([], |row| row.get(0))
        .unwrap_or_else(|error| panic!("{sql}: {error}"))
        .collect::<Result<_, _>>()
        .unwrap_or_else(|error| panic!("{sql}: {error}"))
}

fn table_shape(conn: &Connection, table: &str) -> Vec<String> {
    let columns_sql = format!(
        "SELECT cid, name, type, \"notnull\", dflt_value, pk
         FROM pragma_table_info({}) ORDER BY cid",
        quote_literal(table)
    );
    let columns = conn
        .prepare(&columns_sql)
        .expect("prepare column shape")
        .query_map([], |row| {
            Ok(format!(
                "{}|{}|{}|{}|{:?}|{}",
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })
        .expect("query column shape")
        .collect::<Result<Vec<_>, _>>()
        .expect("read column shape");

    let indexes_sql = format!(
        "SELECT name, \"unique\", origin, partial
         FROM pragma_index_list({}) ORDER BY name",
        quote_literal(table)
    );
    let mut indexes = conn
        .prepare(&indexes_sql)
        .expect("prepare index shape")
        .query_map([], |row| {
            Ok(format!(
                "{}|unique={}|origin={}|partial={}",
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })
        .expect("query index shape")
        .collect::<Result<Vec<_>, _>>()
        .expect("read index shape");
    indexes.sort();

    columns.into_iter().chain(indexes).collect()
}

fn schema_shape(conn: &Connection) -> SchemaShape {
    let objects = conn
        .prepare(
            "SELECT type, name, tbl_name, sql FROM sqlite_schema
             WHERE name NOT LIKE 'sqlite_%' AND sql IS NOT NULL
             ORDER BY type, name",
        )
        .expect("prepare schema objects")
        .query_map([], |row| {
            Ok((
                format!(
                    "{} {} on {}",
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ),
                normalized_sql(&row.get::<_, String>(3)?),
            ))
        })
        .expect("query schema objects")
        .collect::<Result<Vec<_>, _>>()
        .expect("read schema objects");
    let tables = table_names(conn)
        .into_iter()
        .map(|table| {
            let shape = table_shape(conn, &table);
            (table, shape)
        })
        .collect();
    SchemaShape { objects, tables }
}

/// The fixture is a real v20 schema with every kind of content, so an upgrade
/// from it exercises the same steps as a database that 0.3.0 left behind.
#[test]
fn a_v20_database_upgrades_without_losing_content_or_changing_the_schema() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("scrum.db");
    v20_database(&path);

    let original = {
        let conn = Connection::open(&path).expect("open v20");
        conn.execute_batch("PRAGMA foreign_keys = ON;")
            .expect("foreign keys");
        assert_eq!(migrations::schema_version(&conn).expect("version"), 20);
        assert_eq!(table_names(&conn), V20_TABLES);

        // The fixture must really cover the content the upgrade has to keep.
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM board"), 2);
        assert_eq!(
            strings(&conn, "SELECT DISTINCT state FROM sprint ORDER BY state").join(","),
            "active,cancelled,closed"
        );
        assert_eq!(
            strings(&conn, "SELECT DISTINCT status FROM item ORDER BY status").join(","),
            "backlog,blocked,cancelled,done,in_progress,ready,review"
        );
        assert_eq!(
            strings(&conn, "SELECT DISTINCT kind FROM item ORDER BY kind").join(","),
            "bug,improvement,spike,story,task"
        );
        assert_eq!(
            count(
                &conn,
                "SELECT COUNT(*) FROM item WHERE parent_id IS NOT NULL"
            ),
            2
        );
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM item_dependency"), 3);
        assert_eq!(
            count(
                &conn,
                "SELECT COUNT(*) FROM item WHERE archived_at IS NOT NULL"
            ),
            2
        );
        assert_eq!(
            count(
                &conn,
                "SELECT COUNT(*) FROM item WHERE labels IS NOT NULL AND labels <> '[]'"
            ),
            19
        );
        assert_eq!(
            strings(
                &conn,
                "SELECT DISTINCT state FROM item_review ORDER BY state"
            )
            .join(","),
            "approved,pending,rejected"
        );
        assert_eq!(
            strings(
                &conn,
                "SELECT DISTINCT state FROM item_finalize ORDER BY state"
            )
            .join(","),
            "completed,failed,pending"
        );
        assert!(
            count(
                &conn,
                "SELECT COUNT(*) FROM item_event
                 WHERE kind = 'dod_checked' AND payload_json IS NOT NULL"
            ) >= 6
        );
        assert!(
            count(
                &conn,
                "SELECT COUNT(*) FROM item_review WHERE dod_json IS NOT NULL"
            ) >= 5
        );
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM sprint_snapshot"), 10);
        assert_eq!(
            strings(
                &conn,
                "SELECT DISTINCT state FROM product_goal ORDER BY state"
            )
            .join(","),
            "abandoned,achieved,active"
        );
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM product_goal"), 4);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM facilitator_mark"), 3);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM item_event"), 132);

        let mut original = BTreeMap::new();
        for table in V20_TABLES {
            let columns = column_names(&conn, table);
            let table_rows = rows(&conn, table, &columns);
            assert!(!table_rows.is_empty(), "{table} is empty in the fixture");
            original.insert(table.to_string(), (columns, table_rows));
        }
        original
    };

    Store::open(&path).expect("upgrade the v20 database");

    let conn = Connection::open(&path).expect("reopen upgraded");
    conn.execute_batch("PRAGMA foreign_keys = ON;")
        .expect("foreign keys");
    assert_eq!(
        migrations::schema_version(&conn).expect("version"),
        SCHEMA_VERSION
    );
    assert_eq!(
        conn.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))
            .expect("integrity check"),
        "ok"
    );
    assert_eq!(
        count(&conn, "SELECT COUNT(*) FROM pragma_foreign_key_check"),
        0
    );

    // Every row of every v20 table keeps all its original columns, values and
    // order. Later migrations may only add columns and tables.
    for table in V20_TABLES {
        let (columns, before) = &original[table];
        let after_columns = column_names(&conn, table);
        for column in columns {
            assert!(
                after_columns.contains(column),
                "{table} lost column {column}"
            );
        }
        let after = rows(&conn, table, columns);
        assert_eq!(&after, before, "{table} rows changed during the upgrade");
    }

    // The columns and tables that later versions add are filled as they promise.
    assert_eq!(
        count(
            &conn,
            "SELECT COUNT(*) FROM item_event
             WHERE announced_at IS NULL OR announced_at <> at"
        ),
        0
    );
    assert_eq!(
        strings(
            &conn,
            "SELECT item_id || ':' || kind FROM item_event WHERE by_human = 1"
        )
        .join(","),
        "8:blocked"
    );
    assert_eq!(
        strings(
            &conn,
            "SELECT board_id || '|' || herdr_socket || '|' || workspace_id
             FROM board_workspace ORDER BY board_id"
        )
        .join(","),
        "1||w1,2||w9"
    );

    // Spot-check the content that must survive, including multi-round history.
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM item"), 19);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM item_event"), 132);
    assert_eq!(
        strings(
            &conn,
            "SELECT state FROM item_finalize WHERE item_id = 5 ORDER BY id"
        )
        .join(","),
        "failed,pending"
    );
    assert_eq!(
        count(&conn, "SELECT COUNT(*) FROM item_review WHERE item_id = 14"),
        3
    );
    let title: String = conn
        .query_row(
            "SELECT title FROM item WHERE board_id = 2 AND key = 'A-1'",
            [],
            |row| row.get(0),
        )
        .expect("A-1 title");
    assert_eq!(title, "Sync item status between computers");

    // The fixture starts from the schema v0.3.0 migrates to, so the upgrade runs
    // the same steps from v21 on as a fresh database does for those versions. There
    // are no intentional differences between the two resulting schemas.
    let fresh = Connection::open_in_memory().expect("fresh database");
    migrations::migrate(&fresh).expect("migrate fresh database");
    assert_eq!(
        migrations::schema_version(&fresh).expect("fresh version"),
        SCHEMA_VERSION
    );
    assert_eq!(schema_shape(&conn), schema_shape(&fresh));
}
