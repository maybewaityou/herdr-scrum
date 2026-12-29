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

use anyhow::{Context, bail};
use jiff::Timestamp;
use serde::Serialize;

use super::assign::guard_start_on;
use super::bundle::{self, Packed};
use super::finalize::{branch_is_merged, rev_parse};
use super::hub::{self, SOON, connection};
use super::live_connection;
use super::messages::{Exchange, Files};
use super::refusal::{NotStartable, Refusal};
use super::start::{
    clear_stale_link, default_agent_kind, guard_start_anywhere, is_git_worktree, load_items,
    worktree_branch,
};
use super::start_queue::QueueFor;
use super::watch;
use super::worktree::{base_branch_for_start, local_branch_exists};
use crate::config::Config;
use crate::domain::dispatch::{Base, DispatchedItem, NewDispatch, StartPayload};
use crate::domain::{Board, HubLink, Item, MESSAGE_FORMAT, MachineRules, Presence};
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
    let link = store.hub()?;
    let at = queue_for.start_at(store, board, config)?;
    for key in keys {
        let Some(item) = store.get_item(board.id, key)? else {
            continue;
        };
        match place_of(at, link.as_ref(), &item) {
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
    let at = on.map_or(StartAt::Assigned, StartAt::Machine);
    plan_with(store, board, config, keys, at, force, |_| Ok(()))
}

/// Where one item is to be started.
enum Place {
    Here,
    /// At the other Machine with this name.
    There(String),
    /// Where the Start Queue chooses.
    Chosen,
}

fn place_of(at: StartAt<'_>, link: Option<&HubLink>, item: &Item) -> Place {
    let machine = match at {
        StartAt::Assigned | StartAt::AssignedOrChosen => item.machine.as_deref(),
        StartAt::Machine(name) => Some(name),
        StartAt::Chosen => None,
    };
    match machine {
        Some(name) if link.is_some_and(|link| link.is_this(name)) => Place::Here,
        Some(name) => Place::There(name.to_string()),
        None if matches!(at, StartAt::Assigned) => Place::Here,
        None => Place::Chosen,
    }
}

/// The same for whoever has an `also` that an item has to pass. Those that the queue chooses for
/// count as started here.
fn plan_with(
    store: &Store,
    board: &Board,
    config: &Config,
    keys: &[String],
    at: StartAt<'_>,
    force: bool,
    also: impl Fn(&Item) -> anyhow::Result<()>,
) -> anyhow::Result<StartPlan> {
    let link = store.hub()?;
    if let StartAt::Machine(name) = at {
        guard_known(link.as_ref(), name)?;
    }
    let place = |item: &Item| place_of(at, link.as_ref(), item);
    let items = load_items(store, board, keys, |item| {
        match place(item) {
            Place::There(machine) => {
                guard_elsewhere(store, board, config, link.as_ref(), item, &machine, force)?;
            }
            Place::Here => {
                guard_start_anywhere(store, board, item, force)?;
                if let Some(link) = &link {
                    guard_start_on(config, &item.key, &link.name)?;
                }
            }
            Place::Chosen => guard_start_anywhere(store, board, item, force)?,
        }
        also(item)
    })?;
    let items = items.into_iter().map(|mut item| {
        let machine = match place(&item) {
            Place::There(machine) => Some(machine),
            Place::Here | Place::Chosen => None,
        };
        if let StartAt::Machine(name) = at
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
    Ok(guard_start_on(config, &item.key, machine)?)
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
    let on_hub = hub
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
    /// Non-fatal notice, for example that work on this computer stays here.
    pub warning: Option<String>,
}

/// What has become of items that were to be dispatched.
#[derive(Debug, Default)]
pub struct Dispatched {
    /// Of each item by its key, in the order in which they were asked for.
    pub results: Vec<(String, anyhow::Result<DispatchOutcome>)>,
    /// What the human should know about all of them.
    pub warnings: Vec<String>,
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

/// Pack what `machine` lacks of `branch`. That can take a while in a large repository, and
/// nothing else in the step that the `exchange` belongs to may wait for that long.
fn pack_missing(
    store: &mut Store,
    exchange: Option<&mut Exchange<'_>>,
    board: &Board,
    repo: &Path,
    branch: &str,
    machine: &str,
) -> anyhow::Result<Packed> {
    let link = store.hub()?;
    let theirs = commits_there(store, board, link.as_ref(), machine)?;
    let files = Files::of(store)?;
    let pack = || pack(&files, repo, branch, &theirs, machine);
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
    let base_branch = base_branch_for_start(repo, &before, &branch, configured.as_deref())?;
    let commit = rev_parse(repo, &format!("refs/heads/{base_branch}"));
    let commit = commit.with_context(|| format!("look up the branch {base_branch}"))?;
    let packed = if options.dry_run {
        Packed {
            commit,
            sha256: None,
        }
    } else {
        let base = Base {
            branch: base_branch.clone(),
            commit,
        };
        parcels.get(store, board, repo, &base, machine)?
    };

    let mut item = item(store)?;
    let mut outcome = DispatchOutcome {
        key: item.key.clone(),
        machine: machine.to_string(),
        dispatch: None,
        agent: default_agent_kind(config, options.agent.clone()),
        base_commit: packed.commit.clone(),
        setup: config.setup_for(&board.slug).command,
        dry_run: options.dry_run,
        warning: work_here(repo, &branch, &base_branch, machine),
        branch,
        base_branch,
    };
    if options.dry_run {
        return Ok(outcome);
    }

    let mode = config.workspace_mode_for(&board.slug).for_item(&item);
    let (unlinked, left_open) = clear_stale_link(store, &Herdr::new(), board, &item, mode)?;
    item = unlinked;
    let left_open = left_open.messages();
    let left_open = left_open.iter().map(ToString::to_string);
    let warnings: Vec<String> = outcome
        .warning
        .take()
        .into_iter()
        .chain(left_open)
        .collect();
    outcome.warning = (!warnings.is_empty()).then(|| warnings.join("; "));

    let base = Base {
        branch: outcome.base_branch.clone(),
        commit: packed.commit,
    };
    let start = start_payload(board, config, &item, base, &outcome.agent);
    let new = NewDispatch {
        board_id: board.id,
        machine,
        start: &start,
        file: packed.sha256.as_deref(),
        replaces: None,
        turn: turn.map(|turn| turn.id),
    };
    let dispatched = store.in_one_transaction(|handling| {
        let is_turn = match turn {
            Some(turn) => match turn.chosen_by {
                Some(rules) => handling.is_chosen(board.id, turn.id, machine, rules)?,
                None => handling.is_turn_to_dispatch(board.id, turn.id, turn.limit)?,
            },
            None => true,
        };
        if !is_turn {
            return Ok(None);
        }
        let dispatched = handling.dispatch(new)?;
        handling.record_dispatch(&dispatched, &start.agent)?;
        Ok(Some(dispatched))
    })?;
    let dispatched = dispatched.ok_or_else(|| NotItsTurn(key.to_string()))?;
    outcome.dispatch = Some(dispatched.id);
    Ok(outcome)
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

/// What to say about commits that somebody has made for the item on this computer. The other
/// Machine only gets those of the Base Branch.
fn work_here(repo: &Path, branch: &str, base: &str, machine: &str) -> Option<String> {
    let is_left_behind =
        local_branch_exists(repo, branch) && !branch_is_merged(repo, branch, base).ok()?;
    is_left_behind.then(|| {
        format!(
            "{branch} has commits here that are not in {base}; the agent on {machine} begins \
             without them"
        )
    })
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
    let (packed, _) = files.keep(|path| {
        let packed = bundle::pack(repo, branch, theirs, path)?;
        if packed.sha256.is_some() {
            let size = fs::metadata(path).context("look at the bundle")?.len();
            let megabytes = |bytes: u64| bytes.div_ceil(1024 * 1024);
            if size > LARGEST_FILE as u64 {
                bail!(
                    "the commits of {branch} that {machine} lacks are {} MB, and the hub takes \
                     {} MB at most; update the clone over there and run `herdr-scrum boards \
                     join` in it again",
                    megabytes(size),
                    megabytes(LARGEST_FILE as u64),
                );
            }
        }
        let sha256 = packed.sha256.clone();
        Ok((packed, sha256))
    })?;
    Ok(packed)
}

/// All that the other Machine has to know, with the settings of this computer for the board.
fn start_payload(
    board: &Board,
    config: &Config,
    item: &Item,
    base: Base,
    agent: &str,
) -> StartPayload {
    let done = config.dod_for(&board.slug);
    StartPayload {
        format: MESSAGE_FORMAT,
        key: item.key.clone(),
        item: DispatchedItem {
            title: item.title.clone(),
            kind: item.kind,
            points: item.points,
            priority: item.priority,
            labels: item.labels.clone(),
            description: item.description.clone(),
            acceptance: item.acceptance.clone(),
        },
        branch: worktree_branch(board, item),
        base,
        agent: agent.to_string(),
        language: config.agent_language().label().to_string(),
        setup: config.setup_for(&board.slug).command,
        definition_of_done: done.items.clone(),
        check_timeout_secs: done.timeout().as_secs(),
    }
}

/// Have what was just dispatched sent to the Hub: by the Live Connection if that runs, or else
/// by this process. Returns what the human should know about it. Nothing gets lost in any case,
/// because every later step tries again.
fn send_dispatched(store: &mut Store, config: &Config) -> Vec<String> {
    let runs_live = store.path().is_some_and(live_connection::runs);
    let mut warnings = Vec::new();
    if runs_live {
        live_connection::wake(store);
    } else if let Err(error) = send_now(store, config) {
        warnings.push(format!(
            "the hub does not have it yet: {error:#}; the background timer tries again every \
             minute"
        ));
    }
    if !somebody_listens(store) {
        warnings.push(
            "nothing on this computer listens for the answer, so the item stays Ready until \
             `herdr-scrum watch install` has set that up"
                .to_string(),
        );
    }
    warnings
}

/// Whether anything on this computer goes on with what is dispatched once this process is gone.
fn somebody_listens(store: &Store) -> bool {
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
