//! When the Start Queue chooses the Machine of an item, and by which rules (ADR 0005).
//!
//! How it chooses is in [`crate::domain::machine_choice`], and that it holds in the store. This
//! adds what those do not know: the settings, and which Herdr sessions can be reached.

use std::collections::HashSet;
use std::path::Path;

use super::auto_review::tab::is_overdue;
use super::refusal::Refusal;
use super::sessions::OtherSessions;
use crate::config::{Config, socket_path};
use crate::domain::{Board, HubLink, Item, MachineRule, MachineRules, Presence, QueuedStart};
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

/// Why the queue can never choose a Machine for the `item`, however long that waits. `None` if
/// there is one that it may choose one day: it takes such items, and is this computer or has
/// joined the board.
pub(super) fn why_none(
    store: &Store,
    board: &Board,
    config: &Config,
    link: &HubLink,
    item: &Item,
) -> Result<Option<Refusal>, StoreError> {
    let key = item.key.clone();
    let mut why = Refusal::NoMachineToChoose { key: key.clone() };
    for machine in &link.machines {
        let name = machine.name.as_str();
        let may_come = || {
            let presence = link.presence(name, jiff::Timestamp::now());
            Ok::<_, StoreError>(
                presence != Presence::NeverConnected && store.has_joined(board.id, name)?,
            )
        };
        let settings = config.machine(name);
        if !settings.assign || !link.is_this(name) && !may_come()? {
            continue;
        }
        let difficulty = item.difficulty;
        if item.assumed_difficulty().is_within(settings.max_difficulty) {
            return Ok(None);
        }
        let key = key.clone();
        why = Refusal::TooHardForAll { key, difficulty };
    }
    Ok(Some(why))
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
            max_difficulty: settings.max_difficulty,
        })
    });
    let mut rules = MachineRules {
        machines: machines.collect(),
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
