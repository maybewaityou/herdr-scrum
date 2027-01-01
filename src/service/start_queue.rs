//! The Start Queue: Ready items whose agent is started once that is possible (ADR 0004).
//!
//! A human puts them there ([`queue_starts`]). Those whose turn it is at once are started
//! by the process that queued them ([`start_claimed`]). The others wait in the database
//! until [`advance`] finds that their dependencies are Done and [merged](unmerged), and that
//! In Progress has room, see [`queue`](super::queue). A tab then starts the agent, by
//! `item start-queued` ([`run_turn`]).
//!
//! Those that are assigned to another Machine wait for room over there. They are never
//! claimed, but dispatched, see [`queued`]. The queue may also be the one that chooses the
//! Machine, see [`machine_choice`]: then it is either.
//!
//! Nothing is tried twice. An item whose agent does not start leaves the queue, and the
//! human hears why.

use std::collections::HashSet;
use std::io::Write;
use std::path::Path;

use super::PreparationStep;
use super::assign::guard_start_on;
use super::auto_review::tab::{self, Alive};
use super::auto_review::{Notice, Progress};
use super::dispatch::queued;
use super::live_connection;
use super::machine_choice::{self, machine_rules};
use super::notify::{Undelivered, announce};
use super::queue::{self, is_awaited, is_gone};
use super::received;
use super::refusal::{Refusal, is_cancelled_start};
use super::sessions::has_ended;
use super::start::{
    StartOptions, StartOutcome, StartUpdate, create_side_tab, default_agent_kind, item_label,
    start_each, start_queued,
};
use super::unmerged;
use super::wip_limits::limit_here;
use crate::config::{self, Config, WorkspaceMode};
use crate::domain::{Board, Item, QueuedStart};
use crate::herdr::Herdr;
use crate::store::{NewQueuedStart, NewStarts, StartAt, Store, StoreError};

/// Name of the lock that shows that some process starts the agent of an entry.
fn lock_name(id: i64) -> String {
    format!("start-{id}")
}

/// Whether the process that starts the agent of an entry exists.
pub(super) fn is_starting(store: &Store, id: i64) -> bool {
    Alive::is_held(store, &lock_name(id))
}

/// The agent that a human wants for the items they queue.
#[derive(Debug, Clone)]
pub struct QueuedAgent {
    pub kind: String,
    /// Instead of those in the settings.
    pub args: Option<Vec<String>>,
}

impl QueuedAgent {
    /// The agent `kind`, or the one that the settings name now.
    pub fn from_config(config: &Config, kind: Option<String>) -> Self {
        Self {
            kind: default_agent_kind(config, kind),
            args: None,
        }
    }
}

/// What a human says about the Machines of the items that they queue.
#[derive(Debug, Clone, Copy, Default)]
pub enum QueueFor<'a> {
    /// Nothing. Each goes where it is assigned to. The others start on this computer, or the queue
    /// chooses for them if the settings say so, for all or for those that are too hard for this
    /// computer.
    #[default]
    Usual,
    /// All are assigned to this one, which may be this computer.
    Machine(&'a str),
    /// The queue is to choose for all of them, also for those that are assigned.
    Any,
}

impl<'a> QueueFor<'a> {
    pub(super) fn start_at(
        self,
        store: &Store,
        board: &Board,
        config: &Config,
    ) -> Result<StartAt<'a>, StoreError> {
        Ok(match self {
            Self::Usual if machine_choice::is_usual(store, board, config)? => {
                StartAt::AssignedOrChosen
            }
            Self::Usual => StartAt::Assigned,
            Self::Machine(name) => StartAt::Machine(name),
            Self::Any => StartAt::Chosen,
        })
    }
}

/// Ready items that can start, as `item list --ready` lists them: every dependency is Done
/// or Cancelled, and they are neither in the Start Queue nor on their way to another
/// Machine. With `machine` `None`, those assigned to another Machine are left out as well.
pub fn ready_to_start(
    store: &Store,
    board: &Board,
    config: &Config,
    machine: Option<&str>,
) -> Result<Vec<Item>, StoreError> {
    let queue: HashSet<i64> = machine_choice::chosen_queue(store, board, config)?
        .into_iter()
        .map(|(_, queued)| queued.item_id)
        .collect();
    let dispatches = store.open_dispatches(board.id)?;
    let hub = store.hub()?;
    let is_here = |name: &String| hub.as_ref().is_some_and(|hub| hub.is_this(name));
    let items = store.list_ready_items(board.id)?;
    Ok(items
        .into_iter()
        .filter(|item| {
            if queue.contains(&item.id) || dispatches.contains_key(&item.id) {
                return false;
            }
            machine.is_some() || item.machine.as_ref().is_none_or(is_here)
        })
        .collect())
}

/// Put Ready items into the Start Queue, in the order of the `keys`: all of them, or none
/// if one may not be started at all. The error is [`NotStartable`](super::NotStartable)
/// then, with every such item.
///
/// Those that [are starting](QueuedStart::is_starting) do not have to wait. The caller has
/// to go on with [`start_claimed`], and with [`dispatch_queued`](queued::dispatch_queued) for those
/// that [may start elsewhere](QueuedStart::may_start_elsewhere).
pub fn queue_starts(
    store: &mut Store,
    board: &Board,
    config: &Config,
    keys: &[String],
    queue_for: QueueFor<'_>,
    agent: &QueuedAgent,
) -> anyhow::Result<Vec<(Item, QueuedStart)>> {
    let at = queue_for.start_at(store, board, config)?;
    queued::guard_queueable(store, board, config, keys, at)?;
    queued::look_for_unmerged(store, board, config, keys, at)?;
    let rules = machine_rules(store, board, config)?;
    let request = request(store, config, agent)?;
    Ok(store.queue_starts_at(board.id, keys, at, &rules, request)?)
}

/// What [`queue_starts`] would do at the moment, without doing it. Those that would be
/// dispatched at once are starting as well.
pub fn preview_starts(
    store: &mut Store,
    board: &Board,
    config: &Config,
    keys: &[String],
    queue_for: QueueFor<'_>,
    agent: &QueuedAgent,
) -> anyhow::Result<Vec<(Item, QueuedStart)>> {
    let at = queue_for.start_at(store, board, config)?;
    queued::guard_queueable(store, board, config, keys, at)?;
    queued::look_for_unmerged(store, board, config, keys, at)?;
    let rules = machine_rules(store, board, config)?;
    let request = request(store, config, agent)?;
    let mut items = store.preview_starts_at(board.id, keys, at, &rules, request)?;
    queued::preview(store, board, config, &mut items)?;
    Ok(items)
}

/// Like [`queue_starts`], but items that are in the queue already stay there as they are,
/// and do not keep the others out. Only what was `queued` goes to [`start_claimed`].
///
/// As in a preview, the items that can be dispatched at once are starting. The caller has to go
/// on with [`dispatch_queued`](queued::dispatch_queued).
pub fn queue_new_starts(
    store: &mut Store,
    board: &Board,
    config: &Config,
    keys: &[String],
    agent: &QueuedAgent,
) -> anyhow::Result<NewStarts> {
    let at = guard_new(store, board, config, keys)?;
    let rules = machine_rules(store, board, config)?;
    let request = request(store, config, agent)?;
    let mut starts = store.queue_new_starts(board.id, keys, at, &rules, request)?;
    queued::preview(store, board, config, &mut starts.queued)?;
    Ok(starts)
}

/// What [`queue_new_starts`] would do at the moment, without doing it.
pub fn preview_new_starts(
    store: &mut Store,
    board: &Board,
    config: &Config,
    keys: &[String],
    agent: &QueuedAgent,
) -> anyhow::Result<NewStarts> {
    let at = guard_new(store, board, config, keys)?;
    let rules = machine_rules(store, board, config)?;
    let request = request(store, config, agent)?;
    let mut starts = store.preview_new_starts(board.id, keys, at, &rules, request)?;
    queued::preview(store, board, config, &mut starts.queued)?;
    Ok(starts)
}

/// The queue waits while as many items are In Progress on this computer as may be here.
fn request<'a>(
    store: &Store,
    config: &Config,
    agent: &'a QueuedAgent,
) -> Result<NewQueuedStart<'a>, StoreError> {
    Ok(NewQueuedStart {
        agent: &agent.kind,
        agent_args: agent.args.as_deref(),
        limit: limit_here(store, config)?,
    })
}

/// Returns where they are to start.
fn guard_new(
    store: &mut Store,
    board: &Board,
    config: &Config,
    keys: &[String],
) -> anyhow::Result<StartAt<'static>> {
    let mut new = Vec::with_capacity(keys.len());
    for key in keys {
        let item = store.get_item(board.id, key)?;
        let queued = item.map(|item| store.queued_start(&item)).transpose()?;
        if queued.flatten().is_none() {
            new.push(key.clone());
        }
    }
    let at = QueueFor::Usual.start_at(store, board, config)?;
    queued::guard_queueable(store, board, config, &new, at)?;
    queued::look_for_unmerged(store, board, config, &new, at)?;
    Ok(at)
}

/// Start the agents of those `items` on this computer whose turn it is, which this process has
/// just queued, all at the same time. `report` works as with [`start_items`](super::start_items).
pub fn start_claimed(
    board: &Board,
    config: &Config,
    items: &[(Item, QueuedStart)],
    report: impl FnMut(&str, StartUpdate),
) {
    let turns: Vec<(&str, &(Item, QueuedStart))> = items
        .iter()
        .filter(|(_, queued)| queued.is_starting() && queued.destination.is_none())
        .map(|turn| (turn.0.key.as_str(), turn))
        .collect();
    let start = |store: &mut Store,
                 (item, queued): &(Item, QueuedStart),
                 report: &mut dyn FnMut(PreparationStep)| {
        let _alive = Alive::hold_in_turn(store, &lock_name(queued.id))?
            .ok_or_else(|| StoreError::BeingStarted(item.key.clone()))?;
        take_turn(store, board, config, item, queued, report)
    };
    start_each(&turns, start, report);
}

/// Have the next items started, if it is their turn.
pub(super) fn advance(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
) -> Progress {
    let mut progress = Progress::default();
    if let Err(error) = try_advance(store, herdr, board, config, &mut progress) {
        let warning = super::warnings::start_queue_failed(&format!("{error:#}"));
        progress.warnings.push(warning);
    }
    progress
}

fn try_advance(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    progress: &mut Progress,
) -> anyhow::Result<()> {
    // Of a joined board, only what was dispatched to this computer is in the queue. That does
    // not wait for anything, see `received`.
    if store.joined_board(board.id)?.is_some() {
        return Ok(());
    }
    // Neither room nor a Herdr session of this computer holds up those.
    let elsewhere = queued::advance(store, board, config, None);
    if !elsewhere.notices.is_empty() {
        live_connection::wake(store);
    }
    progress.append(elsewhere);

    for (_, queued) in store.start_queue(board.id)? {
        end_interrupted(store, board, &queued)?;
    }
    give_up_here(store, board, config)?;
    let limit = limit_here(store, config)?;
    let here = store.hub()?.map(|hub| hub.name);
    let rules = machine_rules(store, board, config)?;
    // Places for items that another Herdr session is about to start.
    let mut reserved = 0;
    // As late as possible: dispatching may have taken minutes.
    unmerged::look(store, board, config, Vec::new())?;
    for (key, queued) in store.chosen_queue(board.id, &rules)? {
        let is_elsewhere = match queued.choice {
            Some(_) => queued.next_machine() != here.as_deref(),
            None => queued.destination.is_some(),
        };
        if queued.awaits_work() && !queued.has_open_dependencies() {
            // It gets its place in a moment. The queue has kept that for one that it chooses for.
            reserved += u32::from(queued.holds_place_here(here.as_deref()));
            continue;
        }
        if is_elsewhere || queued.is_starting() || queued.has_open_dependencies() {
            continue;
        }
        if !store.has_room(board.id, limit, reserved)? {
            return Ok(());
        }
        let socket = queued.herdr_socket.as_str();
        // Nobody else starts what was queued in a session that is gone.
        if Path::new(socket) != config::socket_path() && !has_ended(herdr, socket) {
            let is_due = || store.start_is_due(queued.id);
            reserved += u32::from(is_awaited(queued.due_at.as_deref(), is_due)?);
            continue;
        }
        let Some(item) = store.get_item(board.id, &key)? else {
            continue;
        };
        let is_claimed = match queued.choice {
            Some(_) => store.claim_chosen(board.id, queued.id, &rules)?,
            None => store.claim_start(board.id, queued.id, limit, reserved)?,
        };
        if !is_claimed {
            continue;
        }
        progress
            .notices
            .extend(launch(store, herdr, board, config, &item, &queued)?);
    }
    Ok(())
}

/// Leave the items to the human that wait for room on this computer, although its settings say by
/// now that it does not take them. One whose agent is being started goes on, and one that the
/// queue chooses for waits for another Machine, also if that is only because it is too hard by now.
fn give_up_here(store: &mut Store, board: &Board, config: &Config) -> anyhow::Result<()> {
    // Without a connection to the Hub it has no name, so nothing is set for it.
    let Some(here) = store.hub()?.map(|hub| hub.name) else {
        return Ok(());
    };
    for (key, queued) in machine_choice::start_queue(store, board, config)? {
        let has_to_start_here = queued.destination.is_none() && queued.choice.is_none();
        if !has_to_start_here || queued.is_starting() {
            continue;
        }
        let Some(item) = store.get_item(board.id, &key)? else {
            continue;
        };
        if let Err(refusal) = guard_start_on(config, &item, &here) {
            store.fail_queued_start(queued.id, &refusal.note().to_string())?;
        }
    }
    Ok(())
}

/// Whether the process that was starting the agent of an entry is gone.
pub(super) fn is_interrupted(store: &Store, queued: &QueuedStart) -> bool {
    let lock = lock_name(queued.id);
    queued.is_starting() && is_gone(store, &lock, queued.starting_since.as_deref())
}

/// Leave an item to the human if the process that was starting its agent is gone.
pub(super) fn end_interrupted(
    store: &mut Store,
    board: &Board,
    queued: &QueuedStart,
) -> anyhow::Result<()> {
    end_interrupted_with(store, board, queued, QueuedStart::INTERRUPTED)
}

/// The same, with `note` as the reason that the Main Machine hears, if the item was dispatched to
/// this computer.
pub(super) fn end_interrupted_with(
    store: &mut Store,
    board: &Board,
    queued: &QueuedStart,
    note: &str,
) -> anyhow::Result<()> {
    if !is_interrupted(store, queued) {
        return Ok(());
    }
    // It may have ended just now, and well: the entry is over then.
    let queue = store.start_queue(board.id)?;
    let is_open = |(_, now): &(String, QueuedStart)| now.id == queued.id && now.is_starting();
    if queue.iter().any(is_open) {
        Alive::forget(store, &lock_name(queued.id));
        store.fail_queued_start(queued.id, note)?;
    }
    Ok(())
}

/// Open a tab that starts the agent of an item which this process has claimed.
fn launch(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    item: &Item,
    queued: &QueuedStart,
) -> anyhow::Result<Option<Notice>> {
    let repo = match repository(board) {
        Ok(repo) => repo,
        // Waiting does not help.
        Err(refusal) => {
            store.fail_queued_start(queued.id, &refusal.to_string())?;
            return Ok(None);
        }
    };
    let key = item.key.clone();
    let mode = config.workspace_mode_for(&board.slug);
    Ok(Some(
        match open_tab(store, herdr, board, item, mode, queued, repo) {
            Ok(tab) => Notice::Starting { key, tab },
            Err(error) => {
                store.clear_queued_start_tab(queued.id)?;
                store.release_start(queued.id)?;
                let (what, reason) = ("starts it", format!("{error:#}"));
                Notice::Waiting { key, what, reason }
            }
        },
    ))
}

pub(super) fn repository(board: &Board) -> Result<&Path, Refusal> {
    let repo = board.repo_root.as_deref().ok_or(Refusal::NoRepository {
        board: board.slug.clone(),
    })?;
    let path = Path::new(repo);
    if !path.is_dir() {
        let repo = repo.to_string();
        return Err(Refusal::RepositoryGone { repo });
    }
    Ok(path)
}

/// Have a new tab start the agent of an item that this process has claimed. `configured` is the
/// mode of the board. Returns the tab.
pub(super) fn open_tab(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    item: &Item,
    configured: WorkspaceMode,
    queued: &QueuedStart,
    repo: &Path,
) -> anyhow::Result<String> {
    let label = format!("{} · start", item_label(item));
    let target = create_side_tab(store, herdr, board, item, configured, repo, &label)?;
    store.set_queued_start_tab(queued.id, &target.workspace_id, target.tab_id.as_deref())?;
    let id = queued.id.to_string();
    tab::run(
        herdr,
        board,
        &target,
        &["item", "start-queued", &item.key, "--id", &id],
    )?;
    Ok(target.tab_id.unwrap_or(target.pane_id))
}

/// Start the agent of an item whose turn it is: `item start-queued`, which a tab was
/// opened for.
pub fn run_turn(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    id: i64,
    out: &mut dyn Write,
) -> anyhow::Result<()> {
    // To the end: once it is released, the next sync closes this tab.
    let alive = Alive::hold_in_turn(store, &lock_name(id))?
        .ok_or_else(|| StoreError::BeingStarted(key.to_string()))?;
    let item = store
        .get_item(board.id, key)?
        .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
    let queued = store.queued_start(&item)?;
    let queued = queued.filter(|queued| queued.id == id && queued.is_starting());
    if config.settings_unreadable
        && let Some(queued) = &queued
    {
        store.release_start(queued.id)?;
        let _ = writeln!(
            out,
            "{key} is not started: config.toml cannot be read; it stays in the Start Queue and \
             starts once the file is corrected"
        );
        return Ok(());
    }
    let dispatch = received::current(store, &item)?;
    // What goes wrong is in the history; the transcript is for whoever watches.
    match queued {
        Some(queued) => {
            let _ = writeln!(out, "\nstarting {} for {key}…", queued.agent);
            let mut report = |step| {
                let _ = writeln!(out, "{key}: {step}");
            };
            let started = match &dispatch {
                Some(it) => {
                    received::take_turn(store, board, config, &item, &queued, it, &mut report)
                }
                None => take_turn(store, board, config, &item, &queued, &mut report),
            };
            match started {
                Ok(started) => {
                    let _ = writeln!(out, "{} works on {key}", started.agent_name);
                    if let Some(earlier_work) = &started.earlier_work {
                        let _ = writeln!(out, "{earlier_work}");
                    }
                    let left_open = started.left_open.messages();
                    for warning in started.warning.into_iter().chain(left_open) {
                        let _ = writeln!(out, "warning: {warning}");
                    }
                }
                Err(error) => {
                    let said = match error.downcast_ref::<crate::domain::Waiting>() {
                        Some(waiting) => waiting.command_text(key),
                        None => format!("{error:#}"),
                    };
                    let _ = writeln!(out, "{key} was not started: {said}");
                }
            }
        }
        None => {
            let _ = writeln!(out, "{key} is not to be started any more");
        }
    }
    if store.is_received(item.id)? {
        // The background job closes this tab, and has the news for the Main Machine.
        drop(alive);
        received::is_done(store);
        return Ok(());
    }
    let next = queue::advance(store, &Herdr::new(), board, config);
    for notice in &next.notices {
        let _ = writeln!(out, "{}", notice.command_text());
    }
    let undelivered = announce(store, board, config, Undelivered::Drop);
    for warning in next.warnings.iter().chain(&undelivered) {
        let _ = writeln!(out, "warning: {warning}");
    }
    Ok(())
}

/// Start the agent of an item that this process has claimed. If that fails, the item
/// leaves the queue. The caller holds the lock of the entry.
fn take_turn(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
    queued: &QueuedStart,
    report: &mut dyn FnMut(PreparationStep),
) -> anyhow::Result<StartOutcome> {
    let options = StartOptions::from_config(config, board, Some(queued.agent.clone()));
    let started = options.and_then(|mut options| {
        if let Some(args) = &queued.agent_args {
            options.agent_args = args.clone().into();
        }
        start_queued(store, board, item, queued.id, &options, report)
    });
    let error = match started {
        Ok(started) => return Ok(started),
        Err(error) => error,
    };
    if is_cancelled_start(&error) {
        return Err(error);
    }
    if let Some(Refusal::OpenDependencies { .. }) = error.downcast_ref() {
        // One was added or reopened just now. The item waits for it like for the others.
        store.release_start(queued.id)?;
    } else {
        store.fail_queued_start(queued.id, &format!("{error:#}"))?;
    }
    Err(error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::dispatch::{NewDispatch, StartPayload};
    use crate::domain::{MachineRule, MachineRules, Status};
    use crate::service::moves::tests::new_item;
    use crate::store::{NewQueuedStart, StartAt, connect_to_sample_hub};
    use crate::test_dispatch::TestDispatch;
    use crate::test_fake::write_fake;

    /// The work of S-1 is done at `air`, which goes away while its last progress is on its way.
    /// S-3 fills the only place here and finishes; S-2 waits in the queue behind S-1 for that
    /// place. S-1 goes before S-2 and keeps it, although its work has not arrived yet.
    #[test]
    fn the_place_of_handed_over_work_is_kept_while_its_last_work_is_on_its_way() {
        let mut store = Store::open_in_memory().expect("store");
        connect_to_sample_hub(&mut store);
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        store.share_board(board.id, "b_1").expect("share");
        let herdr_dir = tempfile::tempdir().expect("dir");
        let herdr_bin = herdr_dir.path().join("herdr");
        write_fake(
            &herdr_bin,
            "#!/bin/sh\necho '{\"result\":{\"workspaces\":[]}}'\n",
        );
        crate::config::TEST_HERDR_BIN.set(herdr_bin.to_string_lossy().into_owned());

        let start_item = |store: &mut Store, title: &str| {
            let item = store
                .create_item(board.id, &new_item(title), None)
                .expect("item");
            store
                .move_item(board.id, &item.key, Status::Ready)
                .expect("ready")
        };
        let s1 = start_item(&mut store, "one");
        let start: StartPayload = serde_json::from_value(
            TestDispatch {
                key: s1.key.clone(),
                ..TestDispatch::default()
            }
            .start(),
        )
        .expect("start");
        let dispatch = store
            .in_one_transaction(|handling| {
                let dispatch = handling.dispatch(NewDispatch {
                    board_id: board.id,
                    machine: "air",
                    start: &start,
                    file: None,
                    replaces: None,
                    turn: None,
                })?;
                handling.record_dispatch(&dispatch, &start)?;
                Ok(dispatch)
            })
            .expect("dispatch");
        store
            .in_one_transaction(|handling| handling.agent_has_started(&dispatch, "air-dev"))
            .expect("started");
        let taken = store
            .send_away("m_air", false, &[], "claude")
            .expect("away");
        assert_eq!(taken.len(), 1, "S-1 is handed over");
        let handed_over = store.get_item(board.id, &s1.key).unwrap().unwrap();
        let queued = store.queued_start(&handed_over).unwrap().unwrap();
        assert!(queued.awaits_work(), "it waits for air's last work");

        // The only place is taken here, so S-2 waits for room.
        let busy = start_item(&mut store, "busy");
        store
            .move_item(board.id, &busy.key, Status::InProgress)
            .expect("in progress");
        let s2 = start_item(&mut store, "next");
        let rules = MachineRules {
            machines: vec![MachineRule {
                name: "mini".to_string(),
                rank: 1,
                limit: Some(1),
                max_difficulty: None,
            }],
            ..MachineRules::default()
        };
        let request = NewQueuedStart {
            agent: "claude",
            agent_args: None,
            limit: Some(1),
        };
        store
            .queue_starts_at(
                board.id,
                std::slice::from_ref(&s2.key),
                StartAt::Assigned,
                &rules,
                request,
            )
            .expect("queue");
        let queued_s2 = store.queued_start(&s2).unwrap().unwrap();
        assert!(!queued_s2.is_starting(), "S-2 waits for room");

        // The place becomes free, but S-1's place is still to come.
        store
            .move_item(board.id, &busy.key, Status::Review)
            .expect("review");
        let config: Config = toml::from_str("[wip_limits]\nin_progress = 1\n").expect("config");
        let herdr = Herdr::new();
        let _ = advance(&mut store, &herdr, &board, &config);

        let queued_s2 = store
            .queued_start(&s2)
            .unwrap()
            .expect("still in the queue");
        assert!(
            queued_s2.is_open() && !queued_s2.is_starting(),
            "S-1 goes first, so S-2 is still waiting"
        );
    }
}
