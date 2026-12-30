//! What it does here, on the Main Machine, that the human has told another Machine to leave for a
//! while, or that it is back.
//!
//! It comes to the same as if they had said so here. This only records it. The step that has
//! brought the message goes on with [`look_after`](crate::service::away), which takes from every
//! Machine that is away what is not finished there. By then, what the Machine has sent together with
//! the message counts as well.

use crate::domain::{AwayPayload, Incoming, Outcome};
use crate::store::{Handling, StoreError};

pub(super) fn away(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    let away = serde_json::from_value::<AwayPayload>(message.payload.clone());
    let Ok(AwayPayload { away, keep, .. }) = away else {
        return Ok(Outcome::NotUnderstood);
    };
    if !handling.is_main_machine(&message.board)? {
        let why = "this computer is not the main machine of the board";
        return Ok(Outcome::Ignored(why.to_string()));
    }
    if away {
        handling.is_away(&message.from, keep)?;
    } else {
        handling.is_back(&message.from)?;
    }
    Ok(Outcome::Done)
}
