//! When the Start Queue chooses the Machine of an item, and by which rules (ADR 0005).
//!
//! How it chooses is in [`crate::domain::machine_choice`], and that it holds in the store. This
//! adds what those do not know: the settings, and which Herdr sessions can be reached.

use std::collections::HashSet;
use std::path::Path;

use jiff::Timestamp;

use super::auto_review::tab::is_overdue;
use super::sessions::OtherSessions;
use crate::config::{Config, socket_path};
use crate::domain::{Board, HubLink, MachineRule, MachineRules, Presence, QueuedStart};
use crate::herdr::Herdr;
use crate::store::{Store, StoreError};

/// The connection to the Hub, if this computer shares the `board`. Without that, there is no other
/// Machine to choose.
fn link_if_shared(store: &Store, board: &Board) -> Result<Option<HubLink>, StoreError> {
    match store.shared_board(board.id)? {
        Some(_) => store.hub(),
        None => Ok(None),
    }
}

/// Whether the queue chooses for all items without a Machine. A human wants that once they have
/// said which Machines come first, or that this computer gets nothing new.
pub(super) fn is_usual(store: &Store, board: &Board, config: &Config) -> Result<bool, StoreError> {
    let link = link_if_shared(store, board)?;
    Ok(link.is_some_and(|link| config.ranks_machines() || !config.machine(&link.name).assign))
}

/// Whether there is a Machine that the queue may choose one day: it gets new items, and is this
/// computer or has joined the board.
pub(super) fn has_candidates(
    store: &Store,
    board: &Board,
    config: &Config,
    link: &HubLink,
) -> Result<bool, StoreError> {
    for machine in &link.machines {
        if is_candidate(store, board, config, link, &machine.name)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The same for the work of `machine`, which is not there: whether there is another one, and that
/// is not away as well.
pub(super) fn has_other(
    store: &Store,
    board: &Board,
    config: &Config,
    link: &HubLink,
    machine: &str,
) -> Result<bool, StoreError> {
    let others = link.machines.iter().map(|machine| machine.name.as_str());
    for name in others.filter(|name| *name != machine && link.away(name).is_none()) {
        if is_candidate(store, board, config, link, name)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn is_candidate(
    store: &Store,
    board: &Board,
    config: &Config,
    link: &HubLink,
    name: &str,
) -> Result<bool, StoreError> {
    if !config.machine(name).assign {
        return Ok(false);
    }
    let was_there = link.presence(name, Timestamp::now()) != Presence::NeverConnected;
    Ok(link.is_this(name) || was_there && store.has_joined(board.id, name)?)
}

/// The Machines that were not there and are online again, perhaps only for a moment. That only
/// matters if their work is handed over by itself: it would be again and again.
fn unsettled(link: &HubLink, config: &Config) -> HashSet<String> {
    let names = link.machines.iter().map(|machine| &machine.name);
    let is_handed_over = |name: &&String| config.machine(name).hand_over_after().is_some();
    let unsettled = names.filter(is_handed_over);
    unsettled
        .filter(|name| link.absent_since(name).is_some())
        .cloned()
        .collect()
}

/// What the queue has to know at the moment to choose. There is nothing to know as long as this
/// computer does not share the board.
pub(super) fn machine_rules(
    store: &Store,
    board: &Board,
    config: &Config,
) -> Result<MachineRules, StoreError> {
    let Some(link) = link_if_shared(store, board)? else {
        return Ok(MachineRules::default());
    };
    let names = link.machines.iter().map(|machine| machine.name.as_str());
    let machines = names.filter_map(|name| {
        let settings = config.machine(name);
        settings.assign.then(|| MachineRule {
            name: name.to_string(),
            rank: settings.rank(),
            limit: config.wip_limits.in_progress_on(Some(name)),
        })
    });
    let mut rules = MachineRules {
        machines: machines.collect(),
        unsettled: unsettled(&link, config),
        ..MachineRules::default()
    };
    if !rules.machines.iter().any(|rule| link.is_this(&rule.name)) {
        // Nobody starts anything here anyway.
        return Ok(rules);
    }

    let ours = socket_path();
    let mut sockets = HashSet::from([ours.to_string_lossy().into_owned()]);
    for (_, queued) in store.start_queue(board.id)? {
        let is_ours = Path::new(&queued.herdr_socket) == ours;
        if !is_ours && queued.due_at.is_some() && is_overdue(queued.due_at.as_deref()) {
            rules.overdue.insert(queued.id);
        }
        sockets.insert(queued.herdr_socket);
    }
    let herdr = Herdr::new();
    let sessions = OtherSessions::new(&herdr);
    sockets.retain(|socket| sessions.is_unreachable(socket));
    rules.unreachable = sockets;
    Ok(rules)
}

/// The Start Queue of the `board` with what it would choose now, for whoever shows it.
pub fn chosen_queue(
    store: &Store,
    board: &Board,
    config: &Config,
) -> Result<Vec<(String, QueuedStart)>, StoreError> {
    let queue = store.start_queue(board.id)?;
    if queue.iter().all(|(_, queued)| queued.choice.is_none()) {
        return Ok(queue);
    }
    store.chosen_queue(board.id, &machine_rules(store, board, config)?)
}
