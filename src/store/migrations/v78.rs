//! v78 (M20) records what an item was at when it was accepted, and whether its agent has reported
//! again while it was being merged, so that Automatic Review can look at it after the merge.
//!
//! `item_finalize.accepted_commit` is the commit in the checkout at the acceptance. It is NULL for
//! a round from an older version and without Git. `reported_at` is when the last such report came,
//! and NULL again once somebody has dealt with it. Like the rest of these rounds, neither is in a
//! backup, and a restore or a copy for other Machines does not have them.

use rusqlite::Connection;

use super::add_columns;

pub(super) fn upgrade(conn: &Connection) -> Result<(), rusqlite::Error> {
    add_columns(
        conn,
        &[
            ("item_finalize", "accepted_commit", "TEXT"),
            ("item_finalize", "reported_at", "TEXT"),
        ],
    )
}
