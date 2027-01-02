//! v81 (M20) lets other Machines change a board on its Main Machine, if the human allows it there.
//!
//! `received_change` has the Change Requests that have arrived here, until somebody sets out to do
//! them. They belong to the connection of this computer, and have no effect after half a minute: a
//! backup, a restore and a copy leave them out.
//!
//! `allowed_machine` has the names of the Machines that the settings let change the boards, as they
//! were when the last copy was made. Like the aliases, they are in every copy and not in a backup.
//! Without a rowid, the same names make the same bytes, in whatever order they were written.
//!
//! `item_event.from_machine` is the name of the Machine that has asked for what the event is about.
//! NULL if that was done on the Main Machine. A backup, a restore and a copy have it.
//!
//! `hub.code_name` is the name of this computer as its Connection Code has it. What the Hub says
//! later is in `name` and does not count for a Change Request, which has to be signed with a name
//! that the Hub cannot change. Nobody has kept the code of a computer that is connected already, so
//! its present name counts from now on. It belongs to the connection: a backup, a restore and a
//! copy leave it out.

use rusqlite::Connection;

use super::add_columns;

pub(super) fn upgrade(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "
CREATE TABLE IF NOT EXISTS received_change (
  seq INTEGER PRIMARY KEY,
  id TEXT NOT NULL UNIQUE,
  hub_board_id TEXT NOT NULL,
  from_machine TEXT NOT NULL,
  payload TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS allowed_machine (
  name TEXT PRIMARY KEY
) WITHOUT ROWID;
",
    )?;
    add_columns(
        conn,
        &[
            ("item_event", "from_machine", "TEXT"),
            ("hub", "code_name", "TEXT"),
        ],
    )?;
    conn.execute(
        "UPDATE hub SET code_name = name WHERE code_name IS NULL",
        [],
    )?;
    Ok(())
}
