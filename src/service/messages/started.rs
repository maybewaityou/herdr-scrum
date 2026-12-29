//! The message `started`: the agent of a dispatched item is at work at the other Machine.

use super::handlers::earlier_dispatch;
use crate::domain::{Incoming, Outcome};
use crate::store::{Handling, StoreError};

pub const STARTED: &str = "started";

/// Only this moves a dispatched item to In Progress.
pub fn started(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    let agent = message.payload["agent_name"].as_str().map(str::trim);
    let Some(agent) = agent.filter(|name| !name.is_empty()) else {
        return Ok(Outcome::NotUnderstood);
    };
    let Some(dispatch) = handling.current_dispatch(message)? else {
        return Ok(earlier_dispatch());
    };
    handling.agent_has_started(&dispatch, agent)?;
    Ok(Outcome::Done)
}
