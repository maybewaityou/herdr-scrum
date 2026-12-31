//! A copy of one board, for the other Machines that show it: a database of its own, with
//! everything that belongs to the board and nothing else.

use rusqlite::{Connection, MAIN_DB};

use super::Store;
use super::delete_board::ROWS_OF_A_BOARD;
use super::error::StoreError;
use super::upgrade_backup::copy_into;
use crate::domain::HubLink;
use crate::store::migrations::{SCHEMA_VERSION, schema_version};

/// How the copies themselves get to the Hub, and from it, how often this computer has tried to
/// take in a Completion Report, how far the work on an item has come elsewhere, and which tests
/// a Finalizer runs. With that in it, a copy would differ from the one before although the board
/// does not, and be sent because of that.
const LEFT_OUT: [&str; 8] = [
    "shared_board",
    "joined_board",
    "hand_over",
    "report_attempt",
    "saved_progress",
    "sent_progress",
    "progress_message",
    "finalizer_test",
];

/// A board as it was at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardCopy {
    /// An SQLite file. The same content always makes the same bytes.
    pub database: Vec<u8>,
    pub schema_version: i64,
}

/// Where a database was at some time. As long as it is still there, nobody has written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Position {
    /// [`Store::data_version`], which only counts what others write.
    others: i64,
    /// How many rows this store has written.
    own: u64,
}

impl Store {
    /// Copy the board.
    ///
    /// The copy is made in memory, so nothing of another board and no token gets into a
    /// file. Whoever writes to the database does not have to wait for it.
    pub fn copy_of_board(&self, board_id: i64) -> Result<BoardCopy, StoreError> {
        let mut copy = Connection::open_in_memory()?;
        copy_into(&self.conn, &mut copy)?;
        // The rows go table by table. What is left at the end refers to nothing that is gone.
        copy.execute_batch("PRAGMA foreign_keys = OFF")?;
        let tables = names(
            &copy,
            "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        )?;
        let tx = copy.transaction()?;
        for table in &tables {
            let rows = ROWS_OF_A_BOARD.iter().find(|(name, _)| name == table);
            let delete = match rows {
                Some((_, those_of_the_board)) if !LEFT_OUT.contains(&table.as_str()) => {
                    let delete =
                        format!("DELETE FROM \"{table}\" WHERE ({those_of_the_board}) IS NOT TRUE");
                    tx.execute(&delete, [board_id])?;
                    continue;
                }
                // It belongs to the computer, or nobody has said yet what it holds.
                _ => format!("DELETE FROM \"{table}\""),
            };
            tx.execute(&delete, [])?;
        }
        // Whoever has the token of a round can answer for its Reviewer or its Finalizer.
        for table in &tables {
            let columns =
                format!("SELECT name FROM pragma_table_info('{table}') WHERE name LIKE '%token%'");
            for column in names(&tx, &columns)? {
                tx.execute(&format!("UPDATE \"{table}\" SET \"{column}\" = ''"), [])?;
            }
        }
        tx.commit()?;
        if !copy.prepare("SELECT 1 FROM board")?.exists([])? {
            return Err(StoreError::BoardNotFound(board_id.to_string()));
        }
        // What was deleted is still in the file until it is written anew.
        copy.execute_batch("VACUUM")?;
        let schema_version = copy.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        let database = copy.serialize(MAIN_DB)?.to_vec();
        Ok(BoardCopy {
            database,
            schema_version,
        })
    }

    /// Open a copy that another Machine has made of its board. It stays in memory, where it is
    /// upgraded if it is from an older version, and nothing can be written to it.
    pub fn open_copy(database: &[u8]) -> Result<Self, StoreError> {
        let mut conn = Connection::open_in_memory()?;
        conn.deserialize_read_exact(MAIN_DB, database, database.len(), false)?;
        let version = schema_version(&conn)?;
        if version > SCHEMA_VERSION {
            return Err(StoreError::NewerCopy(version));
        }
        let store = Self::from_conn(conn, None)?;
        // They are in the Herdr sessions there. The sockets here can have the same paths.
        store.conn.execute("DELETE FROM board_workspace", [])?;
        store.conn.pragma_update(None, "query_only", true)?;
        Ok(store)
    }

    /// Have a copy know the Machines as well. They belong to a computer, so it comes without
    /// them. `link` says who they are to the Main Machine, as this computer last heard it.
    pub fn show_machines(&mut self, link: &HubLink) -> Result<(), StoreError> {
        self.conn.pragma_update(None, "query_only", false)?;
        let shown = self.replace_hub(link);
        self.conn.pragma_update(None, "query_only", true)?;
        shown
    }

    /// Whether anybody may have written since [`Self::remember_copy`] was last called for
    /// the board. This knows nothing of other stores, so it can only save work.
    pub fn may_differ_from_copy(&self, board_id: i64) -> Result<bool, StoreError> {
        let now = Position {
            others: self.data_version()?,
            own: self.own_writes(),
        };
        Ok(self.copied.get(&board_id) != Some(&now))
    }

    /// How many rows this store has written so far.
    pub fn own_writes(&self) -> u64 {
        self.conn.total_changes()
    }

    /// Remember that the Hub has the board as it is now. `version` is [`Self::data_version`]
    /// from before it was copied: what others have written since is not in the copy.
    pub fn remember_copy(&mut self, board_id: i64, version: i64) {
        let position = Position {
            others: version,
            own: self.own_writes(),
        };
        self.copied.insert(board_id, position);
    }
}

fn names(conn: &Connection, sql: &str) -> rusqlite::Result<Vec<String>> {
    conn.prepare(sql)?
        .query_map([], |row| row.get(0))?
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::Path;

    use crate::domain::COPY_INTERVAL;
    use crate::store::sqlite::delete_board::tests::{OF_NO_BOARD, board_with_everything, contents};
    use crate::store::sqlite::test_support::*;

    fn open_copy(copy: &BoardCopy, dir: &Path) -> Store {
        let path = dir.join("copy.db");
        std::fs::write(&path, &copy.database).expect("write");
        Store::open(&path).expect("open the copy")
    }

    fn has(copy: &BoardCopy, text: &str) -> bool {
        let mut parts = copy.database.windows(text.len());
        parts.any(|part| part == text.as_bytes())
    }

    /// A new table fails `nothing_of_a_deleted_board_is_left_and_other_boards_stay_as_they_are`
    /// until somebody has said whose rows it has, and from then on this test covers it.
    #[test]
    fn a_copy_has_the_whole_board_and_nothing_else() {
        let temp = tempfile::tempdir().expect("tempdir");
        let mut store = store();
        connect_to_sample_hub(&mut store);
        let other = board_with_everything(&mut store, "elsewhere");
        let board = board_with_everything(&mut store, "demo");

        let copy = store.copy_of_board(board.id).expect("copy");
        for text in ["elsewhere", "secret-review", "secret-merge", "m_mini"] {
            assert!(!has(&copy, text), "{text} is in the file");
        }
        assert!(has(&copy, "reviewer") && has(&copy, "merger"));
        assert_eq!(copy.schema_version, SCHEMA_VERSION);
        let copied = open_copy(&copy, temp.path());
        assert_eq!(copied.hub().expect("hub"), None);
        assert_eq!(copied.shared_boards().expect("list"), []);
        assert_eq!(copied.joined_boards().expect("list"), []);
        let broken = names(
            &copied.conn,
            "SELECT \"table\" FROM pragma_foreign_key_check",
        );
        assert_eq!(broken.expect("check"), [""; 0]);

        // The same as if only this board were left.
        store.unshare_board(other.id).expect("unshare");
        store.leave_board(other.id).expect("leave");
        let version = store.data_version().expect("version");
        assert!(store.delete_board(&other, version).expect("delete"));
        let there = contents(&copied);
        for (table, rows) in contents(&store) {
            if [&LEFT_OUT[..], &OF_NO_BOARD].concat().contains(&&*table) {
                assert_eq!(there[&table], [""; 0], "{table}");
                continue;
            }
            assert!(!rows.is_empty(), "{table}");
            let without_tokens =
                |row: &String| row.replace("secret-review", "").replace("secret-merge", "");
            let rows: Vec<String> = rows.iter().map(without_tokens).collect();
            assert_eq!(there[&table], rows, "{table}");
        }
    }

    #[test]
    fn a_table_that_nobody_has_thought_of_is_empty_in_a_copy() {
        let mut store = store();
        let board = board(&mut store);
        store
            .conn
            .execute_batch(
                "CREATE TABLE news (board_id INTEGER, text TEXT);
                 INSERT INTO news SELECT id, 'surprise' FROM board;
                 PRAGMA user_version = 999;",
            )
            .expect("a newer version");
        let copy = store.copy_of_board(board.id).expect("copy");
        assert!(!has(&copy, "surprise") && has(&copy, "news"));
        assert_eq!(copy.schema_version, 999);
    }

    /// Otherwise the same content would be sent again and again.
    #[test]
    fn the_same_board_always_makes_the_same_copy() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("scrum.db");
        let mut store = Store::open(&path).expect("open");
        let other = board_with_everything(&mut store, "elsewhere");
        let board = board_with_everything(&mut store, "demo");
        let first = store.copy_of_board(board.id).expect("copy");

        for title in ["one", "two", "three"] {
            let item = store.create_item(other.id, &new_item(title, None), None);
            item.expect("an item elsewhere");
        }
        connect_to_sample_hub(&mut store);
        let shared = store.shared_board(board.id).expect("look up");
        let now = jiff::Timestamp::now();
        store
            .record_copy(&shared.expect("shared"), now, "abc", COPY_INTERVAL)
            .expect("record");
        let again = Store::open(&path).expect("open again");
        assert!(again.copy_of_board(board.id).expect("copy") == first);

        let item = store.create_item(board.id, &new_item("new", None), None);
        item.expect("an item on the board");
        assert!(again.copy_of_board(board.id).expect("copy") != first);
        let gone = store.copy_of_board(99).expect_err("there is no such board");
        assert!(matches!(gone, StoreError::BoardNotFound(_)));
    }

    #[test]
    fn every_write_may_have_changed_the_board() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("scrum.db");
        let mut store = Store::open(&path).expect("open");
        let mut other = Store::open(&path).expect("open again");
        let board = board(&mut store);
        let may_differ = |store: &Store| store.may_differ_from_copy(board.id).expect("look");
        let copied = |store: &mut Store| {
            let version = store.data_version().expect("version");
            store.remember_copy(board.id, version);
        };
        assert!(may_differ(&store), "it has never been copied");
        copied(&mut store);
        assert!(!may_differ(&store) && !may_differ(&store));

        store.rename_board(board.id, "own").expect("rename");
        assert!(may_differ(&store));
        copied(&mut store);
        assert!(!may_differ(&store));
        other.rename_board(board.id, "other").expect("rename");
        assert!(may_differ(&store));

        // Written while the copy was made.
        let version = store.data_version().expect("version");
        other.rename_board(board.id, "late").expect("rename");
        store.remember_copy(board.id, version);
        assert!(may_differ(&store));
    }
}
