//! v74 has the copies of a board say which colours the human has chosen for the Machines on its
//! Main Machine.
//!
//! `machine_color.color` is a name such as `violet`, or `#rrggbb`. Whoever shows the copy makes a
//! colour of its own theme out of it. A Machine can have a colour without an alias, so this is not
//! a column of `machine_alias`.
//!
//! As with the aliases, it is what the settings there said when the last copy was made. They
//! belong to the computer and not to a board, so every copy has all of them, and deleting a board
//! changes nothing. The settings are not backed up or restored, and neither is this.
//!
//! Without a rowid, the same colours make the same bytes, in whatever order they were written.

use rusqlite::Connection;

pub(super) fn upgrade(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "
CREATE TABLE IF NOT EXISTS machine_color (
  name TEXT PRIMARY KEY,
  color TEXT NOT NULL
) WITHOUT ROWID;
",
    )
}
