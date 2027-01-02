//! Change Requests, with which another Machine asks this one to change a board of which it is the
//! Main Machine.
//!
//! What arrives is only recorded here. The step goes on with [`changes::begin`], which looks at
//! whether it is allowed, does it and answers.
//!
//! [`changes::begin`]: crate::service::changes::begin

use crate::domain::{ChangePayload, ChangeRequest, Incoming, Outcome};
use crate::store::{Handling, StoreError};

/// Another Machine wants something to be changed.
pub(super) fn asked(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    let Ok(payload) = serde_json::from_value::<ChangePayload>(message.payload.clone()) else {
        return Ok(Outcome::NotUnderstood);
    };
    let request = ChangeRequest {
        id: message.id.clone(),
        board: message.board.clone(),
        from: message.from.clone(),
        payload,
    };
    if !request.is_valid(handling.hub_time()?) {
        return Ok(Outcome::Ignored("it has come too late".to_string()));
    }
    if handling.joined_board(&message.board)?.is_some() {
        let why = "this computer is not the main machine of the board";
        return Ok(Outcome::Ignored(why.to_string()));
    }
    handling.keep_change_request(&request, &message.payload)?;
    Ok(Outcome::Done)
}
