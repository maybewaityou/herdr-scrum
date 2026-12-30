//! When the Start Queue chooses the Machine of an item, and by which rules (ADR 0005).
//!
//! How it chooses is in [`crate::domain::machine_choice`], and that it holds in the store. This
//! adds what those do not know: the settings, and which Herdr sessions can be reached.

use std::collections::HashSet;
use std::path::Path;

use jiff::Timestamp;

use super::auto_review::tab::is_overdue;
use super::refusal::Refusal;
use super::sessions::OtherSessions;
use crate::config::{Config, MachineConfig, socket_path};
use crate::domain::{
    Board, Difficulty, HubLink, Item, MachineRule, MachineRules, Presence, QueuedStart,
};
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
/// said which Machines come first, or that this computer gets nothing new. If not, it still chooses
/// for those that are above [`max_difficulty_here`].
pub(super) fn is_usual(store: &Store, board: &Board, config: &Config) -> Result<bool, StoreError> {
    let link = link_if_shared(store, board)?;
    Ok(link.is_some_and(|link| config.ranks_machines() || !config.machine(&link.name).assign))
}

/// How hard the hardest items are that this computer takes, for which the queue chooses another
/// Machine otherwise. `None` if it takes all, or if there is no other Machine: a harder item is
/// refused then.
pub(super) fn max_difficulty_here(
    store: &Store,
    board: &Board,
    config: &Config,
) -> Result<Option<Difficulty>, StoreError> {
    let link = link_if_shared(store, board)?;
    Ok(link.and_then(|link| config.machine(&link.name).max_difficulty))
}

/// The Start Queue of the `board`, with a choice for each item that the queue chooses a Machine for
/// by the settings and the difficulties as they are now. Which one is up to [`chosen_queue`].
pub(super) fn start_queue(
    store: &Store,
    board: &Board,
    config: &Config,
) -> Result<Vec<(String, QueuedStart)>, StoreError> {
    let max_difficulty = max_difficulty_here(store, board, config)?;
    store.start_queue_within(board.id, max_difficulty)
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
    why_none_of(store, board, config, link, item, |_| true)
}

/// Why no Machine can go on with the `item` instead of `machine`, which is not there. `None` if
/// there is another one that takes it and is not away as well. Without one, the work stays where
/// it is: anywhere else it would only wait, and that Machine may be the first that can go on.
pub(super) fn why_no_other(
    store: &Store,
    board: &Board,
    config: &Config,
    link: &HubLink,
    item: &Item,
    machine: &str,
) -> Result<Option<Refusal>, StoreError> {
    let is_there = |name: &str| name != machine && link.away(name).is_none();
    why_none_of(store, board, config, link, item, is_there)
}

/// The same for the Machines that `counts` accepts.
fn why_none_of(
    store: &Store,
    board: &Board,
    config: &Config,
    link: &HubLink,
    item: &Item,
    counts: impl Fn(&str) -> bool,
) -> Result<Option<Refusal>, StoreError> {
    let key = item.key.clone();
    let mut why = Refusal::NoMachineToChoose { key: key.clone() };
    let names = link.machines.iter().map(|machine| machine.name.as_str());
    for name in names.filter(|name| counts(name)) {
        let may_come = || {
            let presence = link.presence(name, Timestamp::now());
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

/// Since when a Machine with these `settings` is online again without the queue choosing it, see
/// [`unsettled`]. `None` if it does, or if there is another reason why it does not.
pub fn settling_since(
    link: &HubLink,
    settings: &MachineConfig,
    name: &str,
    now: Timestamp,
) -> Option<Timestamp> {
    let is_chosen_otherwise =
        settings.assign && settings.hand_over_after().is_some() && link.away(name).is_none();
    link.back_since(name, now).filter(|_| is_chosen_otherwise)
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
        unsettled: unsettled(&link, config),
        max_difficulty_here: config.machine(&link.name).max_difficulty,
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
    let queue = start_queue(store, board, config)?;
    if queue.iter().all(|(_, queued)| queued.choice.is_none()) {
        return Ok(queue);
    }
    store.chosen_queue(board.id, &machine_rules(store, board, config)?)
}
