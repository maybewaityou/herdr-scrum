//! Completion Reports from other Machines.

use crate::domain::{Incoming, Outcome};
use crate::service::arrived_reports;
use crate::store::{Handling, StoreError};

/// Another Machine has finished an item, or has something to correct about that. Taking in the
/// commits takes a while, so [`arrived_reports::begin`] sees to it. That holds for a late report
/// as well, whose commits are kept.
pub fn report(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    if arrived_reports::payload(message).is_none() {
        return Ok(Outcome::NotUnderstood);
    }
    if handling.item_of_message(message)?.is_none() {
        let why = "no board that this computer shares has the item";
        return Ok(Outcome::Ignored(why.to_string()));
    }
    Ok(Outcome::UnderWay)
}
