//! v72 (M21) lets an Automatic Review ask its configured Reviewer once more when the Reviewer
//! stopped without a verdict and its quota is there again.
//!
//! `auto_review.quota_retried` says that it was asked once more already, so that it is not
//! asked again and again. Like the rest of an Automatic Review, it is not backed up or
//! restored. Copies have the column.

use rusqlite::Connection;

use super::add_columns;

pub(super) fn upgrade(conn: &Connection) -> Result<(), rusqlite::Error> {
    add_columns(
        conn,
        &[("auto_review", "quota_retried", "INTEGER NOT NULL DEFAULT 0")],
    )
}
