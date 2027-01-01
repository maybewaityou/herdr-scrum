//! v75 lets a new build of herdr-scrum try once more after the Hub refused this computer for
//! good.
//!
//! `hub.stopped_version` is the build that recorded an `unusable` stop. Another build tries once
//! more, and records itself if the Hub refuses again. It belongs to the connection of this
//! computer, so it is not backed up or restored, and a copy for other Machines does not have it.

use rusqlite::Connection;

use super::add_columns;

pub(super) fn upgrade(conn: &Connection) -> Result<(), rusqlite::Error> {
    add_columns(conn, &[("hub", "stopped_version", "TEXT")])
}
