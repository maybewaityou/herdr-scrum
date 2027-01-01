//! v78 (M20) records from which run of a Herdr server the ids on record are, and what it showed
//! under them, so that the board does not take a workspace or an agent for that of an item because
//! Herdr has used an id again.
//!
//! `herdr_run.run` tells the run of the server on `herdr_socket` from the one before it, and
//! `seen_json` has the workspaces on record as they were at `seen_at`. Without a row, as after the
//! upgrade, an id only counts if something else shows whose it is.
//!
//! It is about the Herdr of this computer and not about a board: it is not backed up or restored,
//! and deleting a board leaves it alone. Copies have the table without rows.

use rusqlite::Connection;

pub(super) fn upgrade(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "
CREATE TABLE IF NOT EXISTS herdr_run (
  herdr_socket TEXT PRIMARY KEY,
  run TEXT NOT NULL,
  seen_at TEXT NOT NULL,
  seen_json TEXT NOT NULL
);
",
    )
}
