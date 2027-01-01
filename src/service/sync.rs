//! Carrying the states of agents from Herdr over to the board.
//!
//! The TUI, `sync` and the plugin's event hook all do this, often at the same
//! time and in processes that know nothing of each other.

use std::collections::HashMap;
use std::fs::File;

use anyhow::Context;
use jiff::Timestamp;

use crate::config::Config;
use crate::domain::{
    AGENT_CHECKING, AGENT_QUEUED, AgentStatus, Board, Item, ItemFinalize, Message, OpenCheck,
    Status,
};
use crate::herdr::{Agent, Herdr};
use crate::service::agent_tests;
use crate::service::auto_review;
use crate::service::herdr_runs;
use crate::service::live_connection;
use crate::service::refresh_item_badges;
use crate::service::sessions::gone_sessions;
use crate::service::shown_agents;
use crate::service::steps_back;
use crate::service::worktree::mode_of_the_work_in;
use crate::store::{AgentStateUpdate, AgentSyncChange, RecordedAgent, Store, StoreError};

/// Herdr's agents at one moment, and what that changed on each board.
pub struct AgentSync {
    pub agents: Vec<Agent>,
    pub updates: Vec<AgentStateUpdate>,
    /// In the order the boards were given.
    pub boards: Vec<anyhow::Result<AgentChanges>>,
    /// The moment as of which the states were judged, for what a caller does next with them,
    /// such as waiting for the next look.
    pub at: Timestamp,
}

#[derive(Debug, Default)]
pub struct AgentChanges {
    pub items: Vec<AgentSyncChange>,
    /// Items whose reviewer disappeared without a verdict.
    pub aborted_reviews: Vec<String>,
    /// Items whose finalizer disappeared before finishing.
    pub aborted_finalizes: Vec<String>,
    /// The rounds whose finalizer just stopped without a result, with the keys of
    /// their items.
    pub stopped_finalizes: Vec<(String, ItemFinalize)>,
}

impl AgentChanges {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
            && self.aborted_reviews.is_empty()
            && self.aborted_finalizes.is_empty()
            && self.stopped_finalizes.is_empty()
    }

    /// What the human has to know about the finalizers that just stopped.
    pub fn stopped_finalizers(&self) -> impl Iterator<Item = String> {
        self.stopped_finalizes
            .iter()
            .map(|(key, finalize)| format!("{key} needs you: {}", finalize.stopped_because()))
    }
}

/// Herdr's agents at one moment. Until this is dropped, no other process
/// carries their states over to a board.
struct Observation {
    agents: Vec<Agent>,
    updates: Vec<AgentStateUpdate>,
    _lock: Option<File>,
}

impl Observation {
    fn new(store: &Store, herdr: &Herdr) -> anyhow::Result<Self> {
        let lock = lock(store, "sync").context("lock the agent sync")?;
        let agents = herdr.agents().context("read herdr agents")?.agents;
        let updates = states(&agents);
        Ok(Self {
            agents,
            updates,
            _lock: lock,
        })
    }
}

pub(super) fn states(agents: &[Agent]) -> Vec<AgentStateUpdate> {
    let state = |agent: &Agent| AgentStateUpdate {
        pane_id: agent.pane_id.clone(),
        agent_name: agent.name.clone(),
        status: agent.status(),
    };
    agents.iter().map(state).collect()
}

/// Read Herdr's agents once and apply their states to every board.
///
/// Only one process at a time does this. Without the lock, one that read first
/// but writes last would put an outdated state on the board, and the event hook
/// does not come back to correct it: it runs once per change.
///
/// This also looks after the items of other Herdr sessions that are gone, see
/// [`sessions`](super::sessions): nobody else would notice that their agents are.
pub fn sync_agents(
    store: &mut Store,
    herdr: &Herdr,
    config: &Config,
    boards: &[Board],
) -> anyhow::Result<AgentSync> {
    let (seen, run) = observe_one_run(store, herdr)?;
    // One moment for what the age of a link and a check means and for how long the board
    // waits until it looks again. Both happen after this; if they were told apart, a grace
    // that ends between them would be missed.
    let at = Timestamp::now();
    let gone = gone_sessions(store).context("look for other herdr sessions")?;
    let boards = boards
        .iter()
        .map(|board| apply(store, board, config, &seen.updates, &gone, at))
        .collect();
    if let Some(run) = run {
        // The next sync does it if this one cannot.
        let _ = herdr_runs::remember(store, herdr, &run, &seen.agents);
    }
    Ok(AgentSync {
        agents: seen.agents,
        updates: seen.updates,
        boards,
        at,
    })
}

/// The agents of Herdr, after all ids on record that may be those of others by now were marked.
/// Returns the run of Herdr that both are of, unless it cannot be seen.
fn observe_one_run(
    store: &mut Store,
    herdr: &Herdr,
) -> anyhow::Result<(Observation, Option<String>)> {
    loop {
        let run = herdr_runs::recognize(store, herdr)?;
        let seen = Observation::new(store, herdr)?;
        // Herdr may have started again in between, or only then.
        if store.is_copy() || herdr.run() == run {
            return Ok((seen, run));
        }
    }
}

/// Items on their way back to agents that may be at work already.
///
/// An item that goes back to In Progress waits for its agent to start working,
/// and until then the board ignores that the agent stops. An agent that is at
/// work already causes no event that would end the wait, so what it is doing has
/// to be read here.
///
/// Call [`begin`](Self::begin) before the change and [`finish`](Self::finish)
/// after it. The agents are read first and the lock is held in between, so an
/// event hook for anything they do later finds the wait settled.
///
/// That of an item at another Machine is not read here. What that has said last still holds,
/// because it says so as soon as something changes.
pub(super) struct HandBack {
    /// `None` if none of the items has an agent on this computer.
    seen: Option<anyhow::Result<Observation>>,
}

impl HandBack {
    pub(super) fn begin(store: &Store, herdr: &Herdr, items: &[Item]) -> Self {
        let any_agent = items.iter().any(|item| {
            // If the database does not say, the change that follows says why.
            (item.pane_id.is_some() || item.agent_name.is_some())
                && !matches!(store.open_dispatch(item.id), Ok(Some(_)))
        });
        Self {
            seen: any_agent.then(|| Observation::new(store, herdr)),
        }
    }

    /// Apply what was read to `items`, which are in progress again, and return
    /// warnings about them.
    ///
    /// Every other item is left alone, even if its agent has stopped: a sync
    /// reports what it moves.
    pub(super) fn finish(
        self,
        store: &mut Store,
        items: &mut [Item],
        config: &Config,
    ) -> Vec<Message> {
        let waiting: Vec<&str> = items
            .iter()
            .filter(|item| item.awaiting_agent_work)
            .map(|item| item.key.as_str())
            .collect();
        let Some(board_id) = items.first().map(|item| item.board_id) else {
            return Vec::new();
        };
        if waiting.is_empty() {
            return Vec::new();
        }

        let mut changes = store
            .follow_told_states(board_id, &waiting)
            .map_err(anyhow::Error::from);
        if let Some(seen) = self.seen {
            changes = changes.and_then(|mut changes| {
                let updates = &seen?.updates;
                changes.extend(store.apply_agent_states_to_waiting(
                    board_id,
                    &waiting,
                    updates,
                    config.agent_test_limit(),
                )?);
                Ok(changes)
            });
        }
        let warnings = match changes {
            Ok(changes) => changes.iter().filter_map(back_again).collect(),
            Err(error) => {
                let warning =
                    super::warnings::hand_back_unknown(&waiting.join(", "), &format!("{error:#}"));
                vec![warning]
            }
        };
        for item in items {
            if let Ok(Some(current)) = store.get_item(item.board_id, &item.key) {
                *item = current;
            }
        }
        warnings
    }
}

/// Why an item did not stay In Progress. That its agent goes on is no news.
fn back_again(change: &AgentSyncChange) -> Option<Message> {
    let machine = change.machine.as_deref();
    match change.to {
        Status::Blocked => Some(super::warnings::handed_back_blocked(&change.key, machine)),
        Status::Review => Some(super::warnings::handed_back_exited(&change.key, machine)),
        _ => None,
    }
}

/// Let only one process at a time do `what`, until the file is dropped. An
/// in-memory database has no other process.
pub(super) fn lock(store: &Store, what: &str) -> std::io::Result<Option<File>> {
    let Some(path) = store.path() else {
        return Ok(None);
    };
    let lock = File::create(path.with_extension(format!("{what}.lock")))?;
    lock.lock()?;
    Ok(Some(lock))
}

/// `gone` are the sockets of the other Herdr sessions whose agents are gone.
fn apply(
    store: &mut Store,
    board: &Board,
    config: &Config,
    updates: &[AgentStateUpdate],
    gone: &[String],
    at: Timestamp,
) -> anyhow::Result<AgentChanges> {
    let limit = config.agent_test_limit();
    let mut items = store.record_waiting_agents(board.id, updates)?;
    // After the agents were read: one that has ended its turn has started its checks before.
    auto_review::end_abandoned(store, board, config)?;
    agent_tests::end_abandoned(store, board, config)?;
    items.extend(store.apply_agent_states_at(board.id, updates, at, limit)?);
    let mut changes = AgentChanges {
        items,
        // A reviewer that exits without a verdict must not lock the item out of
        // the next review round. This is independent from the implementation
        // link.
        aborted_reviews: store.abort_stale_reviews(board.id, updates)?,
        aborted_finalizes: store.abort_stale_finalizes(board.id, updates)?,
        stopped_finalizes: store.record_stopped_finalizers_at(board.id, updates, at, limit)?,
    };
    let checks = steps_back::open_checks(store, config)?;
    let mut is_news = store.tell_agent_states(board.id, updates, &checks, limit)?;
    shown_agents::record(store, board, updates, config)?;
    for session in gone {
        let items = store.apply_gone_session(board.id, session, limit)?;
        changes.items.extend(items);
        is_news |= store.tell_gone_session(board.id, session, limit)?;
        let reviews = store.abort_reviews_of_gone_session(board.id, session)?;
        changes.aborted_reviews.extend(reviews);
        let finalizes = store.abort_finalizes_of_gone_session(board.id, session)?;
        changes.aborted_finalizes.extend(finalizes);
    }
    if is_news {
        live_connection::wake(store);
    }
    Ok(changes)
}

/// The boards that the agent in `pane_id` works for; none for most agents.
pub fn boards_of_agent(store: &Store, herdr: &Herdr, pane_id: &str) -> anyhow::Result<Vec<Board>> {
    let boards = store.boards_of_agent(pane_id, None)?;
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
        Some(name) => Ok(store.boards_of_agent(pane_id, Some(&name))?),
        None => Ok(Vec::new()),
    }
}

/// `config` is that of this computer.
pub fn refresh_changed_badges(
    herdr: &Herdr,
    store: &Store,
    board: &Board,
    changes: &[AgentSyncChange],
    config: &Config,
) {
    for change in changes {
        if let Ok(Some(item)) = store.get_item(board.id, &change.key) {
            let mode = mode_of_the_work_in(store, board, config, &item);
            refresh_item_badges(herdr, store, &item, mode);
        }
    }
}

/// How the agent of each item of a board is doing, by the id of the item. `agents` are
/// those of this Herdr session. For an item at another Machine, it is what that has said last.
/// One that has ended its turn to wait for the checks of its item is [`AGENT_CHECKING`], or
/// [`AGENT_QUEUED`] while it is not their turn. Another Machine calls it `working` like one that
/// runs them itself, so there it is the same for both. One that waits for what it runs with `item
/// test` is `working` as well.
///
/// An item whose agent is in another session has no status here, just like one whose agent
/// is gone: the agent with the same pane id is somebody else's.
///
/// In the copy of a board, it is what its Main Machine has written down about its own agents. The
/// `agents` of this computer are not theirs then, even if they have the same panes.
pub fn agent_statuses(
    store: &Store,
    board: &Board,
    agents: &[Agent],
    config: &Config,
) -> Result<HashMap<i64, String>, StoreError> {
    let mut statuses = if store.is_copy() {
        store.shown_agent_statuses(board.id)?
    } else {
        statuses_here(store, board, agents, config)?
    };
    statuses.extend(store.told_agent_statuses(board.id)?);
    for (item_id, dispatch) in store.open_dispatches(board.id)? {
        if let Some(check) = dispatch.check
            && let Some(status) = statuses.get_mut(&item_id)
            && *status == AgentStatus::Working.as_str()
        {
            let checking = match check {
                OpenCheck::Queued { .. } => AGENT_QUEUED,
                OpenCheck::Running => AGENT_CHECKING,
            };
            *status = checking.to_string();
        }
    }
    Ok(statuses)
}

/// [`agent_statuses`] of the items whose agents are in this Herdr session.
fn statuses_here(
    store: &Store,
    board: &Board,
    agents: &[Agent],
    config: &Config,
) -> Result<HashMap<i64, String>, StoreError> {
    let by_pane: HashMap<&str, &str> = agents
        .iter()
        .filter_map(|agent| Some((agent.pane_id.as_deref()?, agent.agent_status.as_deref()?)))
        .collect();
    let panes = store.panes_in_this_session(board.id)?.into_iter();
    let mut statuses: HashMap<i64, String> = panes
        .filter_map(|(item_id, pane)| Some((item_id, by_pane.get(&*pane)?.to_string())))
        .collect();
    let agents = states(agents);
    for item_id in agent_tests::awaited_by_developers(store, board, &agents, config)? {
        if let Some(status) = statuses.get_mut(&item_id) {
            *status = AgentStatus::Working.as_str().to_string();
        }
    }
    for (item_id, round) in store.agents_waiting_for_checks(board.id, &agents)? {
        if let Some(status) = statuses.get_mut(&item_id)
            && auto_review::is_running(store, round.id)
        {
            *status = round.status_of_waiting_agent().to_string();
        }
    }
    Ok(statuses)
}

/// Of what kind the agents of a board are, such as `claude`, by the id of the item. One of
/// which nobody knows it is not among them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentKinds {
    /// The agents that the items are linked to, whether or not they are still there, and those
    /// whose work is in Review.
    pub developers: HashMap<i64, String>,
    /// The Reviewers that are at work.
    pub reviewers: HashMap<i64, String>,
}

/// The kinds that were recorded when the agents were started. For the others, those of an
/// older version and those that were linked by hand, it is what `agents`, those of this Herdr
/// session, has for the same pane.
pub fn agent_kinds(
    store: &Store,
    board: &Board,
    agents: &[Agent],
) -> Result<AgentKinds, StoreError> {
    let kinds = |recorded: Vec<RecordedAgent>| {
        let kinds = recorded.into_iter().filter_map(|recorded| {
            let listed = |pane: String| {
                let agent = agents.iter().find(|it| it.pane_id.as_ref() == Some(&pane));
                agent?.agent.clone().filter(|kind| !kind.is_empty())
            };
            let kind = recorded.kind.or_else(|| listed(recorded.pane_id?))?;
            Some((recorded.item_id, kind))
        });
        kinds.collect()
    };
    Ok(AgentKinds {
        developers: kinds(store.recorded_agents(board.id)?),
        reviewers: kinds(store.recorded_reviewers(board.id)?),
    })
}
