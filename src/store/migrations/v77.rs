//! v77 (M20) records where the board has created the worktree of an item, so that it never removes
//! one that somebody else has made.
//!
//! `item.worktree_path` is a directory of this computer. It is NULL for an item whose worktree an
//! older version has created; that one is in the directory in which Herdr creates it, and the board
//! has to have started the item. A backup leaves the path out, and a restored item is known in the
//! same way. Copies have the column, and nobody reads it there.

use rusqlite::Connection;

use super::add_columns;

pub(super) fn upgrade(conn: &Connection) -> Result<(), rusqlite::Error> {
    add_columns(conn, &[("item", "worktree_path", "TEXT")])
}
