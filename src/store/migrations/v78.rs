//! v78 (M20) records what an item was at when it was accepted, and whether its agent has reported
//! again while it was being merged, so that Automatic Review can look at it after the merge.
//!
//! `item_finalize.accepted_commit` is what the branch of the item was at, or without one its
//! checkout. It is NULL for a round from an older version and without Git. `reports` is how many
//! such reports have come, and 0 again once somebody has dealt with them: a number, because whoever
//! ends the merge has to notice each one that comes after they have looked. Like the rest of these
//! rounds, neither is in a backup, and a restore or a copy for other Machines does not have them.

use rusqlite::Connection;

use super::add_columns;

pub(super) fn upgrade(conn: &Connection) -> Result<(), rusqlite::Error> {
    add_columns(
        conn,
        &[
            ("item_finalize", "accepted_commit", "TEXT"),
            ("item_finalize", "reports", "INTEGER NOT NULL DEFAULT 0"),
        ],
    )
}
