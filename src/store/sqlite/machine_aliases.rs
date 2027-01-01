//! What the copies of the Shared Boards say about how the human calls the Machines. Only the
//! settings of their Main Machine know that, so a copy has none of it unless they are written down.
//!
//! The Main Machine itself never reads them: it asks its settings.

use std::collections::BTreeMap;

use super::Store;
use super::error::StoreError;

impl Store {
    /// Have the next copy of every board say that the Machines are called like this, by their
    /// names. If the last one said the same, nothing is written: that would only make another copy
    /// to be sent.
    pub fn show_machine_aliases(
        &mut self,
        aliases: &BTreeMap<String, String>,
    ) -> Result<(), StoreError> {
        self.show_by_machine("machine_alias", "alias", aliases)
    }

    /// The aliases of the Machines as the computer has written them down that this database is
    /// from, by their names. For a copy, that is another one.
    pub fn shown_machine_aliases(&self) -> Result<BTreeMap<String, String>, StoreError> {
        self.shown_by_machine("machine_alias", "alias")
    }

    /// Have `table` say this and nothing else of the Machines, in its `column`, and write only if
    /// it says something else.
    pub(super) fn show_by_machine(
        &mut self,
        table: &'static str,
        column: &'static str,
        said: &BTreeMap<String, String>,
    ) -> Result<(), StoreError> {
        if self.shown_by_machine(table, column)? == *said {
            return Ok(());
        }
        let tx = self.write_tx()?;
        tx.execute(&format!("DELETE FROM {table}"), [])?;
        let insert = format!("INSERT INTO {table} (name, {column}) VALUES (?1, ?2)");
        for of_machine in said {
            tx.execute(&insert, of_machine)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// What `table` says of the Machines in its `column`, by their names.
    pub(super) fn shown_by_machine(
        &self,
        table: &'static str,
        column: &'static str,
    ) -> Result<BTreeMap<String, String>, StoreError> {
        let select = format!("SELECT name, {column} FROM {table}");
        let mut stmt = self.conn.prepare_cached(&select)?;
        let said = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(said.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::Board;
    use crate::store::migrations;
    use crate::store::sqlite::delete_board::tests::{board_with_everything, contents};
    use crate::store::sqlite::test_support::*;

    fn aliases(aliases: &[(&str, &str)]) -> BTreeMap<String, String> {
        let aliases = aliases.iter();
        let aliases = aliases.map(|(name, alias)| (name.to_string(), alias.to_string()));
        aliases.collect()
    }

    /// What the copy says to another Machine.
    fn in_a_copy(store: &Store, board: &Board) -> BTreeMap<String, String> {
        let copy = store.copy_of_board(board.id).expect("copy");
        let copy = Store::open_copy(&copy.database).expect("open");
        copy.shown_machine_aliases().expect("aliases")
    }

    #[test]
    fn a_copy_has_the_aliases_as_they_are_now() {
        let mut store = store();
        let board = board(&mut store);
        assert_eq!(in_a_copy(&store, &board), aliases(&[]));
        for now in [
            aliases(&[("air", "出差本"), ("mini", "M4")]),
            aliases(&[("air", "M4"), ("mini", "出差本")]),
            aliases(&[("mini", "M6 主机")]),
            aliases(&[]),
        ] {
            store.show_machine_aliases(&now).expect("show");
            assert_eq!(in_a_copy(&store, &board), now);
        }
    }

    #[test]
    fn nothing_is_written_as_long_as_the_aliases_stay_the_same() {
        let mut store = store();
        let board = board(&mut store);
        let before = store.own_writes();
        store.show_machine_aliases(&aliases(&[])).expect("show");
        assert_eq!(store.own_writes(), before);

        let both = aliases(&[("air", "出差本"), ("mini", "M4")]);
        store.show_machine_aliases(&both).expect("show");
        let first = store.copy_of_board(board.id).expect("copy");
        let before = store.own_writes();
        store.show_machine_aliases(&both).expect("show");
        assert_eq!(store.own_writes(), before);

        // Back to what they were, the copy is the same one again.
        for now in [aliases(&[("mini", "M4")]), both] {
            store.show_machine_aliases(&now).expect("show");
        }
        assert!(store.copy_of_board(board.id).expect("copy") == first);
    }

    /// Also the copy that a Main Machine with an older version has made.
    #[test]
    fn an_older_database_keeps_everything_and_has_no_aliases() {
        for version in [69, 70] {
            upgrade_from(version);
        }
    }

    fn upgrade_from(version: i64) {
        let mut store = store();
        connect_to_sample_hub(&mut store);
        let board = board_with_everything(&mut store, "demo");
        let before = contents(&store);
        store
            .conn
            .execute_batch(&format!(
                "DROP TABLE machine_alias; PRAGMA user_version = {version};"
            ))
            .expect("as before");
        assert_eq!(in_a_copy(&store, &board), aliases(&[]));

        migrations::migrate(&store.conn).expect("upgrade");
        let version = migrations::schema_version(&store.conn).expect("version");
        assert_eq!(version, migrations::SCHEMA_VERSION);
        assert_eq!(contents(&store), before);
        assert!(before["machine_alias"].is_empty());

        let mini = aliases(&[("mini", "M4")]);
        store.show_machine_aliases(&mini).expect("show");
        assert_eq!(in_a_copy(&store, &board), mini);
    }
}
