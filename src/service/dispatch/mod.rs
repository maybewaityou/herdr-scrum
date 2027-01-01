//! Dispatching: the Main Machine of a board gives an item to another Machine, which starts an
//! agent on it (ADR 0005).
//!
//! Whoever starts items first asks where ([`plan_starts`]). [`dispatch_planned`] then gives those
//! away that belong to another Machine, and [`queued`] does so with those that wait in the Start
//! Queue, once their turn comes. What comes after that is up to the step that every Machine does
//! at least once a minute, see [`starting`]: an item stays Ready until the other Machine has said
//! that its agent is at work.

use std::collections::HashMap;
use std::fs;
use std::panic::resume_unwind;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, bail, ensure};
use jiff::Timestamp;
use serde::Serialize;

use super::assign::{guard_not_away, guard_start_on};
use super::bundle::{self, Packed};
use super::earlier_work::EarlierWork;
use super::finalize::{local_branch, own_command, rev_parse, shell_word};
use super::hub::{self, SOON, connection};
use super::live_connection;
use super::machine_choice;
use super::messages::{Exchange, Files};
use super::refusal::{NotStartable, Refusal};
use super::rework;
use super::start::{
    clear_stale_link, default_agent_kind, guard_start_anywhere, is_git_worktree, join_warnings,
    load_items, worktree_branch,
};
use super::start_queue::QueueFor;
use super::unmerged;
use super::warnings as own_warnings;
use super::watch;
use super::worktree::{base_branch_for_start, local_branch_to_follow, recorded_base_in_use};
use crate::config::Config;
use crate::domain::dispatch::{
    Base, Continue, DispatchedItem, NewDispatch, START_WITH_CONTINUE, StartPayload,
};
use crate::domain::{
    Board, Difficulty, HubLink, Item, MESSAGE_FORMAT, MachineRules, Message, Presence,
};
use crate::herdr::Herdr;
use crate::hub::{LARGEST_FILE, ListedBoard};
use crate::store::{StartAt, Store, StoreError};

pub(super) mod queued;
pub(super) mod starting;

/// How long a command waits until the Hub has what it has dispatched. The Background Timer
/// goes on with the rest.
const SENDING_LIMIT: Duration = Duration::from_secs(120);

/// How long to wait before looking again whether the packing is done.
const PACKING: Duration = Duration::from_millis(50);

/// Items that are about to be started, each with the other Machine where that is to happen.
#[derive(Debug, Clone, Default)]
pub struct StartPlan {
    items: Vec<(Item, Option<String>)>,
}

impl StartPlan {
    /// Those that are started on this computer. If they were asked for `on` this one, the
    /// caller has to assign them to it first.
    pub fn here(&self) -> Vec<Item> {
        let here = self.items.iter().filter(|(_, machine)| machine.is_none());
        here.map(|(item, _)| item.clone()).collect()
    }

    /// The others by their Machines, in the order in which these come first.
    pub fn elsewhere(&self) -> Vec<(&str, Vec<Item>)> {
        let mut machines: Vec<(&str, Vec<Item>)> = Vec::new();
        for (item, machine) in &self.items {
            let Some(machine) = machine.as_deref() else {
                continue;
            };
            match machines.iter_mut().find(|(name, _)| *name == machine) {
                Some((_, items)) => items.push(item.clone()),
                None => machines.push((machine, vec![item.clone()])),
            }
        }
        machines
    }

    /// The keys of all of them, in the order in which they were asked for, each with the other
    /// Machine on which it is to be started.
    pub fn places(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        let items = self.items.iter();
        items.map(|(item, machine)| (item.key.as_str(), machine.as_deref()))
    }
}

/// The first of the items whose agent may start on another Machine once it is queued: its key, and
/// the name of the Machine, unless the queue chooses that.
pub fn first_elsewhere(
    store: &Store,
    board: &Board,
    config: &Config,
    keys: &[String],
    queue_for: QueueFor<'_>,
) -> Result<Option<(String, Option<String>)>, StoreError> {
    let at = queue_for.start_at(store, board, config)?;
    let places = Places::in_the_queue(store, board, config, at)?;
    for key in keys {
        let Some(item) = store.get_item(board.id, key)? else {
            continue;
        };
        match places.of(&item) {
            Place::There(machine) => return Ok(Some((item.key, Some(machine)))),
            Place::Chosen => return Ok(Some((item.key, None))),
            Place::Here => {}
        }
    }
    Ok(None)
}

/// Find out where each of the items is to be started: `on` the Machine with this name, or else
/// where it is assigned to. All of them may start, or none; the error is [`NotStartable`] then,
/// with every item that may not.
///
/// This does not ask the Hub. [`dispatch_planned`] does.
pub fn plan_starts(
    store: &Store,
    board: &Board,
    config: &Config,
    keys: &[String],
    on: Option<&str>,
    force: bool,
) -> anyhow::Result<StartPlan> {
    let places = Places {
        at: on.map_or(StartAt::Assigned, StartAt::Machine),
        link: store.hub()?,
        max_difficulty_here: None,
    };
    plan_with(store, board, config, keys, &places, force, |_| Ok(()))
}

/// Where one item is to be started.
enum Place {
    Here,
    /// At the other Machine with this name.
    There(String),
    /// Where the Start Queue chooses.
    Chosen,
}

/// Where items are to be started, and what that depends on.
struct Places<'a> {
    at: StartAt<'a>,
    link: Option<HubLink>,
    /// The queue chooses for harder items without a Machine. `None` as well for a start without the
    /// queue, which is refused then.
    max_difficulty_here: Option<Difficulty>,
}

impl<'a> Places<'a> {
    /// For items that wait in the Start Queue until they start `at` that place.
    fn in_the_queue(
        store: &Store,
        board: &Board,
        config: &Config,
        at: StartAt<'a>,
    ) -> Result<Self, StoreError> {
        Ok(Self {
            at,
            link: store.hub()?,
            max_difficulty_here: machine_choice::max_difficulty_here(store, board, config)?,
        })
    }

    fn of(&self, item: &Item) -> Place {
        let machine = match self.at {
            StartAt::Assigned | StartAt::AssignedOrChosen => item.machine.as_deref(),
            StartAt::Machine(name) => Some(name),
            StartAt::Chosen => None,
        };
        let is_this = |name: &str| self.link.as_ref().is_some_and(|link| link.is_this(name));
        let is_taken_here = || {
            item.assumed_difficulty()
                .is_within(self.max_difficulty_here)
        };
        match machine {
            Some(name) if is_this(name) => Place::Here,
            Some(name) => Place::There(name.to_string()),
            None if matches!(self.at, StartAt::Assigned) && is_taken_here() => Place::Here,
            None => Place::Chosen,
        }
    }
}

/// The same for whoever has an `also` that an item has to pass. Those that the queue chooses for
/// count as started here.
fn plan_with(
    store: &Store,
    board: &Board,
    config: &Config,
    keys: &[String],
    places: &Places<'_>,
    force: bool,
    also: impl Fn(&Item) -> anyhow::Result<()>,
) -> anyhow::Result<StartPlan> {
    let link = places.link.as_ref();
    if let StartAt::Machine(name) = places.at {
        guard_known(link, name)?;
    }
    let items = load_items(store, board, keys, |item| {
        match places.of(item) {
            Place::There(machine) => {
                guard_elsewhere(store, board, config, link, item, &machine, force)?;
            }
            Place::Here => {
                guard_start_anywhere(store, board, item, force)?;
                if let Some(link) = link {
                    guard_start_on(config, item, &link.name)?;
                }
            }
            Place::Chosen => guard_start_anywhere(store, board, item, force)?,
        }
        also(item)
    })?;
    let items = items.into_iter().map(|mut item| {
        let machine = match places.of(&item) {
            Place::There(machine) => Some(machine),
            Place::Here | Place::Chosen => None,
        };
        if let StartAt::Machine(name) = places.at
            && machine.is_none()
        {
            // The caller assigns it before it starts.
            item.machine = Some(name.to_string());
        }
        (item, machine)
    });
    Ok(StartPlan {
        items: items.collect(),
    })
}

/// Refuse the name of a Machine that a human has given and that nobody knows here.
fn guard_known(link: Option<&HubLink>, name: &str) -> anyhow::Result<()> {
    Ok(guard_registered(guard_connected(link)?, name)?)
}

fn guard_connected(link: Option<&HubLink>) -> anyhow::Result<&HubLink> {
    link.context(
        "this computer is not connected to a hub, so it knows no other machine; \
         `herdr-scrum hub connect CODE` connects it",
    )
}

fn guard_registered(link: &HubLink, machine: &str) -> Result<(), StoreError> {
    if link.machine(machine).is_some() {
        return Ok(());
    }
    let registered = link.machines.iter().map(|machine| machine.name.clone());
    Err(StoreError::MachineNotRegistered {
        name: machine.to_string(),
        registered: registered.collect(),
    })
}

/// What this computer knows by itself that keeps an item from being dispatched.
fn guard_elsewhere(
    store: &Store,
    board: &Board,
    config: &Config,
    link: Option<&HubLink>,
    item: &Item,
    machine: &str,
    force: bool,
) -> anyhow::Result<()> {
    guard_start_anywhere(store, board, item, force)?;
    let key = item.key.clone();
    let Some(link) = link else {
        let machine = machine.to_string();
        return Err(Refusal::AssignedToMachine { key, machine }.into());
    };
    if store.shared_board(board.id)?.is_none() {
        return Err(if item.machine.as_deref() == Some(machine) {
            let machine = machine.to_string();
            Refusal::AssignedButNotShared { key, machine }.into()
        } else {
            StoreError::BoardNotShared(key).into()
        });
    }
    guard_registered(link, machine)?;
    guard_start_on(config, item, machine)?;
    Ok(guard_not_away(link, &item.key, machine)?)
}

/// Refuse items for a Machine that is known to be Offline, without asking the Hub. For a dry run,
/// which changes nothing.
fn guard_presence(store: &Store, plan: &StartPlan) -> anyhow::Result<()> {
    let Some(link) = store.hub()? else {
        return Ok(());
    };
    // Somebody may have used the connection code of a new one just now.
    let is_known =
        |machine: &str| link.presence(machine, Timestamp::now()) != Presence::NeverConnected;
    let known = plan
        .elsewhere()
        .into_iter()
        .filter(|(machine, _)| is_known(machine));
    not_startable(known.filter_map(|(machine, items)| absent(&link, machine, &items)))
}

/// Ask the Hub whether the Machines can take their items now: each has to be online and to
/// have joined the board. Nothing is started otherwise.
fn guard_machines(store: &mut Store, board: &Board, plan: &StartPlan) -> anyhow::Result<()> {
    let elsewhere = plan.elsewhere();
    if elsewhere.is_empty() {
        return Ok(());
    }
    let names: Vec<&str> = elsewhere.iter().map(|(machine, _)| *machine).collect();
    let context = || format!("ask the hub about {}", names.join(", "));
    let (link, on_hub) = ask_hub(store, board).with_context(context)?;
    not_startable(elsewhere.into_iter().filter_map(|(name, items)| {
        if let Some(problem) = absent(&link, name, &items) {
            return Some(problem);
        }
        let machine = link.machine(name)?;
        let has_joined = on_hub.as_ref().is_some_and(|board| board.has(&machine.id));
        (!has_joined).then(|| not_joined(board, name, keys_of(&items)))
    }))
}

fn not_joined(board: &Board, machine: &str, keys: Vec<String>) -> anyhow::Error {
    Refusal::MachineNotJoined {
        keys,
        machine: machine.to_string(),
        board: board.slug.clone(),
    }
    .into()
}

/// What the Hub says now about the Machines, which is recorded, and about the `board` if that is
/// shared.
fn ask_hub(store: &mut Store, board: &Board) -> anyhow::Result<(HubLink, Option<ListedBoard>)> {
    let (credentials, link) = connection(store)?;
    let hub = hub::hub(&credentials);
    let link = HubLink {
        machines: hub::refresh(store, &link, &hub)?,
        listed_at: Some(Timestamp::now()),
        ..link
    };
    let Some(shared) = store.shared_board(board.id)? else {
        return Ok((link, None));
    };
    // Looking for the board here may have taken longer than one request to the Hub may. The
    // list starts with a time of its own.
    let on_hub = hub
        .within(hub::limit())
        .boards()?
        .into_iter()
        .find(|listed| listed.id == shared.hub_id);
    if let Some(on_hub) = &on_hub {
        store.keep_machines(&on_hub.id, &on_hub.machine_ids)?;
    }
    Ok((link, on_hub))
}

fn keys_of(items: &[Item]) -> Vec<String> {
    items.iter().map(|item| item.key.clone()).collect()
}

/// Why nobody would pick up the items at this Machine.
fn absent(link: &HubLink, name: &str, items: &[Item]) -> Option<anyhow::Error> {
    let (keys, machine) = (keys_of(items), name.to_string());
    match link.presence(name, Timestamp::now()) {
        Presence::Offline(lasted) => Some(
            Refusal::MachineOffline {
                keys,
                machine,
                lasted,
            }
            .into(),
        ),
        Presence::NeverConnected => Some(Refusal::MachineNeverConnected { keys, machine }.into()),
        Presence::NotRegistered => guard_registered(link, name).err().map(Into::into),
        Presence::Here | Presence::Online | Presence::Unknown => None,
    }
}

fn not_startable(problems: impl Iterator<Item = anyhow::Error>) -> anyhow::Result<()> {
    let problems: Vec<_> = problems.collect();
    if problems.is_empty() {
        return Ok(());
    }
    Err(NotStartable(problems).into())
}

/// How items are to be worked on at another Machine. Everything else is as the settings of this
/// computer say, except for the arguments of the agent: those are up to the other one.
#[derive(Debug, Clone, Default)]
pub struct DispatchOptions {
    /// The kind of the agent; `None` for the one that the settings name.
    pub agent: Option<String>,
    /// Start even while the item's dependencies are unfinished.
    pub force: bool,
    /// Only say what would be done.
    pub dry_run: bool,
}

/// An item that was given to another Machine, or would be.
#[derive(Debug, Clone, Serialize)]
pub struct DispatchOutcome {
    pub key: String,
    pub machine: String,
    /// The number of the Dispatch. `None` in a dry run.
    pub dispatch: Option<String>,
    pub agent: String,
    /// The branch that the agent works on over there.
    pub branch: String,
    pub base_branch: String,
    pub base_commit: String,
    pub setup: Option<String>,
    pub dry_run: bool,
    /// What goes along, if somebody has worked on the item before.
    pub earlier_work: Option<Message>,
    /// Non-fatal notice, for example that work on this computer stays here.
    pub warning: Option<Message>,
}

/// What has become of items that were to be dispatched.
#[derive(Debug, Default)]
pub struct Dispatched {
    /// Of each item by its key, in the order in which they were asked for.
    pub results: Vec<(String, anyhow::Result<DispatchOutcome>)>,
    /// What the human should know about all of them.
    pub warnings: Vec<Message>,
}

/// Give the items of the `plan` that belong to another Machine to it, and have that sent. The
/// others are up to the caller.
///
/// An error means that nothing was dispatched, for example because a Machine is Offline. After
/// that, what goes wrong with one item does not stop the others.
pub fn dispatch_planned(
    store: &mut Store,
    board: &Board,
    config: &Config,
    plan: &StartPlan,
    options: &DispatchOptions,
) -> anyhow::Result<Dispatched> {
    let elsewhere = plan.elsewhere();
    if elsewhere.is_empty() {
        return Ok(Dispatched::default());
    }
    if options.dry_run {
        guard_presence(store, plan)?;
    } else {
        guard_machines(store, board, plan)?;
    }
    let mut results = HashMap::new();
    for (machine, items) in elsewhere {
        let done = dispatch_items(store, board, config, machine, &items, options);
        results.extend(items.into_iter().map(|item| item.key).zip(done));
    }
    let warnings = if !options.dry_run && results.values().any(Result::is_ok) {
        send_dispatched(store, config)
    } else {
        Vec::new()
    };
    let keys = plan.places().map(|(key, _)| key.to_string());
    let results = keys.filter_map(|key| {
        let result = results.remove(&key)?;
        Some((key, result))
    });
    Ok(Dispatched {
        results: results.collect(),
        warnings,
    })
}

/// An item that is to be given to another Machine.
#[derive(Debug, Clone, Copy)]
struct Order<'a> {
    key: &'a str,
    machine: &'a str,
    /// `None` if a human wants it there now, whatever is at work over there.
    turn: Option<Turn<'a>>,
}

/// The entry of the Start Queue that an item is dispatched for.
#[derive(Debug, Clone, Copy)]
struct Turn<'a> {
    id: i64,
    /// How many items may be In Progress at the Machine.
    limit: Option<u32>,
    /// If the queue has chosen the Machine, what it did that by.
    chosen_by: Option<&'a MachineRules>,
    /// What the queue needs to know to count places, also those kept for items that wait for
    /// their last work.
    rules: &'a MachineRules,
}

/// The item has to wait again, or somebody else was faster.
#[derive(Debug, thiserror::Error)]
#[error("it is not the turn of {0} any more")]
struct NotItsTurn(String);

/// Give the items to the other Machine called `machine`, one after the other. The results are in
/// the same order.
///
/// Each is one transaction: when this process is interrupted, an item is either dispatched,
/// and every step goes on with that, or as it was before.
fn dispatch_items(
    store: &mut Store,
    board: &Board,
    config: &Config,
    machine: &str,
    items: &[Item],
    options: &DispatchOptions,
) -> Vec<anyhow::Result<DispatchOutcome>> {
    let mut parcels = Parcels::default();
    let results = items.iter().map(|item| {
        let order = Order {
            key: &item.key,
            machine,
            turn: None,
        };
        dispatch(store, board, config, order, options, &mut parcels)
    });
    results.collect()
}

/// What has to go to the Machines, so that a batch packs it only once for each.
#[derive(Default)]
struct Parcels<'a, 'hub> {
    /// By the Machine, and by the Base Branch with the commit that it was at. Before the next
    /// item, somebody may have merged what that depends on.
    packed: HashMap<(String, Base), Packed>,
    /// If this is part of a step: it goes on while something is packed.
    exchange: Option<&'a mut Exchange<'hub>>,
}

impl Parcels<'_, '_> {
    /// What `machine` lacks of the `base`, or of what has been added to that branch since.
    fn get(
        &mut self,
        store: &mut Store,
        board: &Board,
        repo: &Path,
        base: &Base,
        machine: &str,
    ) -> anyhow::Result<Packed> {
        let parcel = (machine.to_string(), base.clone());
        if let Some(packed) = self.packed.get(&parcel) {
            return Ok(packed.clone());
        }
        let exchange = self.exchange.as_deref_mut();
        let packed = pack_missing(store, exchange, board, repo, &base.branch, machine)?;
        self.packed.insert(parcel, packed.clone());
        Ok(packed)
    }
}

/// Pack what `machine` lacks of `branch`.
fn pack_missing(
    store: &mut Store,
    exchange: Option<&mut Exchange<'_>>,
    board: &Board,
    repo: &Path,
    branch: &str,
    machine: &str,
) -> anyhow::Result<Packed> {
    pack_meanwhile(store, exchange, board, machine, |files, theirs| {
        pack(files, repo, branch, theirs, machine)
    })
}

/// Have `pack` write what `machine` lacks, which gets the commits that are there. That can take a
/// while in a large repository, and nothing else in the step that the `exchange` belongs to may
/// wait for that long.
pub(super) fn pack_meanwhile<T: Send>(
    store: &mut Store,
    exchange: Option<&mut Exchange<'_>>,
    board: &Board,
    machine: &str,
    pack: impl FnOnce(&Files, &[String]) -> anyhow::Result<T> + Send,
) -> anyhow::Result<T> {
    let link = store.hub()?;
    let theirs = commits_there(store, board, link.as_ref(), machine)?;
    let files = Files::of(store)?;
    let pack = || pack(&files, &theirs);
    let Some(exchange) = exchange else {
        return pack();
    };
    thread::scope(|scope| {
        let packing = scope.spawn(pack);
        while !packing.is_finished() {
            exchange.keep_up(store);
            thread::sleep(PACKING);
        }
        packing.join().unwrap_or_else(|panic| resume_unwind(panic))
    })
}

/// What an item is dispatched with.
struct Parcel {
    base: Base,
    continues: Option<Continue>,
    /// The SHA-256 of the Bundle, unless the Machine has the commits already.
    file: Option<String>,
}

/// Pack the Earlier Work on an item for `machine`, and all that it lacks of what this builds on.
fn pack_earlier_work(
    store: &mut Store,
    exchange: Option<&mut Exchange<'_>>,
    board: &Board,
    item: &Item,
    earlier_work: &EarlierWork,
    base: Base,
    machine: &str,
) -> anyhow::Result<Parcel> {
    let (repo, key) = (repository(board, item)?, item.key.as_str());
    let here = store.hub()?.map(|link| link.name).unwrap_or_default();
    let base = earlier_work.base(repo, base)?;
    let (packed, continues) = pack_meanwhile(store, exchange, board, machine, |files, theirs| {
        let (continues, reference) = earlier_work.hand_over(repo, key, &here)?;
        let too_large = |size, limit| {
            format!(
                "the earlier work on {key} and the commits of {} that {machine} lacks are \
                     {size} MB, and the hub takes {limit} MB at most; update the clone over there \
                     and run `herdr-scrum boards join` in it again, or start {key} here",
                base.branch
            )
        };
        let packed = keep_bundle(files, too_large, |path| {
            bundle::pack_reference(repo, &reference, theirs, path)
        })?;
        // Two processes may dispatch it at once.
        ensure!(
            packed.commit == continues.newest(),
            "the work on it has just changed"
        );
        Ok((packed, continues))
    })?;
    Ok(Parcel {
        base,
        continues: Some(continues),
        file: packed.sha256,
    })
}

/// Give an item to another Machine. The caller has it sent.
fn dispatch(
    store: &mut Store,
    board: &Board,
    config: &Config,
    order: Order<'_>,
    options: &DispatchOptions,
    parcels: &mut Parcels<'_, '_>,
) -> anyhow::Result<DispatchOutcome> {
    try_dispatch(store, board, config, order, options, parcels).map_err(|error| {
        // Those say everything themselves.
        if error.is::<Refusal>() || error.is::<StoreError>() || error.is::<NotItsTurn>() {
            error
        } else {
            error.context(format!("dispatch {} to {}", order.key, order.machine))
        }
    })
}

fn try_dispatch(
    store: &mut Store,
    board: &Board,
    config: &Config,
    order: Order<'_>,
    options: &DispatchOptions,
    parcels: &mut Parcels<'_, '_>,
) -> anyhow::Result<DispatchOutcome> {
    let Order { key, machine, turn } = order;
    let link = store.hub()?;
    // As they are now: the first items of a batch may have taken a while.
    let item = |store: &Store| -> anyhow::Result<Item> {
        let item = store.get_item(board.id, key)?;
        let item = item.ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        guard_elsewhere(
            store,
            board,
            config,
            link.as_ref(),
            &item,
            machine,
            options.force,
        )?;
        Ok(item)
    };
    let before = item(store)?;
    let repo = repository(board, &before)?;
    let branch = worktree_branch(board, &before);
    let configured = config.base_branch_for(&board.slug);
    let base = base_for_dispatch(repo, &board.slug, &before, &branch, configured.as_deref())?;
    let earlier_work = EarlierWork::find(store, board, &before, repo, &base.commit)?;
    let parcel = match &earlier_work {
        _ if options.dry_run => Parcel {
            base: match &earlier_work {
                Some(earlier_work) => earlier_work.base(repo, base)?,
                None => base,
            },
            continues: None,
            file: None,
        },
        Some(earlier_work) => {
            let exchange = parcels.exchange.as_deref_mut();
            pack_earlier_work(store, exchange, board, &before, earlier_work, base, machine)?
        }
        None => {
            let packed = parcels.get(store, board, repo, &base, machine)?;
            Parcel {
                base: Base {
                    commit: packed.commit,
                    ..base
                },
                continues: None,
                file: packed.sha256,
            }
        }
    };

    let mut item = item(store)?;
    // Nothing in the Start Queue gets this far without the work.
    let is_by_hand = turn.is_none() && config.finalize_for(&board.slug).agent.is_none();
    let reminder = if is_by_hand {
        unmerged::reminder(store, board, &item, repo, &parcel.base.branch)?
    } else {
        None
    };
    let mut outcome = DispatchOutcome {
        key: item.key.clone(),
        machine: machine.to_string(),
        dispatch: None,
        agent: default_agent_kind(config, options.agent.clone()),
        base_commit: parcel.base.commit.clone(),
        setup: config.setup_for(&board.slug).command,
        dry_run: options.dry_run,
        earlier_work: earlier_work.as_ref().map(|work| work.message(key)),
        warning: join_warnings([
            reminder,
            earlier_work.as_ref().and_then(|work| {
                let other = work.other()?;
                Some(own_warnings::other_work_stays_here(key, other))
            }),
        ]),
        branch,
        base_branch: parcel.base.branch.clone(),
    };
    if options.dry_run {
        return Ok(outcome);
    }

    let mode = config.workspace_mode_for(&board.slug).for_item(&item);
    let (unlinked, left_open) = clear_stale_link(store, &Herdr::new(), board, &item, mode)?;
    item = unlinked;
    let left_open = left_open.messages();
    let warnings: Vec<Message> = outcome
        .warning
        .take()
        .into_iter()
        .chain(left_open)
        .collect();
    outcome.warning = own_warnings::combine(warnings);

    let file = parcel.file.clone();
    let start = start_payload(store, board, config, &item, parcel, &outcome.agent)?;
    let new = NewDispatch {
        board_id: board.id,
        machine,
        start: &start,
        file: file.as_deref(),
        replaces: None,
        turn: turn.map(|turn| turn.id),
    };
    let dispatched = store.in_one_transaction(|handling| {
        let is_turn = match turn {
            Some(turn) => match turn.chosen_by {
                Some(rules) => handling.is_chosen(board.id, turn.id, machine, rules)?,
                None => handling.is_turn_to_dispatch(board.id, turn.id, turn.limit, turn.rules)?,
            },
            None => true,
        };
        if !is_turn {
            return Ok(None);
        }
        let dispatched = handling.dispatch(new)?;
        handling.record_dispatch(&dispatched, &start)?;
        Ok(Some(dispatched))
    })?;
    let dispatched = dispatched.ok_or_else(|| NotItsTurn(key.to_string()))?;
    outcome.dispatch = Some(dispatched.id);
    Ok(outcome)
}

/// The Base Branch that another Machine follows for an item: a local branch of this repository,
/// and where it is. A remote-tracking branch or a tag cannot move along with what the other
/// Machine merges.
pub(super) fn base_for_dispatch(
    repo: &Path,
    board_slug: &str,
    item: &Item,
    branch: &str,
    configured: Option<&str>,
) -> anyhow::Result<Base> {
    let base = base_branch_for_start(repo, item, branch, configured)?;
    let Some(local) = local_branch(repo, &base) else {
        if let Some(recorded) = recorded_base_in_use(repo, item, branch)
            && recorded == base.as_str()
            && let Some(to) = local_branch_to_follow(repo, configured, branch)
        {
            let key = item.key.clone();
            let keep = format!(
                "{} --board {} item edit {} --base-branch {}",
                own_command(),
                board_slug,
                key,
                shell_word(&to)
            );
            return Err(Refusal::RecordedBaseNotLocalToFollow {
                key,
                base,
                branch: branch.to_string(),
                repo: repo.display().to_string(),
                local: to,
                keep,
            }
            .into());
        }
        let repo = repo.display().to_string();
        return Err(Refusal::BaseBranchNotLocalToFollow { base, repo }.into());
    };
    // The local branch itself, also if a tag or a remote-tracking branch has the same name.
    let reference = format!("refs/heads/{local}");
    let commit =
        rev_parse(repo, &reference).with_context(|| format!("look up the branch {local}"))?;
    Ok(Base {
        branch: local,
        commit,
    })
}

/// The repository from which another Machine gets the commits.
pub(super) fn repository<'a>(board: &'a Board, item: &Item) -> Result<&'a Path, Refusal> {
    let repo = board.repo_root.as_deref().ok_or(Refusal::NoRepository {
        board: board.slug.clone(),
    })?;
    let path = Path::new(repo);
    let repo = repo.to_string();
    if !path.is_dir() {
        return Err(Refusal::RepositoryGone { repo });
    }
    if !is_git_worktree(path) {
        let key = item.key.clone();
        return Err(Refusal::NeedsWorktree { key, repo });
    }
    Ok(path)
}

/// The commits that a Machine has of the board, as far as it has said so.
pub(super) fn commits_there(
    store: &Store,
    board: &Board,
    link: Option<&HubLink>,
    machine: &str,
) -> Result<Vec<String>, StoreError> {
    let shared = store.shared_board(board.id)?;
    let machine = link.and_then(|link| link.machine(machine));
    match shared.zip(machine) {
        Some((shared, machine)) => store.commits_of_machine(&shared.hub_id, &machine.id),
        None => Ok(Vec::new()),
    }
}

/// Write what `machine` lacks of `branch` to a file next to the database, unless it has all of
/// it. `theirs` are the commits that it has.
pub(super) fn pack(
    files: &Files,
    repo: &Path,
    branch: &str,
    theirs: &[String],
    machine: &str,
) -> anyhow::Result<Packed> {
    let too_large = |size, limit| {
        format!(
            "the commits of {branch} that {machine} lacks are {size} MB, and the hub takes \
             {limit} MB at most; update the clone over there and run `herdr-scrum boards join` in \
             it again"
        )
    };
    keep_bundle(files, too_large, |path| {
        bundle::pack(repo, branch, theirs, path)
    })
}

/// The same with what `machine` lacks of the branch `base`. Returns where that is as well.
pub(super) fn pack_with_base(
    files: &Files,
    repo: &Path,
    (branch, base): (&str, &str),
    theirs: &[String],
    machine: &str,
) -> anyhow::Result<(Packed, String)> {
    let too_large = |size, limit| {
        format!(
            "the commits of {branch} and {base} that {machine} lacks are {size} MB, and the hub \
             takes {limit} MB at most; update the clone over there and run `herdr-scrum boards \
             join` in it again"
        )
    };
    let mut base_commit = String::new();
    let packed = keep_bundle(files, too_large, |path| {
        let (packed, commit) = bundle::pack_with_base(repo, branch, base, theirs, path)?;
        base_commit = commit;
        Ok(packed)
    })?;
    Ok((packed, base_commit))
}

/// Keep the Bundle that `pack` writes, unless the Hub would not take it. `too_large` says so, with
/// its size and the limit in megabytes.
fn keep_bundle(
    files: &Files,
    too_large: impl Fn(u64, u64) -> String,
    pack: impl FnOnce(&Path) -> anyhow::Result<Packed>,
) -> anyhow::Result<Packed> {
    let (packed, _) = files.keep(|path| {
        let packed = pack(path)?;
        if packed.sha256.is_some() {
            let size = fs::metadata(path).context("look at the bundle")?.len();
            let megabytes = |bytes: u64| bytes.div_ceil(1024 * 1024);
            let limit = LARGEST_FILE as u64;
            if size > limit {
                bail!(too_large(megabytes(size), megabytes(limit)));
            }
        }
        let sha256 = packed.sha256.clone();
        Ok((packed, sha256))
    })?;
    Ok(packed)
}

/// All that the other Machine has to know, with the settings of this computer for the board.
fn start_payload(
    store: &Store,
    board: &Board,
    config: &Config,
    item: &Item,
    parcel: Parcel,
    agent: &str,
) -> Result<StartPayload, StoreError> {
    let done = config.dod_for(&board.slug);
    let language = config.agent_language();
    let mut description = item.description.clone();
    // The agent that goes on with the work has to know what is wrong with it, and the message has no
    // other place for that. The same goes for one that begins anew, if nothing of the work is left.
    let reworks = rework::brief_section(&store.reworks(item.id)?, None, false, &language);
    if !reworks.is_empty() {
        let own = description.map(|own| format!("{}\n\n", own.trim_end()));
        description = Some(format!("{}{}", own.unwrap_or_default(), reworks.trim_end()));
    }
    Ok(StartPayload {
        format: match parcel.continues {
            Some(_) => START_WITH_CONTINUE,
            None => MESSAGE_FORMAT,
        },
        key: item.key.clone(),
        item: DispatchedItem {
            title: item.title.clone(),
            kind: item.kind,
            points: item.points,
            priority: item.priority,
            labels: item.labels.clone(),
            description,
            acceptance: item.acceptance.clone(),
        },
        branch: worktree_branch(board, item),
        base: parcel.base,
        continues: parcel.continues,
        agent: agent.to_string(),
        language: language.label().to_string(),
        setup: config.setup_for(&board.slug).command,
        definition_of_done: done.items.clone(),
        check_timeout_secs: done.timeout().as_secs(),
    })
}

/// Have what was just dispatched sent to the Hub: by the Live Connection if that runs, or else
/// by this process. Returns what the human should know about it. Nothing gets lost in any case,
/// because every later step tries again.
fn send_dispatched(store: &mut Store, config: &Config) -> Vec<Message> {
    let runs_live = store.path().is_some_and(live_connection::runs);
    let mut warnings = Vec::new();
    if runs_live {
        live_connection::wake(store);
    } else if let Err(error) = send_now(store, config) {
        warnings.push(own_warnings::hub_not_have_dispatch(&format!("{error:#}")));
    }
    if !somebody_listens(store) {
        warnings.push(own_warnings::no_listener_for_answer());
    }
    warnings
}

/// Whether anything on this computer goes on with what is dispatched once this process is gone.
pub(super) fn somebody_listens(store: &Store) -> bool {
    store.path().is_some_and(live_connection::runs) || watch::has_run_lately(store)
}

/// A large file takes several steps.
fn send_now(store: &mut Store, config: &Config) -> anyhow::Result<()> {
    let until = Instant::now() + SENDING_LIMIT;
    loop {
        let next = hub::check_in(store, config)?;
        let is_sending = store
            .starting_dispatches()?
            .iter()
            .any(|starting| starting.sent_at.is_none());
        if !is_sending || next.is_none_or(|next| next > SOON) || Instant::now() >= until {
            return Ok(());
        }
        // Another process may be in the middle of its step.
        std::thread::sleep(next.unwrap_or_default());
    }
}
