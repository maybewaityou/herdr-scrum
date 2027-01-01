//! What the copies of the Shared Boards say about the colours that the human has chosen for the
//! Machines. As with their aliases, only the settings of the Main Machine know that.
//!
//! It is the text from there, such as `violet` or `#a98bfb`: which colour that is on the screen is
//! up to the theme of whoever shows the copy.

use std::collections::BTreeMap;

use super::Store;
use super::error::StoreError;

impl Store {
    /// Have the next copy of every board say that the Machines have these colours, by their names.
    /// If the last one said the same, nothing is written: that would only make another copy to be
    /// sent.
    pub fn show_machine_colors(
        &mut self,
        colors: &BTreeMap<String, String>,
    ) -> Result<(), StoreError> {
        self.show_by_machine("machine_color", "color", colors)
    }

    /// The colours of the Machines as the computer has written them down that this database is
    /// from, by their names. For a copy, that is another one.
    pub fn shown_machine_colors(&self) -> Result<BTreeMap<String, String>, StoreError> {
        self.shown_by_machine("machine_color", "color")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::Board;
    use crate::store::migrations;
    use crate::store::sqlite::delete_board::tests::{board_with_everything, contents};
    use crate::store::sqlite::test_support::*;

    fn by_machine(said: &[(&str, &str)]) -> BTreeMap<String, String> {
        let said = said.iter();
        let said = said.map(|(name, color)| (name.to_string(), color.to_string()));
        said.collect()
    }

    /// What the copy says to another Machine.
    fn in_a_copy(store: &Store, board: &Board) -> BTreeMap<String, String> {
        let copy = store.copy_of_board(board.id).expect("copy");
        let copy = Store::open_copy(&copy.database).expect("open");
        copy.shown_machine_colors().expect("colours")
    }

    #[test]
    fn a_copy_has_the_colors_as_they_are_now_beside_the_aliases() {
        let mut store = store();
        let board = board(&mut store);
        let aliases = by_machine(&[("mini", "M4")]);
        store.show_machine_aliases(&aliases).expect("show");
        assert_eq!(in_a_copy(&store, &board), by_machine(&[]));
        for now in [
            by_machine(&[("air", "violet"), ("mini", "#a98bfb")]),
            by_machine(&[("air", "violet"), ("mini", "violet")]),
            by_machine(&[("mini", "pink")]),
            by_machine(&[]),
        ] {
            store.show_machine_colors(&now).expect("show");
            assert_eq!(in_a_copy(&store, &board), now);
        }
        assert_eq!(store.shown_machine_aliases().expect("aliases"), aliases);
    }

    #[test]
    fn nothing_is_written_as_long_as_the_colors_stay_the_same() {
        let mut store = store();
        let board = board(&mut store);
        let before = store.own_writes();
        store.show_machine_colors(&by_machine(&[])).expect("show");
        assert_eq!(store.own_writes(), before);

        let both = by_machine(&[("air", "violet"), ("mini", "#a98bfb")]);
        store.show_machine_colors(&both).expect("show");
        let first = store.copy_of_board(board.id).expect("copy");
        let before = store.own_writes();
        store.show_machine_colors(&both).expect("show");
        assert_eq!(store.own_writes(), before);

        // Back to what they were, the copy is the same one again.
        for now in [by_machine(&[("mini", "sky")]), both] {
            store.show_machine_colors(&now).expect("show");
        }
        assert!(store.copy_of_board(board.id).expect("copy") == first);
    }

    /// Also the copy that a Main Machine with an older version has made.
    #[test]
    fn a_database_of_v73_keeps_everything_and_has_no_colors() {
        let mut store = store();
        connect_to_sample_hub(&mut store);
        let aliases = by_machine(&[("mini", "M4")]);
        store.show_machine_aliases(&aliases).expect("show");
        let board = board_with_everything(&mut store, "demo");
        let before = contents(&store);
        store
            .conn
            .execute_batch("DROP TABLE machine_color; PRAGMA user_version = 73;")
            .expect("as before");
        assert_eq!(in_a_copy(&store, &board), by_machine(&[]));

        migrations::migrate(&store.conn).expect("upgrade");
        let version = migrations::schema_version(&store.conn).expect("version");
        assert_eq!(version, migrations::SCHEMA_VERSION);
        assert_eq!(contents(&store), before);
        assert!(before["machine_color"].is_empty());

        let mini = by_machine(&[("mini", "violet")]);
        store.show_machine_colors(&mini).expect("show");
        assert_eq!(in_a_copy(&store, &board), mini);
    }
}
