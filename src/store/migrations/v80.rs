//! v80 (M20) records that an item was reported or moved to Review while nobody has begun to review
//! it yet, so that Automatic Review does not miss it if the process that should begin is killed.
//!
//! `item.review_due` is 1 from that moment, in the same transaction, until the Automatic Review has
//! begun, or it is clear that there is nothing to do, or the item leaves Review. That usually takes
//! a fraction of a second, and as long as the Finalizer of a cancelled merge is still at work. A
//! backup leaves it out, and it is 0 for a restored item. Copies have it: the other Machines do not
//! show the item as waiting for the human meanwhile.

use rusqlite::Connection;

use super::add_columns;

pub(super) fn upgrade(conn: &Connection) -> Result<(), rusqlite::Error> {
    add_columns(
        conn,
        &[("item", "review_due", "INTEGER NOT NULL DEFAULT 0")],
    )
}
