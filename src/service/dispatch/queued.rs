//! Dispatching items out of the Start Queue (ADR 0004).
//!
//! An item for another Machine waits until what it depends on is Done and merged, that Machine is
//! Online, and it has room for one more. It belongs to no Herdr session. So whoever moves the
//! queues on may dispatch it, and so does every step that deals with the Hub: that learns first
//! which Machines are back, and what has become of the items that took up the room.
//!
//! Some items have no Machine, and the queue chooses one of those that it could dispatch them to now
//! ([`machine_choice`]). If it chooses this computer, the item stays in the queue until a sync
//! starts it here.
//!
//! An item leaves the queue in the transaction that dispatches it. So two processes cannot
//! dispatch it twice, and none that is interrupted leaves one behind that takes up room and is
//! never dispatched. Nothing is tried twice either: an item that cannot be packed leaves the
//! queue, and the human hears why. What comes after the Dispatch is up to
//! [`starting`](super::starting).

use anyhow::Context;
use jiff::Timestamp;

use super::{
    DispatchOptions, DispatchOutcome, Dispatched, NotItsTurn, Order, Parcels, Place, Places, Turn,
    absent, ask_hub, dispatch, guard_connected, guard_registered, keys_of, not_joined,
    not_startable, plan_with, send_dispatched, somebody_listens, worktree_branch,
};
use crate::config::Config;
use crate::domain::dispatch::Dispatch;
use crate::domain::{
    Board, Destination, EventKind, HubLink, Item, MachineRules, Message, Presence, QueuedStart,
    event_note,
};
use crate::service::assign::guard_start_on;
use crate::service::auto_review::{Notice, Progress};
use crate::service::machine_choice::{self, machine_rules};
use crate::service::messages::Exchange;
use crate::service::refusal::Refusal;
use crate::service::unmerged::{self, Waiting};
use crate::service::warnings as own_warnings;
use crate::store::{StartAt, Store, StoreError};

/// Refuse items that may not be queued to start `at` that place. All of them may be, or none.
///
/// Waiting is what the queue is for. So it does not matter whether a Machine is Offline or an
/// item depends on others, but somebody has to be there who can get the item one day.
pub(in crate::service) fn guard_queueable(
    store: &Store,
    board: &Board,
    config: &Config,
    keys: &[String],
    at: StartAt<'_>,
) -> anyhow::Result<()> {
    if let StartAt::Chosen = at {
        guard_connected(store.hub()?.as_ref())?;
        if store.shared_board(board.id)?.is_none() {
            let key = keys.first().cloned().unwrap_or_default();
            return Err(StoreError::BoardNotShared(key).into());
        }
    }
    let is_not_queued = |item: &Item| Ok(store.guard_start_not_queued(item)?);
    let places = Places::in_the_queue(store, board, config, at)?;
    let plan = plan_with(store, board, config, keys, &places, true, is_not_queued)?;
    let Some(link) = &places.link else {
        return Ok(());
    };
    let mut problems = Vec::new();
    let chosen = plan.items.iter().map(|(item, _)| item);
    for item in chosen.filter(|item| matches!(places.of(item), Place::Chosen)) {
        let Some(why) = machine_choice::why_none(store, board, config, link, item)? else {
            continue;
        };
        // That is so for all of them.
        let is_said = matches!(why, Refusal::NoMachineToChoose { .. });
        problems.push(why.into());
        if is_said {
            break;
        }
    }
    for (machine, items) in plan.elsewhere() {
        if link.presence(machine, Timestamp::now()) == Presence::NeverConnected {
            problems.extend(absent(link, machine, &items));
        } else if !store.has_joined(board.id, machine)? {
            problems.push(not_joined(board, machine, keys_of(&items)));
        }
    }
    not_startable(problems.into_iter())
}

/// Take down which work those items depend on that is not merged yet, which are about to be queued
/// to start `at` that place, and the same for the queue: see [`unmerged`]. A preview does so too.
/// It decides nothing, and is only what Git says at the moment.
pub(in crate::service) fn look_for_unmerged(
    store: &mut Store,
    board: &Board,
    config: &Config,
    keys: &[String],
    at: StartAt<'_>,
) -> Result<(), StoreError> {
    let places = Places::in_the_queue(store, board, config, at)?;
    let mut about_to = Vec::with_capacity(keys.len());
    for key in keys {
        if let Some(item) = store.get_item(board.id, key)? {
            let may_start_elsewhere = !matches!(places.of(&item), Place::Here);
            about_to.push(Waiting {
                item,
                may_start_elsewhere,
            });
        }
    }
    unmerged::look(store, board, config, about_to)
}

/// Learn from the Hub how the other Machines are at the moment. If it cannot be reached, what it
/// said last has to do: the items only wait.
pub fn look_around(store: &mut Store, board: &Board) {
    let _ = ask_hub(store, board);
}

/// Take down which items of a preview would be dispatched at once, and where.
pub(in crate::service) fn preview(
    store: &Store,
    board: &Board,
    config: &Config,
    items: &mut [(Item, QueuedStart)],
) -> Result<(), StoreError> {
    let here = store.hub()?.map(|hub| hub.name);
    for (_, queued) in items {
        if queued.choice.is_some() {
            let next = queued
                .next_machine()
                .filter(|next| here.as_deref() != Some(next));
            if let Some(machine) = next.map(str::to_string) {
                queued.destination = Some(Destination {
                    machine,
                    waits_until_online: false,
                    is_away: false,
                });
                queued.starting_since = Some(Timestamp::now().to_string());
            }
            continue;
        }
        let Some(machine) = queued.machine().filter(|_| queued.waits_for_room()) else {
            continue;
        };
        let limit = config.wip_limits.in_progress_on(Some(machine));
        let room = store.room_on(board.id, machine, limit)?;
        if room.is_none_or(|room| queued.ahead < room) {
            queued.starting_since = Some(Timestamp::now().to_string());
        } else {
            queued.ahead -= room.unwrap_or_default();
        }
    }
    Ok(())
}

/// What dispatching those items of a [`preview`] would do that would be dispatched at once.
pub fn preview_dispatches(
    store: &mut Store,
    board: &Board,
    config: &Config,
    items: &[(Item, QueuedStart)],
) -> Vec<(String, anyhow::Result<DispatchOutcome>)> {
    let mut parcels = Parcels::default();
    let due = items.iter().filter(|(_, queued)| queued.is_starting());
    due.filter_map(|(item, queued)| {
        let options = DispatchOptions {
            agent: Some(queued.agent.clone()),
            dry_run: true,
            ..DispatchOptions::default()
        };
        let order = Order {
            key: &item.key,
            machine: queued.machine()?,
            turn: None,
        };
        let outcome = dispatch(store, board, config, order, &options, &mut parcels);
        Some((item.key.clone(), outcome))
    })
    .collect()
}

/// Dispatch all items of the board whose turn it is now, and have them sent. For a human who has
/// just `queued` some and wants to know what has become of them.
pub fn dispatch_queued(
    store: &mut Store,
    board: &Board,
    config: &Config,
    queued: &[(Item, QueuedStart)],
) -> anyhow::Result<Dispatched> {
    let mut done = Dispatched::default();
    let ended = dispatch_due(store, board, config, None, &mut done);
    let elsewhere = || queued.iter().filter(|(_, it)| it.may_start_elsewhere());
    // A step that deals with the Hub may have been faster.
    for (item, entry) in elsewhere() {
        let is_known = done.results.iter().any(|(key, _)| *key == item.key);
        if !is_known && let Some(open) = store.open_dispatch(item.id)? {
            let outcome = made(board, config, item, &entry.agent, open);
            done.results.push((item.key.clone(), Ok(outcome)));
        }
    }
    if done.results.iter().any(|(_, result)| result.is_ok()) {
        done.warnings = send_dispatched(store, config);
    } else if waits_for_machine(store, board, config)? && !somebody_listens(store) {
        done.warnings.push(own_warnings::no_listener_to_hub());
    }
    // It may have given the item up as well, and the Hub may have refused it just now.
    for (item, _) in elsewhere() {
        let Some(why) = given_up(store, item)? else {
            continue;
        };
        let mut known = done.results.iter_mut();
        match known.find(|(key, _)| *key == item.key) {
            Some((_, Err(_))) => {}
            Some((_, result)) => *result = Err(why.into()),
            None => done.results.push((item.key.clone(), Err(why.into()))),
        }
    }
    let asked: Vec<&str> = queued.iter().map(|(item, _)| item.key.as_str()).collect();
    in_order(&mut done.results, &asked);
    ended.context("Start Queue").map(|()| done)
}

/// Whether anything in the queue waits for nothing but a Machine other than this computer, or for
/// any that the queue may choose.
fn waits_for_machine(store: &Store, board: &Board, config: &Config) -> Result<bool, StoreError> {
    let queue = machine_choice::start_queue(store, board, config)?;
    let mut queue = queue.iter().map(|(_, queued)| queued);
    Ok(queue.any(|queued| queued.may_start_elsewhere() && !queued.has_open_dependencies()))
}

/// Why no agent starts on an item that was in the queue, as its history says.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct GivenUp(pub Message);

/// Whether the last thing that has happened to an item is that it was given up.
fn given_up(store: &Store, item: &Item) -> Result<Option<GivenUp>, StoreError> {
    let last = store.events_for_item(item.id)?.pop();
    let why = last.and_then(|event| {
        let kind = event.event_kind()?;
        let note = event.note?;
        let is_failure = matches!(
            kind,
            EventKind::QueuedStartFailed | EventKind::DispatchFailed
        );
        let read = || kind.read_note(&note);
        // Anything that no template reads was written by an error or an older version, in
        // its own words; it stays that way.
        is_failure.then(|| read().unwrap_or_else(|| Message::verbatim(&note)))
    });
    Ok(why.map(GivenUp))
}

/// Put the results into the order in which the items were `asked` for, whoever was faster. Those of
/// other items whose turn it was come last.
fn in_order<T>(results: &mut [(String, T)], asked: &[&str]) {
    let place = |key: &str| {
        asked
            .iter()
            .position(|it| *it == key)
            .unwrap_or(asked.len())
    };
    results.sort_by_key(|(key, _)| place(key));
}

/// A Dispatch that another process has made for an item in the queue.
fn made(
    board: &Board,
    config: &Config,
    item: &Item,
    agent: &str,
    dispatch: Dispatch,
) -> DispatchOutcome {
    DispatchOutcome {
        key: item.key.clone(),
        machine: dispatch.machine,
        dispatch: Some(dispatch.id),
        agent: agent.to_string(),
        branch: worktree_branch(board, item),
        base_branch: dispatch.base.branch,
        base_commit: dispatch.base.commit,
        setup: config.setup_for(&board.slug).command,
        dry_run: false,
        earlier_work: None,
        warning: None,
    }
}

/// Dispatch all items whose turn it is. The caller has to have them sent: if there are any, there
/// are notices. Within a step, the `exchange` goes on in the meantime.
pub(in crate::service) fn advance(
    store: &mut Store,
    board: &Board,
    config: &Config,
    exchange: Option<&mut Exchange<'_>>,
) -> Progress {
    let mut done = Dispatched::default();
    let mut progress = Progress::default();
    if let Err(error) = dispatch_due(store, board, config, exchange, &mut done) {
        let warning = own_warnings::start_queue_failed(&format!("{error:#}"));
        progress.warnings.push(warning);
    }
    for (key, result) in done.results {
        // The human hears of a failure as they do of every item whose turn it was.
        let Ok(outcome) = result else {
            continue;
        };
        let warning = outcome
            .warning
            .map(|warning| own_warnings::with_key(&key, warning));
        progress.warnings.extend(warning);
        let machine = outcome.machine;
        progress.notices.push(Notice::Dispatched { key, machine });
    }
    progress
}

/// Dispatch one item after the other, as long as it is anybody's turn. What has become of them is
/// in `done`, also if this fails.
fn dispatch_due(
    store: &mut Store,
    board: &Board,
    config: &Config,
    exchange: Option<&mut Exchange<'_>>,
    done: &mut Dispatched,
) -> anyhow::Result<()> {
    give_up_unreachable(store, board, config, done)?;
    let queue = machine_choice::start_queue(store, board, config)?;
    if !queue.iter().any(|(_, it)| it.may_start_elsewhere()) {
        return Ok(());
    }
    let mut parcels = Parcels {
        exchange,
        ..Parcels::default()
    };
    let rules = machine_rules(store, board, config)?;
    let mut tried = Vec::new();
    loop {
        // Every time: packing the one before may have taken minutes.
        unmerged::look(store, board, config, Vec::new())?;
        let Some(next) = next(store, board, config, &rules, &tried)? else {
            return Ok(());
        };
        let Next {
            key,
            queued,
            machine,
            turn,
        } = next;
        tried.push((turn.id, machine.clone()));
        let options = DispatchOptions {
            agent: Some(queued.agent.clone()),
            ..DispatchOptions::default()
        };
        let order = Order {
            key: &key,
            machine: &machine,
            turn: Some(turn),
        };
        match dispatch(store, board, config, order, &options, &mut parcels) {
            Ok(outcome) => done.results.push((key, Ok(outcome))),
            Err(error) if has_changed(&error) => {}
            // The database may be busy. The item is still in the queue.
            Err(error) if error.is::<StoreError>() => return Err(error),
            Err(error) => {
                store.fail_queued_start(turn.id, &format!("{error:#}"))?;
                done.results.push((key, Err(error)));
            }
        }
    }
}

/// An item whose turn it is, with the Machine that gets it.
struct Next<'a> {
    key: String,
    queued: QueuedStart,
    machine: String,
    turn: Turn<'a>,
}

/// The first item in the queue that can be dispatched now, unless it was `tried` at that Machine
/// already. Each one that was dispatched takes up room, and others may have changed something
/// since.
fn next<'a>(
    store: &Store,
    board: &Board,
    config: &Config,
    rules: &'a MachineRules,
    tried: &[(i64, String)],
) -> Result<Option<Next<'a>>, StoreError> {
    let here = store.hub()?.map(|hub| hub.name);
    for (key, queued) in store.chosen_queue(board.id, rules)? {
        let machine = match queued.choice {
            Some(_) => queued
                .next_machine()
                .filter(|next| here.as_deref() != Some(next)),
            None => queued.machine(),
        };
        let is_new = |machine: &&str| {
            let mut tried = tried.iter();
            !tried.any(|(id, before)| *id == queued.id && before == machine)
        };
        let Some(machine) = machine.filter(is_new).map(str::to_string) else {
            continue;
        };
        let turn = Turn {
            id: queued.id,
            limit: config.wip_limits.in_progress_on(Some(&machine)),
            chosen_by: queued.choice.is_some().then_some(rules),
            rules,
        };
        if turn.chosen_by.is_some()
            || store.is_turn_to_dispatch(board.id, turn.id, turn.limit, rules)?
        {
            return Ok(Some(Next {
                key,
                queued,
                machine,
                turn,
            }));
        }
    }
    Ok(None)
}

/// Whether an item was not dispatched because it has just changed: it has left the queue, has to
/// wait again, or cannot get to its Machine any more, which [`give_up_unreachable`] finds.
fn has_changed(error: &anyhow::Error) -> bool {
    let refusal = matches!(
        error.downcast_ref(),
        Some(
            Refusal::OpenDependencies { .. }
                | Refusal::StartOutsideReady { .. }
                | Refusal::StartArchived { .. }
                | Refusal::AssignedToMachine { .. }
                | Refusal::AssignedButNotShared { .. }
                | Refusal::StartAway { .. }
        )
    );
    let store = matches!(
        error.downcast_ref(),
        Some(
            StoreError::LeftStartQueue(_)
                | StoreError::Dispatched { .. }
                | StoreError::ItemNotFound(_)
                | StoreError::BoardNotShared(_)
                | StoreError::MachineNotRegistered { .. }
        )
    );
    refusal || store || error.is::<NotItsTurn>()
}

/// Leave the items to the human that no Machine can get any more, however long they wait: theirs
/// was revoked, has left the board or does not take them any more, or the board is not shared any
/// more. One that the queue chooses for waits for another Machine then, unless it is too hard for
/// all that are left.
fn give_up_unreachable(
    store: &mut Store,
    board: &Board,
    config: &Config,
    done: &mut Dispatched,
) -> anyhow::Result<()> {
    let mut queue = machine_choice::start_queue(store, board, config)?;
    queue.retain(|(_, queued)| queued.may_start_elsewhere());
    if queue.is_empty() {
        return Ok(());
    }
    let link = match store.shared_board(board.id)? {
        Some(_) => store.hub()?,
        None => None,
    };
    for (key, queued) in queue {
        let Some(item) = store.get_item(board.id, &key)? else {
            continue;
        };
        let why = match queued.machine() {
            Some(name) => why_not_there(store, board, config, link.as_ref(), &item, name)?,
            None => why_nowhere(store, board, config, link.as_ref(), &item)?,
        };
        if let Some((why, error)) = why
            && store.fail_queued_start(queued.id, &why.to_string())?
        {
            done.results.push((key, Err(error)));
        }
    }
    Ok(())
}

/// Leave the items of the Start Queue that wait for another Machine, because the Hub does not
/// share the board any more, and say so as when the board is not shared with them. Returns
/// whether any item left the queue.
pub(in crate::service) fn give_up_not_shared(
    store: &mut Store,
    board: &Board,
    config: &Config,
) -> Result<bool, StoreError> {
    let mut left = false;
    for (key, queued) in machine_choice::start_queue(store, board, config)? {
        let Some(name) = queued.machine() else {
            continue;
        };
        if store.get_item(board.id, &key)?.is_none() {
            continue;
        }
        let why = Message::new(event_note::NOT_SHARED, [name.to_string()]);
        if store.fail_queued_start(queued.id, &why.to_string())? {
            left = true;
        }
    }
    Ok(left)
}

/// Why the `item` can never get to its Machine called `name`: for its history, and as an error.
fn why_not_there(
    store: &Store,
    board: &Board,
    config: &Config,
    link: Option<&HubLink>,
    item: &Item,
    name: &str,
) -> Result<Option<(Message, anyhow::Error)>, StoreError> {
    let (key, machine) = (item.key.clone(), name.to_string());
    let says = |why| Message::new(why, [name.to_string()]);
    let Some(link) = link else {
        let error = Refusal::AssignedButNotShared { key, machine };
        return Ok(Some((says(event_note::NOT_SHARED), error.into())));
    };
    if let Err(error) = guard_registered(link, name) {
        return Ok(Some((says(event_note::NOT_REGISTERED), error.into())));
    }
    if !store.has_joined(board.id, name)? {
        let error = not_joined(board, name, vec![key]);
        return Ok(Some((says(event_note::HAS_LEFT), error)));
    }
    let refused = guard_start_on(config, item, name).err();
    Ok(refused.map(|refusal| (refusal.note(), refusal.into())))
}

/// The same for an `item` that the queue chooses for. If no Machine gets anything new at the
/// moment, that is so for the whole queue, which waits until the human wants it to go on.
fn why_nowhere(
    store: &Store,
    board: &Board,
    config: &Config,
    link: Option<&HubLink>,
    item: &Item,
) -> Result<Option<(Message, anyhow::Error)>, StoreError> {
    let Some(link) = link else {
        return Ok(None);
    };
    let why = machine_choice::why_none(store, board, config, link, item)?;
    let too_hard = why.filter(|why| matches!(why, Refusal::TooHardForAll { .. }));
    Ok(too_hard.map(|refusal| (refusal.note(), refusal.into())))
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::Status;
    use crate::service::moves::tests::new_item;
    use crate::store::{NewQueuedStart, connect_to_sample_hub};

    /// S-1 waits for `air` in the queue. Another process has found out in the meantime that it
    /// can never get there.
    #[test]
    fn whoever_has_queued_an_item_hears_that_it_was_given_up() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None);
        let board = board.expect("board");
        connect_to_sample_hub(&mut store);
        store.share_board(board.id, "b_1").expect("share");
        let mut new = new_item("work");
        new.machine = Some("air".to_string());
        let key = store.create_item(board.id, &new, None).expect("item").key;
        store
            .move_item(board.id, &key, Status::Ready)
            .expect("ready");
        let request = NewQueuedStart {
            agent: "claude",
            agent_args: None,
            limit: None,
        };
        let queued = store.queue_starts(board.id, std::slice::from_ref(&key), request);
        let queued = queued.expect("queue");
        let why = "air has left the board";
        assert!(store.fail_queued_start(queued[0].1.id, why).expect("fail"));

        let done = dispatch_queued(&mut store, &board, &Config::default(), &queued);
        let results = done.expect("dispatch").results;
        let [(failed, Err(error))] = &results[..] else {
            panic!("{results:?}");
        };
        assert_eq!((failed, error.to_string().as_str()), (&key, why));
        // As a text that the board can translate.
        let GivenUp(known) = error.downcast_ref().expect("given up");
        let read = Message::new(event_note::HAS_LEFT, ["air".to_string()]);
        assert_eq!(*known, read);
    }

    /// Another process has dispatched S-3 and S-1 before this one could. S-9 and S-4 were in the
    /// queue already.
    #[test]
    fn the_results_come_in_the_order_in_which_the_items_were_asked_for() {
        let mut results = ["S-9", "S-2", "S-4", "S-1", "S-3"].map(|key| (key.to_string(), ()));
        in_order(&mut results, &["S-3", "S-2", "S-1"]);
        let keys = results.map(|(key, ())| key);
        assert_eq!(keys, ["S-3", "S-2", "S-1", "S-9", "S-4"]);
    }
}
