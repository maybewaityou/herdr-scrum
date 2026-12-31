//! The message `rework`: the Main Machine returns an item to this computer, which has worked on
//! it before.
//!
//! One that `repeats` another is the same Rework, with commits that were lacking. The first one
//! may have begun in the meantime, because they have come some other way. Then the second has no
//! effect at all, and nobody gets its file. That cannot be told from what is in the two: the same
//! item can be returned twice for the same reason, at the same commit.

use serde_json::json;

use super::handlers::earlier_dispatch;
use crate::domain::dispatch::{NOT_STARTED, ReworkPayload};
use crate::domain::{Incoming, MESSAGE_FORMAT, NewMessage, Outcome};
use crate::store::{Handling, LastRework, Store, StoreError};

/// It is only recorded here. [`crate::service::received_rework`] tells the agent.
pub(super) fn rework(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    let Ok(rework) = serde_json::from_value::<ReworkPayload>(message.payload.clone()) else {
        return Ok(Outcome::NotUnderstood);
    };
    let Some(received) = handling.current_received(message)? else {
        return Ok(earlier_dispatch());
    };
    if handling.last_rework(&received, repeats(message))? == LastRework::IsRepeated {
        return Ok(is_repeated());
    }
    if !handling.receive_rework(&received, &message.id, &rework, message.file.as_deref())? {
        return Ok(later());
    }
    Ok(Outcome::Done)
}

fn repeats(message: &Incoming) -> Option<&str> {
    message.payload["repeats"].as_str()
}

fn is_repeated() -> Outcome {
    Outcome::Ignored("it repeats a Rework that is not waited for any more".to_string())
}

fn later() -> Outcome {
    Outcome::Later("the last Rework of the item is still being begun".to_string())
}

/// Whether the message has no effect because the Rework that it repeats does not wait any more.
pub(super) fn has_no_effect(store: &Store, message: &Incoming) -> Result<bool, StoreError> {
    let (Some(dispatch), Some(repeats)) = (message.dispatch(), repeats(message)) else {
        return Ok(false);
    };
    Ok(store.last_rework(dispatch, Some(repeats))? == LastRework::IsRepeated)
}

/// The Bundle of the message will never come, `why` says which. Neither this Rework begins nor an
/// earlier one that waits for commits, and the Main Machine hears of it once.
pub(super) fn has_lost_its_file(
    message: &Incoming,
    why: &str,
    handling: &Handling<'_>,
) -> Result<Outcome, StoreError> {
    if let Some(received) = handling.current_received(message)? {
        match handling.last_rework(&received, repeats(message))? {
            LastRework::IsRepeated => return Ok(is_repeated()),
            // An agent may just be getting it.
            LastRework::IsBeingBegun => return Ok(later()),
            LastRework::Waits => {
                handling.rework_is_not_begun(&received, why)?;
                return Ok(Outcome::Done);
            }
            LastRework::IsOver => {}
        }
    }
    not_started(message, why, handling)?;
    Ok(Outcome::Done)
}

/// Say that no agent begins with what `message` brings.
pub(super) fn not_started(
    message: &Incoming,
    why: &str,
    handling: &Handling<'_>,
) -> Result<(), StoreError> {
    handling.send(&NewMessage {
        board: &message.board,
        to: &message.from,
        kind: NOT_STARTED,
        payload: json!({
            "format": MESSAGE_FORMAT,
            "key": message.key(),
            "dispatch": message.dispatch(),
            "reason": why,
        }),
        file: None,
    })?;
    Ok(())
}
