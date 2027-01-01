//! v74 records since when stopping the earlier agents of an interrupted start has failed, because a
//! Herdr session did not answer.
//!
//! `queued_start.stop_failed_at` is when it failed first. The steps go on trying for a while, and
//! tell the Main Machine why once it has failed for long enough. Without it, a session that never
//! answers would leave the item starting on the Main Machine forever.
//!
//! A queued start belongs to this computer, so it is not backed up or restored. Copies have the
//! column.

use rusqlite::Connection;

use super::add_columns;

pub(super) fn upgrade(conn: &Connection) -> Result<(), rusqlite::Error> {
    add_columns(conn, &[("queued_start", "stop_failed_at", "TEXT")])
}
