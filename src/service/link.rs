//! Linking an item to a Herdr pane, tab, workspace or agent, with the agent's session on record.

use crate::domain::Item;
use crate::herdr::Herdr;
use crate::store::{Store, StoreError};

use super::herdr_runs::agent_session;

/// Link an item to what Herdr shows, recording the session of the agent that Herdr lists for
/// the link, if it lists one. Herdr not answering does not stop a link.
#[allow(clippy::too_many_arguments)]
pub fn link_item(
    store: &mut Store,
    herdr: &Herdr,
    board_id: i64,
    key: &str,
    workspace_id: Option<&str>,
    pane_id: Option<&str>,
    tab_id: Option<&str>,
    agent_name: Option<&str>,
) -> Result<Item, StoreError> {
    let session = session_of_link(herdr, pane_id, agent_name);
    store.link_item_with_session(
        board_id,
        key,
        workspace_id,
        pane_id,
        tab_id,
        agent_name,
        session.as_deref(),
    )
}

/// What the agent of a link calls its session, if Herdr lists it.
pub(super) fn session_of_link(
    herdr: &Herdr,
    pane_id: Option<&str>,
    agent_name: Option<&str>,
) -> Option<String> {
    let agents = herdr.agents().ok()?;
    let agent = pane_id
        .and_then(|pane| {
            agents
                .agents
                .iter()
                .find(|agent| agent.pane_id.as_deref() == Some(pane))
        })
        .or_else(|| {
            agents
                .agents
                .iter()
                .find(|agent| agent_name.is_some() && agent.name.as_deref() == agent_name)
        })?;
    agent_session(agent)
}
