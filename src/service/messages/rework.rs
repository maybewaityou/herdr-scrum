//! The message `rework`: the Main Machine returns an item to this computer, which has worked on
//! it before.

use super::handlers::earlier_dispatch;
use crate::domain::dispatch::ReworkPayload;
use crate::domain::{Incoming, Outcome};
use crate::store::{Handling, StoreError};

/// It is only recorded here. [`crate::service::received_rework`] tells the agent.
pub(super) fn rework(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    let Ok(rework) = serde_json::from_value::<ReworkPayload>(message.payload.clone()) else {
        return Ok(Outcome::NotUnderstood);
    };
    let Some(received) = handling.current_received(message)? else {
        return Ok(earlier_dispatch());
    };
    if !handling.receive_rework(&received, &rework, message.file.as_deref())? {
        let why = "the last Rework of the item is still being begun";
        return Ok(Outcome::Later(why.to_string()));
    }
    Ok(Outcome::Done)
}
