//! The message `not_started`: the other Machine could not start the agent of a dispatched item.

use super::handlers::earlier_dispatch;
use crate::domain::dispatch::{Dispatch, DispatchEnd};
use crate::domain::{Incoming, Message, Outcome, event_note};
use crate::store::{Handling, StoreError};

pub const NOT_STARTED: &str = "not_started";

/// The item stays Ready, and it is up to the human what happens next.
pub fn not_started(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    let Some(reason) = message.payload["reason"].as_str().map(str::trim) else {
        return Ok(Outcome::NotUnderstood);
    };
    let Some(dispatch) = handling.current_dispatch(message)? else {
        return Ok(earlier_dispatch());
    };
    if !dispatch.is_starting() {
        let why = "its agent has started before";
        return Ok(Outcome::Ignored(why.to_string()));
    }
    let values = [dispatch.machine.clone(), reason.to_string()];
    let note = Message::new(event_note::NOT_STARTED, values);
    let end = DispatchEnd::NotStarted(reason.to_string());
    handling.dispatch_has_failed(&dispatch, &end, &note)?;
    Ok(Outcome::Done)
}

/// The other Machine does not understand what the item was dispatched with, so nothing else will
/// come. Does nothing if `message` is about another one.
pub fn start_not_understood(message: &Incoming, handling: &Handling<'_>) -> Result<(), StoreError> {
    let about = message.payload["message"].as_str();
    let is_start = |dispatch: &Dispatch| Some(&*dispatch.id) == about && dispatch.is_starting();
    let Some(dispatch) = handling.current_dispatch(message)?.filter(is_start) else {
        return Ok(());
    };
    let note = Message::new(event_note::NOT_UNDERSTOOD, [dispatch.machine.clone()]);
    let end = DispatchEnd::NotStarted(note.to_string());
    handling.dispatch_has_failed(&dispatch, &end, &note)
}
