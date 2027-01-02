//! Change Requests, with which a Machine asks the Main Machine of a board to change that, and the
//! answers to them.
//!
//! What arrives is only recorded here. The step goes on with [`changes::begin`], which looks at
//! whether it is allowed, does it and answers. Whoever waits for an answer looks for it in the
//! database, see [`change_elsewhere`].
//!
//! [`changes::begin`]: crate::service::changes::begin
//! [`change_elsewhere`]: crate::service::change_elsewhere

use super::focus::nobody_waits;
use crate::domain::{ChangeAnswer, ChangeEnd, ChangePayload, ChangeRequest, Incoming, Outcome};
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

/// The answer to a request from here.
pub(super) fn answered(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    let about = message.payload["message"].as_str();
    let answer = ChangeAnswer::read(&message.kind, &message.payload);
    let (Some(about), Some(answer)) = (about, answer) else {
        return Ok(Outcome::NotUnderstood);
    };
    ends(about, message, &ChangeEnd::Answered(answer), handling)
}

/// Another Machine does not know what a message means. `None` if that was no Change Request.
pub(super) fn not_understood(
    message: &Incoming,
    handling: &Handling<'_>,
) -> Result<Option<Outcome>, StoreError> {
    let Some(about) = message.payload["message"].as_str() else {
        return Ok(None);
    };
    if !handling.is_change_request(about, &message.from)? {
        return Ok(None);
    }
    ends(about, message, &ChangeEnd::NotUnderstood, handling).map(Some)
}

fn ends(
    about: &str,
    message: &Incoming,
    end: &ChangeEnd,
    handling: &Handling<'_>,
) -> Result<Outcome, StoreError> {
    let is_new = handling.change_is_answered(about, &message.from, end)?;
    Ok(match is_new {
        true => Outcome::Done,
        false => nobody_waits(),
    })
}
