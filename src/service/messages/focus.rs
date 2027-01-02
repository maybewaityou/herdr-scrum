//! Focus Requests, with which one Machine has another show an agent in Herdr, and the answers to
//! them.
//!
//! What arrives is only recorded here. The step goes on with [`focus_requests::begin`], and whoever
//! waits for an answer looks for it in the database, see [`focus_elsewhere`]. None of it says
//! anything about the item: it neither changes nor gets an entry in its history, and nothing that
//! goes wrong is trouble with the item.
//!
//! [`focus_requests::begin`]: crate::service::focus_requests::begin
//! [`focus_elsewhere`]: crate::service::focus_elsewhere

use crate::domain::{
    FOCUSED, FocusAnswerPayload, FocusEnd, FocusPayload, FocusRequest, Incoming, Outcome,
};
use crate::store::{Handling, StoreError};

/// Another Machine wants to see the agent of an item.
pub(super) fn asked(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    let Ok(asked) = serde_json::from_value::<FocusPayload>(message.payload.clone()) else {
        return Ok(Outcome::NotUnderstood);
    };
    if !handling.is_main_machine(&message.board)? {
        let joined = handling.joined_board(&message.board)?;
        if joined.is_some_and(|joined| joined.main_machine_id != message.from) {
            let why = "only the main machine of a board can ask this computer for an agent";
            return Ok(Outcome::Ignored(why.to_string()));
        }
        if asked.dispatch.is_none() {
            return Ok(Outcome::NotUnderstood);
        }
    }
    let request = FocusRequest {
        id: message.id.clone(),
        board: message.board.clone(),
        from: message.from.clone(),
        key: asked.key,
        dispatch: asked.dispatch,
        expires_at: asked.expires_at,
    };
    if !request.is_valid(handling.hub_time()?) {
        return Ok(Outcome::Ignored("it has come too late".to_string()));
    }
    handling.keep_focus_request(&request)?;
    Ok(Outcome::Done)
}

/// The answer to a request from here.
pub(super) fn answered(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    let answer = serde_json::from_value::<FocusAnswerPayload>(message.payload.clone());
    let Ok(answer) = answer else {
        return Ok(Outcome::NotUnderstood);
    };
    let end = match (message.kind == FOCUSED, answer.machine, answer.not_focused) {
        (true, Some(machine), _) => FocusEnd::Focused(machine),
        (false, machine, Some(why)) => FocusEnd::NotFocused(machine, why),
        _ => return Ok(Outcome::NotUnderstood),
    };
    let is_awaited = handling.focus_is_answered(&answer.message, &message.from, &end)?;
    Ok(match is_awaited {
        true => Outcome::Done,
        false => nobody_waits(),
    })
}

/// Another Machine does not know what a message means. `None` if that was no Focus Request.
pub(super) fn not_understood(
    message: &Incoming,
    handling: &Handling<'_>,
) -> Result<Option<Outcome>, StoreError> {
    let Some(about) = message.payload["message"].as_str() else {
        return Ok(None);
    };
    if !handling.is_focus_request(about, &message.from)? {
        return Ok(None);
    }
    let end = FocusEnd::NotUnderstood;
    let is_awaited = handling.focus_is_answered(about, &message.from, &end)?;
    Ok(Some(match is_awaited {
        true => Outcome::Done,
        // An older version answers only once it is done with all else about the item.
        false => nobody_waits(),
    }))
}

pub(super) fn nobody_waits() -> Outcome {
    Outcome::Ignored("nobody waits for this answer any more".to_string())
}
