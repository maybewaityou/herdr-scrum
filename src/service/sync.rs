//! Carrying the states of agents from Herdr over to the board.
//!
//! The TUI, `sync` and the plugin's event hook all do this, often at the same
//! time and in processes that know nothing of each other.

use std::collections::HashMap;
use std::fs::File;

use anyhow::Context;

use crate::config::{self, WorkspaceMode};
use crate::domain::Board;
use crate::herdr::{Agent, Herdr};
use crate::service::refresh_item_badges;
use crate::store::{AgentStateUpdate, AgentSyncChange, Store};

/// Herdr's agents at one moment, and what that changed on each board.
pub struct AgentSync {
    pub agents: Vec<Agent>,
    pub updates: Vec<AgentStateUpdate>,
    /// In the order the boards were given.
    pub boards: Vec<anyhow::Result<AgentChanges>>,
}

#[derive(Debug, Default)]
pub struct AgentChanges {
    pub items: Vec<AgentSyncChange>,
    /// Items whose reviewer disappeared without a verdict.
    pub aborted_reviews: Vec<String>,
    /// Items whose finalizer disappeared before finishing.
    pub aborted_finalizes: Vec<String>,
}

impl AgentChanges {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
            && self.aborted_reviews.is_empty()
            && self.aborted_finalizes.is_empty()
    }
}

/// Read Herdr's agents once and apply their states to every board.
///
/// Only one process at a time does this. Without the lock, one that read first
/// but writes last would put an outdated state on the board, and the event hook
/// does not come back to correct it: it runs once per change.
pub fn sync_agents(
    store: &mut Store,
    herdr: &Herdr,
    boards: &[Board],
) -> anyhow::Result<AgentSync> {
    let _lock = lock(store).context("lock the agent sync")?;
    let agents = herdr.agents().context("read herdr agents")?.agents;
    let updates: Vec<AgentStateUpdate> = agents
        .iter()
        .map(|agent| AgentStateUpdate {
            pane_id: agent.pane_id.clone(),
            agent_name: agent.name.clone(),
            status: agent.status(),
        })
        .collect();
    let boards = boards
        .iter()
        .map(|board| apply(store, board, &updates))
        .collect();
    Ok(AgentSync {
        agents,
        updates,
        boards,
    })
}

/// Held until the file is dropped. An in-memory database has no other process.
fn lock(store: &Store) -> std::io::Result<Option<File>> {
    let Some(path) = store.path() else {
        return Ok(None);
    };
    let lock = File::create(path.with_extension("sync.lock"))?;
    lock.lock()?;
    Ok(Some(lock))
}

fn apply(
    store: &mut Store,
    board: &Board,
    updates: &[AgentStateUpdate],
) -> anyhow::Result<AgentChanges> {
    Ok(AgentChanges {
        items: store.apply_agent_states(board.id, updates)?,
        // A reviewer that exits without a verdict must not lock the item out of
        // the next review round. This is independent from the implementation
        // link.
        aborted_reviews: store.abort_stale_reviews(board.id, updates)?,
        aborted_finalizes: store.abort_stale_finalizes(board.id, updates)?,
    })
}

/// The boards that the agent in `pane_id` works for; none for most agents.
pub fn boards_of_agent(store: &Store, herdr: &Herdr, pane_id: &str) -> anyhow::Result<Vec<Board>> {
    let socket = config::own_herdr_socket();
    let boards = store.boards_of_agent(socket.as_deref(), pane_id, None)?;
    if !boards.is_empty() {
        return Ok(boards);
    }
    // A link also holds the agent's name, because its pane gets a new id when
    // it moves to another workspace.
    let agents = herdr.agents().context("read herdr agents")?.agents;
    let name = agents
        .into_iter()
        .find(|agent| agent.pane_id.as_deref() == Some(pane_id))
        .and_then(|agent| agent.name);
    match name {
        Some(name) => Ok(store.boards_of_agent(socket.as_deref(), pane_id, Some(&name))?),
        None => Ok(Vec::new()),
    }
}

pub fn refresh_changed_badges(
    herdr: &Herdr,
    store: &Store,
    board: &Board,
    changes: &[AgentSyncChange],
    mode: WorkspaceMode,
) {
    for change in changes {
        if let Ok(Some(item)) = store.get_item(board.id, &change.key) {
            refresh_item_badges(herdr, store, &item, mode);
        }
    }
}

pub fn agent_status_by_pane(agents: &[Agent]) -> HashMap<String, String> {
    agents
        .iter()
        .filter_map(|agent| Some((agent.pane_id.clone()?, agent.agent_status.clone()?)))
        .collect()
}
