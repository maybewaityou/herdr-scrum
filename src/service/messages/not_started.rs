//! The message `not_started`: the other Machine could not start the agent of a dispatched item,
//! or no agent there can go on with one that was returned for Rework.

use super::handlers::earlier_dispatch;
use crate::domain::dispatch::DispatchEnd;
use crate::domain::{Incoming, Message, Outcome, event_note};
use crate::store::{Handling, StoreError};

/// The item stays Ready, or is in Review again after a Rework, and it is up to the human what
/// happens next.
pub fn not_started(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    let Some(reason) = message.payload["reason"].as_str().map(str::trim) else {
        return Ok(Outcome::NotUnderstood);
    };
    let Some(dispatch) = handling.current_dispatch(message)? else {
        return Ok(earlier_dispatch());
    };
    let values = [dispatch.machine.clone(), reason.to_string()];
    let note = Message::new(event_note::NOT_STARTED, values);
    if !dispatch.is_starting() {
        if handling.rework_has_failed(&dispatch, &note)? {
            return Ok(Outcome::Done);
        }
        let why = "its agent has started before";
        return Ok(Outcome::Ignored(why.to_string()));
    }
    let end = DispatchEnd::NotStarted(reason.to_string());
    handling.dispatch_has_failed(&dispatch, &end, &note)?;
    Ok(Outcome::Done)
}

/// The other Machine does not understand what the item was dispatched or returned with, so
/// nothing else will come. Does nothing if `message` is about another one.
pub fn start_not_understood(message: &Incoming, handling: &Handling<'_>) -> Result<(), StoreError> {
    let Some(about) = message.payload["message"].as_str() else {
        return Ok(());
    };
    let Some(dispatch) = handling.current_dispatch(message)? else {
        return Ok(());
    };
    let note = Message::new(event_note::NOT_UNDERSTOOD, [dispatch.machine.clone()]);
    if about == dispatch.id && dispatch.is_starting() {
        let end = DispatchEnd::NotStarted(note.to_string());
        return handling.dispatch_has_failed(&dispatch, &end, &note);
    }
    handling.rework_has_failed_with(&dispatch, about, &note)?;
    Ok(())
}
