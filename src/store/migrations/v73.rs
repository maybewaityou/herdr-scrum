//! v73 shows on the copies of a board what its Main Machine shows in its Start Queue and in its
//! Check Queue for an acceptance.
//!
//! `queued_start.shown_choice`, `shown_now` and `shown_waits_for` are the choice of the queue for
//! the entry, as the settings and the Machines of the Main Machine saw it when the last copy was
//! made. The copies do not have those settings, so they go by this instead of their own. An older
//! Main Machine leaves them empty, and a copy falls back to what it knows.
//!
//! `shown_acceptance` is how many runs of checks are before an acceptance that waits in the Check
//! Queue of the Main Machine, and since when the copies say so. It only counts while the
//! acceptance waits; the Main Machine itself asks its Check Queue.
//!
//! It is about processes and settings of this computer, so it is not backed up or restored.

use rusqlite::Connection;

use super::add_columns;

pub(super) fn upgrade(conn: &Connection) -> Result<(), rusqlite::Error> {
    add_columns(
        conn,
        &[
            ("queued_start", "shown_choice", "INTEGER"),
            ("queued_start", "shown_now", "TEXT"),
            ("queued_start", "shown_waits_for", "TEXT"),
        ],
    )?;
    conn.execute_batch(
        "
CREATE TABLE IF NOT EXISTS shown_acceptance (
  item_id INTEGER PRIMARY KEY REFERENCES item(id),
  ahead INTEGER NOT NULL,
  at TEXT NOT NULL
);
",
    )
}
