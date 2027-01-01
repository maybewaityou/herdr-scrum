//! Starting a Developer Agent or a Reviewer on an item: the guards, its tab or worktree, and the
//! text of its brief.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;

use anyhow::{Context, anyhow};
use jiff::Timestamp;
use serde::Serialize;

use crate::config::{AgentLanguage, AgentRole, Config, SetupSettings, WorkspaceMode};
use crate::domain::{
    Acceptance, Assignment, Board, CheckRound, CheckState, Completion, Difficulty, DodCheckResult,
    DodItem, EventKind, FollowUp, Item, Message, Replaced, Rework, ReworkBy, Shortage, Status,
    event_note, replaced_since_start, reworks_since_acceptance, short_commit,
};
use crate::herdr::client::HerdrError;
use crate::herdr::{Agent, Herdr};
use crate::process;
use crate::store::{NewAgentLink, NewReview, NewRework, Store, StoreError, Tester};

use super::agent_tests::brief_rule;
use super::badges::{clear_item_badges, refresh_item_badges_in_mode, refresh_workspace_summary};
use super::board_pane::{close_tab, close_workspace};
use super::boot::{Boot, close_waiting, is_waiting};
use super::bundle::Destination;
use super::completion::{follow_up_section, report_instructions, review_section};
use super::dod::{PassedChecks, head};
use super::earlier_work::EarlierWork;
use super::finalize::{own_command, shell_word};
use super::finish_steps::{Finish, FinishSteps};
use super::herdr_runs::recognize_link;
use super::moves::guard_blockers;
use super::prepare::{PreparationStep, Prepared, prepare};
use super::quota;
use super::refusal::{NotStartable, Refusal};
use super::release::LeftOpen;
use super::replaced_texts;
use super::rework::{
    brief_section as rework_brief_section, failed_check, guard_rework, review_brief_section,
};
use super::steps::{Round, steps_instructions};
use super::unmerged;
use super::warnings as own_warnings;
use super::workspaces::{
    OPENING_LIMIT, OwnWorkspace, Place, ensure_shared_workspace, hold_workspaces, is_shared,
    own_workspace, repository_workspace, shared_workspace_label, worktree_of,
};
use super::worktree::{
    BranchCheckout, CREATION_LIMIT, OwnWorktree, base_branch_for_start, branch_checkout,
    commit_for_start, configured_or_current_branch, guard_worktree_place, hold_worktrees,
    item_worktree_path, local_branch_exists, mode_of_the_work, recreate_deleted_worktree,
    restore_missing_worktree, started_base_branch,
};

/// The native arguments of a Developer Agent. They can depend on the difficulty of its item, and
/// the same options are for several items.
#[derive(Debug, Clone, Default)]
pub struct DeveloperArgs(HashMap<Difficulty, Vec<String>>);

impl DeveloperArgs {
    fn new(args: impl Fn(Difficulty) -> Vec<String>) -> Self {
        Self(Difficulty::ALL.map(|it| (it, args(it))).into())
    }

    /// Those that `config` has for this kind of agent.
    fn from_config(config: &Config, kind: &str) -> Self {
        Self::new(|difficulty| config.agent_args_for(kind, AgentRole::Developer(difficulty)))
    }

    /// Whether it makes a difference how hard the item is.
    pub(super) fn depend_on_difficulty(&self) -> bool {
        let mut all = self.0.values();
        let first = all.next();
        all.any(|args| Some(args) != first)
    }

    fn for_item(&self, item: &Item) -> Vec<String> {
        let args = self.0.get(&item.assumed_difficulty());
        args.cloned().unwrap_or_default()
    }
}

/// What somebody has chosen for a start, whatever the settings say. It is the same for each item.
impl From<Vec<String>> for DeveloperArgs {
    fn from(chosen: Vec<String>) -> Self {
        Self::new(|_| chosen.clone())
    }
}

#[derive(Debug, Clone)]
pub struct StartOptions {
    pub agent_kind: String,
    /// Native arguments passed to the agent binary after `--`.
    pub agent_args: DeveloperArgs,
    pub dry_run: bool,
    /// That of the board. An item can differ from it, see [`WorkspaceMode::for_item`].
    pub workspace_mode: WorkspaceMode,
    /// Configured Base Branch for items without a recorded one; `None` means
    /// the main checkout's current branch.
    pub base_branch: Option<String>,
    /// Commit that a new worktree is cut from; `None` means the tip of the Base Branch,
    /// which is recorded by its name either way. An item whose branch exists goes on
    /// with that.
    pub from_commit: Option<String>,
    /// The Base Branch on the Main Machine that has dispatched the item to this computer. Here,
    /// a branch of this name may be older or missing: the agent merges what has come from there.
    pub hub_base: Option<String>,
    /// The Earlier Work that the Main Machine has sent with the item, once this computer has
    /// [taken it over](EarlierWork::take_over). `None` means whatever there is here.
    pub earlier_work: Option<EarlierWork>,
    /// How to prepare the worktree; the other modes do not use it.
    pub setup: SetupSettings,
    /// Custom task brief; `None` uses the built-in template in
    /// [`StartOptions::language`].
    pub prompt_template: Option<String>,
    /// Language for the brief and the agent's replies.
    pub language: AgentLanguage,
    /// How long the board waits for a command that the agent runs in the background.
    pub agent_test_max_mins: u64,
    /// Definition of Done entries briefed to the agent.
    pub dod: Vec<DodItem>,
    /// Whether a Finalizer merges what is accepted.
    pub finalizer: bool,
    /// Start even while the item's dependencies are unfinished.
    pub force: bool,
}

impl Default for StartOptions {
    fn default() -> Self {
        Self {
            agent_kind: "claude".to_string(),
            agent_args: DeveloperArgs::default(),
            dry_run: false,
            workspace_mode: WorkspaceMode::Shared,
            base_branch: None,
            from_commit: None,
            hub_base: None,
            earlier_work: None,
            setup: SetupSettings::default(),
            prompt_template: None,
            language: AgentLanguage::English,
            agent_test_max_mins: crate::config::DEFAULT_AGENT_TEST_MAX_MINS,
            dod: Vec::new(),
            finalizer: false,
            force: false,
        }
    }
}

impl StartOptions {
    /// How `config` wants agents started on `board`. Without an `agent_kind`
    /// it is the default one.
    pub fn from_config(
        config: &Config,
        board: &Board,
        agent_kind: Option<String>,
    ) -> anyhow::Result<Self> {
        let agent_kind = default_agent_kind(config, agent_kind);
        Ok(Self {
            agent_args: DeveloperArgs::from_config(config, &agent_kind),
            agent_kind,
            dry_run: false,
            workspace_mode: config.workspace_mode_for(&board.slug),
            base_branch: config.base_branch_for(&board.slug),
            from_commit: None,
            hub_base: None,
            earlier_work: None,
            setup: config.setup_for(&board.slug),
            prompt_template: config
                .start_prompt_template()
                .context("load start prompt template")?,
            language: config.agent_language(),
            agent_test_max_mins: config.agent_test_max_mins(),
            dod: config.dod_for(&board.slug).items.clone(),
            finalizer: config.finalize_for(&board.slug).agent.is_some(),
            force: false,
        })
    }
}

/// The kind of agent that somebody `chose`, or else the one that `config` names.
pub(super) fn default_agent_kind(config: &Config, chosen: Option<String>) -> String {
    chosen
        .or_else(|| config.default_agent_kind.clone())
        .unwrap_or_else(|| "claude".to_string())
}

#[derive(Debug, Clone, Serialize)]
pub struct StartOutcome {
    pub key: String,
    pub workspace_id: Option<String>,
    pub tab_id: Option<String>,
    pub pane_id: Option<String>,
    pub agent_name: String,
    pub workspace_label: String,
    pub tab_label: String,
    pub workspace_mode: String,
    /// Branch used in worktree mode; `None` in the other modes.
    pub branch: Option<String>,
    /// Branch the work starts from and is merged back into; `None` when there
    /// is nothing to merge.
    pub base_branch: Option<String>,
    /// Checkout path of the worktree, once known.
    pub worktree_path: Option<String>,
    /// Command that prepares the worktree before the agent starts, if any.
    pub setup: Option<String>,
    pub prompt: String,
    pub agent_args: Vec<String>,
    pub dry_run: bool,
    pub prompt_error: Option<String>,
    /// What the agent goes on with, if somebody has worked on the item before.
    pub earlier_work: Option<Message>,
    /// Non-fatal notice, for example a worktree start falling back to the
    /// default mode because the board is not a Git working tree.
    pub warning: Option<Message>,
    /// What an earlier agent of the item has in another Herdr session.
    #[serde(skip)]
    pub left_open: LeftOpen,
}

/// An agent may start here on an item that is Ready and, unless `force`, waits for
/// no other item.
pub(super) fn guard_start(
    store: &Store,
    board: &Board,
    item: &Item,
    force: bool,
) -> anyhow::Result<()> {
    guard_ready(item)?;
    guard_assignment(store, item)?;
    guard_free(store, board, item, force)
}

fn guard_ready(item: &Item) -> Result<(), Refusal> {
    let key = item.key.clone();
    if item.archived_at.is_some() {
        return Err(Refusal::StartArchived { key });
    }
    if item.status != Status::Ready {
        let status = item.column();
        return Err(Refusal::StartOutsideReady { key, status });
    }
    Ok(())
}

/// [`guard_start`] for an agent on whichever Machine: here if the item is to be assigned to
/// this one, or on another one.
pub(super) fn guard_start_anywhere(
    store: &Store,
    board: &Board,
    item: &Item,
    force: bool,
) -> anyhow::Result<()> {
    guard_ready(item)?;
    if let Some(open) = store.open_dispatch(item.id)? {
        let (key, machine) = (item.key.clone(), open.machine);
        return Err(StoreError::Dispatched { key, machine }.into());
    }
    guard_free(store, board, item, force)
}

/// Nobody is starting the item just now and, unless `force`, it waits for no other one.
fn guard_free(store: &Store, board: &Board, item: &Item, force: bool) -> anyhow::Result<()> {
    let key = item.key.clone();
    if store
        .queued_start(item)?
        .is_some_and(|queued| queued.is_starting())
    {
        return Err(StoreError::BeingStarted(key).into());
    }
    guard_blockers(store, board, &item.key, Status::InProgress, force)
}

/// No agent of this computer may work on an item that is assigned to another Machine.
/// Which one this is, only the connection to the Hub says.
pub(super) fn guard_assignment(store: &Store, item: &Item) -> anyhow::Result<()> {
    let Some(machine) = item.machine.clone() else {
        return Ok(());
    };
    if store.is_this_machine(&machine)? {
        return Ok(());
    }
    let key = item.key.clone();
    Err(Refusal::AssignedToMachine { key, machine }.into())
}

/// The same for an item in the Start Queue, whose `turn` it was when the start began.
fn guard_turn(store: &Store, board: &Board, item: &Item, turn: i64) -> anyhow::Result<()> {
    if !store.is_start_turn(item, turn)? {
        let key = item.key.clone();
        return Err(Refusal::StartCancelled { key }.into());
    }
    guard_blockers(store, board, &item.key, Status::InProgress, false)
}

/// Load the items for `keys`, provided that the `guard` lets all of them pass.
///
/// Checking them all before the first agent starts keeps one wrong key from
/// leaving half a batch running. The error is [`NotStartable`], with every item
/// that may not start.
pub(super) fn load_items(
    store: &Store,
    board: &Board,
    keys: &[String],
    guard: impl Fn(&Item) -> anyhow::Result<()>,
) -> anyhow::Result<Vec<Item>> {
    let mut items: Vec<Item> = Vec::with_capacity(keys.len());
    let mut problems = Vec::new();
    for (index, key) in keys.iter().enumerate() {
        if keys[..index].contains(key) {
            continue;
        }
        let Some(item) = store.get_item(board.id, key)? else {
            problems.push(StoreError::ItemNotFound(key.clone()).into());
            continue;
        };
        match guard(&item) {
            Ok(()) => items.push(item),
            Err(problem) => problems.push(problem),
        }
    }
    if problems.is_empty() {
        Ok(items)
    } else {
        Err(NotStartable(problems).into())
    }
}

/// What [`start_items`] has to say about one of its items.
pub enum StartUpdate {
    Preparing(PreparationStep),
    /// The last update for the item.
    Finished(anyhow::Result<Box<StartOutcome>>),
}

/// Start an agent on each item, all at the same time. One failure does not stop the
/// others.
pub fn start_items(
    board: &Board,
    items: &[Item],
    options: &StartOptions,
    report: impl FnMut(&str, StartUpdate),
) {
    let items: Vec<(&str, &Item)> = items.iter().map(|item| (&*item.key, item)).collect();
    let start = |store: &mut Store, item: &Item, report: &mut dyn FnMut(PreparationStep)| {
        start_item(store, board, item, options, report)
    };
    start_each(&items, start, report);
}

/// Run `start` for each of `items`, which come with their keys, all at the same time.
///
/// Starting prepares the worktree and waits for the agent to boot, so every
/// item gets its own thread and database connection. `report` runs on the
/// calling thread, in the order in which things happen.
pub(super) fn start_each<T: Copy + Send>(
    items: &[(&str, T)],
    start: impl Fn(&mut Store, T, &mut dyn FnMut(PreparationStep)) -> anyhow::Result<StartOutcome>
    + Sync,
    mut report: impl FnMut(&str, StartUpdate),
) {
    let (sender, results) = mpsc::channel();
    let start = &start;
    std::thread::scope(|scope| {
        for &(key, item) in items {
            let sender = sender.clone();
            scope.spawn(move || {
                let send = |update| {
                    let _ = sender.send((key, update));
                };
                let result =
                    Store::open_default()
                        .map_err(anyhow::Error::from)
                        .and_then(|mut store| {
                            start(&mut store, item, &mut |step| {
                                send(StartUpdate::Preparing(step));
                            })
                        });
                send(StartUpdate::Finished(result.map(Box::new)));
            });
        }
        drop(sender);
        for (key, update) in results {
            report(key, update);
        }
    });
}

/// Start an agent on `item`; `report` learns how the Preparation goes.
pub fn start_item(
    store: &mut Store,
    board: &Board,
    item: &Item,
    options: &StartOptions,
    report: &mut dyn FnMut(PreparationStep),
) -> anyhow::Result<StartOutcome> {
    launch(store, board, item, Occasion::ByHand, options, report)
}

/// Start an agent on an item in the Start Queue. Its `turn` is the entry there, which the
/// caller has claimed. What goes wrong is not in the history: the caller has to see to it
/// that the item leaves the queue.
pub(super) fn start_queued(
    store: &mut Store,
    board: &Board,
    item: &Item,
    turn: i64,
    options: &StartOptions,
    report: &mut dyn FnMut(PreparationStep),
) -> anyhow::Result<StartOutcome> {
    let occasion = Occasion::Turn(turn);
    launch(store, board, item, occasion, options, report)
}

/// Return an item in Review for Rework by a new agent. In `worktree` mode the
/// agent gets the checkout of the one before it.
pub(super) fn start_rework(
    store: &mut Store,
    board: &Board,
    item: &Item,
    rework: NewRework<'_>,
    options: &StartOptions,
    report: &mut dyn FnMut(PreparationStep),
) -> anyhow::Result<StartOutcome> {
    let occasion = Occasion::Rework(rework);
    launch(store, board, item, occasion, options, report)
}

/// Why an agent is launched.
#[derive(Clone, Copy)]
enum Occasion<'a> {
    /// Somebody starts a Ready item, and waits for the result.
    ByHand,
    /// It is the turn of a Ready item in the Start Queue.
    Turn(i64),
    /// An item in Review is returned.
    Rework(NewRework<'a>),
}

impl<'a> Occasion<'a> {
    fn rework(self) -> Option<NewRework<'a>> {
        match self {
            Self::Rework(rework) => Some(rework),
            Self::ByHand | Self::Turn(_) => None,
        }
    }
}

/// Whether an agent may be launched on `item` as it is now.
fn guard_launch(
    store: &Store,
    board: &Board,
    item: &Item,
    occasion: Occasion<'_>,
    force: bool,
) -> anyhow::Result<()> {
    match occasion {
        Occasion::Rework(rework) => {
            if rework.by == ReworkBy::AutomaticReview {
                store.guard_returning(item)?;
            }
            guard_assignment(store, item)?;
            guard_rework(store, board, item, force)
        }
        Occasion::ByHand => guard_start(store, board, item, force),
        Occasion::Turn(turn) => guard_turn(store, board, item, turn),
    }
}

/// Start an agent on a Ready item or, for a Rework, on one in Review.
fn launch(
    store: &mut Store,
    board: &Board,
    item: &Item,
    occasion: Occasion<'_>,
    options: &StartOptions,
    report: &mut dyn FnMut(PreparationStep),
) -> anyhow::Result<StartOutcome> {
    guard_launch(store, board, item, occasion, options.force)?;
    let herdr = Herdr::new();
    let item = &match options.dry_run {
        true => item.clone(),
        false => recognize_link(store, &herdr, item)?,
    };
    let rework = occasion.rework();
    let requested = match occasion {
        Occasion::Rework(_) => mode_of_the_work(
            store,
            board,
            item,
            options.workspace_mode,
            options.base_branch.as_deref(),
        ),
        Occasion::ByHand | Occasion::Turn(_) => options.workspace_mode,
    }
    .for_item(item);
    let earlier = match (occasion, &options.earlier_work) {
        // It goes back to where it was, and its brief has more to say than this.
        (Occasion::Rework(_), _) => None,
        (_, Some(taken_over)) => Some(FoundEarlier {
            work: taken_over.clone(),
            brief_base: None,
            in_main_checkout: false,
        }),
        _ => find_earlier_work(store, board, item, requested, options)?,
    };
    let in_main_checkout = earlier.as_ref().is_some_and(|found| found.in_main_checkout);
    let mut earlier_work = earlier.as_ref().map(|found| found.work.clone());
    let earlier_brief_base = earlier.and_then(|found| found.brief_base);
    // Nowhere else would the agent find it.
    let requested = match &earlier_work {
        Some(_) if !in_main_checkout => WorkspaceMode::Worktree,
        _ => requested,
    };

    let Launch {
        repo_root,
        mode: effective_mode,
        warning,
        tab_label,
        workspace_label,
        branch,
    } = resolve_launch(board, item, requested, item_label(item))?;
    let repo = Path::new(repo_root);
    if let Some(branch) = branch.as_deref() {
        guard_worktree_place(store, repo, item, branch)?;
    }
    let base_branch = branch
        .as_deref()
        .map(|branch| match &options.hub_base {
            Some(base) => Ok(base.clone()),
            None => base_branch_for_start(repo, item, branch, options.base_branch.as_deref()),
        })
        .transpose()?;
    let wanted = options.from_commit.as_deref();
    let from_commit = commit_for_start(repo, item, branch.as_deref(), wanted)?;
    let base = base_branch.as_deref();
    let unmerged_base = rework.and_then(|rework| rework.unmerged_base);
    let steps = finish_steps(board, item, effective_mode, base, unmerged_base, options);
    let template = options.prompt_template.clone();
    let template = template.unwrap_or_else(|| default_prompt_template(&options.language, &steps));
    let report_steps = steps_instructions(board, item, Round::New, options);
    let at_hub = options.hub_base.as_ref().map(|base| format!("hub/{base}"));
    let what_was_done = earlier_work.as_ref().map_or_else(String::new, |earlier| {
        // What the agent merges in the end, see `finish_steps`.
        let base = base_branch
            .as_deref()
            .map(|base| at_hub.as_deref().unwrap_or(base).to_string())
            .or(earlier_brief_base)
            .unwrap_or_default();
        earlier.brief_section(&base, &options.language)
    });
    let goes_on = earlier_work
        .as_ref()
        .map(|earlier| earlier.message(&item.key));
    let reminder = match (occasion, base_branch.as_deref()) {
        // The queue has seen to it, and where a Finalizer merges, whatever is Done is in there.
        (Occasion::ByHand, Some(base)) if !options.finalizer => {
            unmerged::reminder(store, board, item, repo, base)?
        }
        _ => None,
    };
    let warning = join_warnings([
        warning,
        reminder,
        earlier_work.as_ref().and_then(|earlier| {
            let other = earlier.other()?;
            Some(own_warnings::other_work_not_begun(&item.key, other))
        }),
    ]);
    let setup = branch.as_ref().and(options.setup.command.clone());

    if options.dry_run {
        let known_worktree = branch
            .as_ref()
            .and_then(|_| item_worktree_path(board, item))
            .map(|path| path.display().to_string());
        let prompt_repo = known_worktree
            .clone()
            .unwrap_or_else(|| repo_root.to_string());
        return Ok(StartOutcome {
            key: item.key.clone(),
            workspace_id: None,
            tab_id: None,
            pane_id: None,
            agent_name: agent_name_base("scrum", board, item),
            workspace_label,
            tab_label,
            workspace_mode: effective_mode.as_str().to_string(),
            branch,
            base_branch,
            worktree_path: known_worktree,
            setup,
            prompt: build_prompt_with_dod(
                item,
                &board.slug,
                &prompt_repo,
                &template,
                &steps,
                &options.language,
                &options.dod,
                &what_was_done,
                &rework_section(store, item, rework, steps.has_item_check, options)?,
                &report_steps,
                options.agent_test_max_mins,
            ),
            agent_args: options.agent_args.for_item(item),
            dry_run: true,
            prompt_error: None,
            earlier_work: goes_on,
            warning,
            left_open: LeftOpen::default(),
        });
    }

    // Otherwise its turn could come while this agent is being started.
    if let Occasion::ByHand = occasion
        && let Some(queued) = store.queued_start(item)?
    {
        store.unqueue_start(queued.id, Some(event_note::STARTED_BY_HUMAN))?;
    }

    let item_key = item.key.clone();
    let (mut item, left_open, stale_tab) = unlink_stale(store, &herdr, board, item, requested)?;

    // Before the worktree exists: when the agent then fails to boot, the branch
    // stays behind, and the next start has to know what it was cut from.
    if let Some(base_branch) = &base_branch {
        store.record_base_branch(board.id, &item.key, base_branch)?;
    }
    if earlier_work.is_some() && options.workspace_mode.for_item(&item) != requested {
        // Whoever reviews and merges it has to find the worktree as well.
        store.set_always_worktree(board.id, &item.key, true)?;
    }
    let opened = create_target(
        store,
        &herdr,
        board,
        &item,
        repo,
        effective_mode,
        &tab_label,
        &workspace_label,
        branch.as_deref(),
        from_commit.as_deref().or(base_branch.as_deref()),
        Assignment::Start,
    );
    // Not before: a workspace closes with its last tab, and the item would get another one.
    if let Some(tab) = &stale_tab {
        let _ = close_tab(&herdr, tab);
    }
    close_waiting(&herdr, board, &item);
    let (mut target, target_warning) = opened?;
    let agent_name = match unique_agent_name(&agent_name_base("scrum", board, &item), &herdr) {
        Ok(agent_name) => agent_name,
        Err(error) => {
            close_start_target(&herdr, &target);
            return Err(error);
        }
    };

    // What goes wrong at the turn of an item gets into the history with that it has left
    // the Start Queue.
    let record_failure = |store: &mut Store, kind, note: String| {
        if !matches!(occasion, Occasion::Turn(_)) {
            let _ = store.record_item_event(board.id, &item_key, kind, Some(&note));
        }
    };

    // Dropped at the very end: until the item is linked, another start of it
    // could still get this far.
    let mut prepared = Prepared::default();
    if effective_mode == WorkspaceMode::Worktree {
        let earlier = earlier_work.as_mut();
        let setup = &options.setup;
        prepared = match prepare_target(board, &item, repo, &mut target, earlier, setup, report) {
            Ok(prepared) => prepared,
            Err(error) => {
                close_start_target(&herdr, &target);
                // The TUI shows an error for a few seconds and on one line. The
                // history keeps all of it for a human who was not watching.
                record_failure(store, EventKind::PreparationFailed, format!("{error:#}"));
                return Err(error);
            }
        };
        // That may have taken minutes, in which the item could be edited or
        // moved. The agent gets the brief, and the chance to start, as of now.
        item = match reload_startable(store, board, &item, occasion, options.force) {
            Ok(item) => item,
            Err(error) => {
                close_start_target(&herdr, &target);
                return Err(error);
            }
        };
    } else if let Some(earlier) = earlier_work.as_mut().filter(|_| in_main_checkout) {
        // The main checkout is the checkout of the item: put the saved changes there.
        if let Err(error) = earlier.restore(repo) {
            close_start_target(&herdr, &target);
            record_failure(store, EventKind::PreparationFailed, format!("{error:#}"));
            return Err(error);
        }
        item = match reload_startable(store, board, &item, occasion, options.force) {
            Ok(item) => item,
            Err(error) => {
                close_start_target(&herdr, &target);
                return Err(error);
            }
        };
    }

    let reworks = match rework_section(store, &item, rework, steps.has_item_check, options) {
        Ok(reworks) => reworks,
        Err(error) => {
            close_start_target(&herdr, &target);
            return Err(error);
        }
    };

    // The brief must point at the checkout the agent will work in.
    let prompt_repo = target
        .worktree_path
        .clone()
        .unwrap_or_else(|| repo_root.to_string());
    let prompt = build_prompt_with_dod(
        &item,
        &board.slug,
        &prompt_repo,
        &template,
        &steps,
        &options.language,
        &options.dod,
        &what_was_done,
        &reworks,
        &report_steps,
        options.agent_test_max_mins,
    );

    // Not before: the human may have changed the difficulty while the worktree was prepared.
    let agent_args = options.agent_args.for_item(&item);
    let boot = Boot {
        herdr: &herdr,
        board,
        item: &item,
        assignment: match rework {
            Some(_) => Assignment::Rework,
            None => Assignment::Start,
        },
        kind: &options.agent_kind,
        args: &agent_args,
        name: &agent_name,
        target: &target,
    };
    // A human may have taken it out of the queue, moved it or assigned it, while the agent
    // booted.
    let still_wanted = || match occasion {
        // One in the queue cannot be assigned to another Machine.
        Occasion::Turn(turn) => guard_turn(store, board, &item, turn),
        Occasion::ByHand | Occasion::Rework(_) => {
            let now = store
                .get_item(board.id, &item.key)?
                .ok_or_else(|| StoreError::ItemNotFound(item.key.clone()))?;
            guard_launch(store, board, &now, occasion, options.force)
        }
    };
    let mut session = None;
    let booted = boot.start().and_then(|started| {
        session = started;
        still_wanted()
    });
    let briefed = booted.and_then(|()| match boot.brief(&prompt) {
        // An agent on a Ready item can be briefed by hand, if somebody is there. A Rework
        // is nothing but its reasons, so without them the item stays where it was.
        Err(error) if matches!(occasion, Occasion::ByHand) && !is_waiting(&error) => {
            Ok(Some(error.to_string()))
        }
        briefed => briefed.map(|()| None),
    });
    let prompt_error = match briefed {
        Ok(prompt_error) => prompt_error,
        Err(error) => {
            boot.give_up(&error);
            record_failure(store, EventKind::StartFailed, error.to_string());
            return Err(error);
        }
    };

    let session = session.or_else(|| super::herdr_runs::session_in_pane(&herdr, &target.pane_id));
    let agent = NewAgentLink {
        workspace_id: &target.workspace_id,
        tab_id: target.tab_id.as_deref(),
        pane_id: &target.pane_id,
        agent_name: &agent_name,
        kind: &options.agent_kind,
        agent_session: session.as_deref(),
    };
    let linked = match occasion {
        Occasion::Rework(rework) => store.rework_item(board.id, &item.key, rework, Some(agent)),
        Occasion::Turn(turn) => store.start_queued_item(board.id, &item.key, agent, turn),
        Occasion::ByHand => store.start_item(board.id, &item.key, agent),
    };
    let linked = match linked {
        Ok(item) => item,
        Err(error) => {
            close_start_target(&herdr, &target);
            return Err(match error {
                StoreError::LeftStartQueue(key) => Refusal::StartCancelled { key }.into(),
                error => error.into(),
            });
        }
    };
    refresh_item_badges_in_mode(&herdr, &linked, effective_mode);
    // The summary of a board with a shared workspace counts this item, wherever it runs.
    let summarized = if item.always_worktree {
        options.workspace_mode
    } else {
        effective_mode
    };
    refresh_workspace_summary(&herdr, store, board, summarized);

    Ok(StartOutcome {
        key: item.key.clone(),
        workspace_id: Some(target.workspace_id),
        tab_id: target.tab_id,
        pane_id: Some(target.pane_id),
        agent_name,
        workspace_label,
        tab_label,
        workspace_mode: effective_mode.as_str().to_string(),
        branch,
        base_branch,
        worktree_path: target.worktree_path,
        setup,
        prompt,
        agent_args,
        dry_run: false,
        prompt_error,
        earlier_work: goes_on,
        warning: join_warnings([warning, target_warning, prepared.warning.take()]),
        left_open,
    })
}

/// What Starting again found of the Earlier Work on an item of this computer.
struct FoundEarlier {
    work: EarlierWork,
    /// Where the brief compares the work with, when the launch has no branch of its own to name
    /// it from: the main checkout is the checkout of the item.
    brief_base: Option<String>,
    /// Whether the main checkout is on the branch of the item, so that the agent works there and
    /// no worktree of its own is made.
    in_main_checkout: bool,
}

/// The Earlier Work on an item of this computer that is about to be started in the mode
/// `requested`. In the others, nobody looks at the branch of the item unless it has any.
fn find_earlier_work(
    store: &Store,
    board: &Board,
    item: &Item,
    requested: WorkspaceMode,
    options: &StartOptions,
) -> anyhow::Result<Option<FoundEarlier>> {
    // What is wrong with the repository is said later.
    let Some(repo) = board.repo_root.as_deref().map(Path::new) else {
        return Ok(None);
    };
    let branch = worktree_branch(board, item);
    if !repo.is_dir() || !is_git_worktree(repo) || !local_branch_exists(repo, &branch) {
        return Ok(None);
    }
    let find = |checkout: Option<&Path>| -> anyhow::Result<Option<FoundEarlier>> {
        let base = match &options.hub_base {
            Some(base) => base.clone(),
            None => {
                let configured = options.base_branch.as_deref();
                match base_branch_for_start(repo, item, &branch, configured) {
                    // The main checkout is on the branch itself: it cannot say where the branch
                    // was cut from. `main` or `master` is what such a branch is usually cut from.
                    Err(error) if is_own_base_branch(&error) => ["main", "master"]
                        .into_iter()
                        .find(|name| local_branch_exists(repo, name))
                        .unwrap_or(&branch)
                        .to_string(),
                    base => base?,
                }
            }
        };
        let reference = match &options.hub_base {
            Some(base) => Destination::Branch(base).reference(),
            // Git resolves the Base Branch by whatever name it has.
            None => base.clone(),
        };
        let work = EarlierWork::find_in_checkout(store, board, item, repo, &reference, checkout)?;
        Ok(work.map(|work| FoundEarlier {
            work,
            brief_base: checkout.map(|_| match &options.hub_base {
                Some(hub) => format!("hub/{hub}"),
                None => base.clone(),
            }),
            in_main_checkout: checkout.is_some(),
        }))
    };
    if requested == WorkspaceMode::Worktree {
        return find(None);
    }
    // The agent works in the main checkout then. If that is on the branch of the item, it is
    // already the checkout of its work: the Earlier Work goes back there and the brief says so.
    let current = configured_or_current_branch(repo, None).ok();
    if current.as_ref() == Some(&branch) {
        return find(Some(repo));
    }
    Ok(find(None)?.map(|found| FoundEarlier {
        in_main_checkout: false,
        ..found
    }))
}

pub(super) fn join_warnings<const N: usize>(warnings: [Option<Message>; N]) -> Option<Message> {
    own_warnings::combine(warnings.into_iter().flatten().collect())
}

/// Unlink `item` from an earlier agent, so that it can be started again. Refused if that is
/// still alive. Also returns what stays open of it in another Herdr session.
///
/// A link only blocks a start while its agent is still alive. A workspace
/// that was closed (or an agent that exited) leaves a stale link behind;
/// clear it so the item can be restarted instead of dead-ending here.
pub(super) fn clear_stale_link(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    item: &Item,
    mode: WorkspaceMode,
) -> anyhow::Result<(Item, LeftOpen)> {
    let (item, left_open, stale_tab) = unlink_stale(store, herdr, board, item, mode)?;
    if let Some(tab) = &stale_tab {
        let _ = close_tab(herdr, tab);
    }
    Ok((item, left_open))
}

/// [`clear_stale_link`], but the tab that the agent has left behind is still open. The caller
/// closes it.
fn unlink_stale(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    item: &Item,
    mode: WorkspaceMode,
) -> anyhow::Result<(Item, LeftOpen, Option<String>)> {
    let mut left_open = LeftOpen::default();
    let mut stale_tab = None;
    if item.agent_name.is_none() && item.pane_id.is_none() && item.tab_id.is_none() {
        return Ok((item.clone(), left_open, stale_tab));
    }
    if let Some(socket) = store.other_session_of_item(item.id)? {
        // Over there it may even be alive. It is not asked, and its tab stays.
        left_open.add(herdr, item, &socket);
    } else {
        if linked_agent_alive(store, herdr, item) {
            let or_none = |name: &Option<String>| name.clone().unwrap_or_else(|| "-".to_string());
            return Err(Refusal::AlreadyLinked {
                key: item.key.clone(),
                agent: or_none(&item.agent_name),
                pane: or_none(&item.pane_id),
            }
            .into());
        }
        clear_item_badges(herdr, store, item, mode);
        stale_tab = item.tab_id.clone();
    }
    let item = store.unlink_item(board.id, &item.key)?;
    Ok((item, left_open, stale_tab))
}

/// Prepare the worktree that `target` was opened for. The Earlier Work comes first: the setup
/// may depend on it.
fn prepare_target(
    board: &Board,
    item: &Item,
    repo: &Path,
    target: &mut StartTarget,
    earlier_work: Option<&mut EarlierWork>,
    setup: &SetupSettings,
    report: &mut dyn FnMut(PreparationStep),
) -> anyhow::Result<Prepared> {
    if target.worktree_path.is_none() {
        target.worktree_path =
            item_worktree_path(board, item).map(|path| path.display().to_string());
    }
    let worktree = target
        .worktree_path
        .as_deref()
        .ok_or_else(|| anyhow!("Herdr did not say where the worktree of {} is", item.key))?;
    if let Some(earlier_work) = earlier_work {
        earlier_work.restore(Path::new(worktree))?;
    }
    prepare(repo, Path::new(worktree), setup, report).context("prepare the worktree")
}

/// The current state of `item`, provided that an agent may still be launched.
fn reload_startable(
    store: &Store,
    board: &Board,
    item: &Item,
    occasion: Occasion<'_>,
    force: bool,
) -> anyhow::Result<Item> {
    let item = store
        .get_item(board.id, &item.key)?
        .ok_or_else(|| StoreError::ItemNotFound(item.key.clone()))?;
    guard_launch(store, board, &item, occasion, force)?;
    Ok(item)
}

/// What the brief says about every Rework: the recorded ones and the one that this
/// launch is for. If the Main Machine has sent Earlier Work, the description of the item has
/// them already. `has_item_check` is that of [`FinishSteps`].
fn rework_section(
    store: &Store,
    item: &Item,
    current: Option<NewRework<'_>>,
    has_item_check: bool,
    options: &StartOptions,
) -> anyhow::Result<String> {
    if options.earlier_work.is_some() {
        return Ok(String::new());
    }
    let mut reworks = store.reworks(item.id)?;
    reworks.extend(current.map(|rework| Rework {
        at: Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
        by: rework.by,
        kind: rework.kind,
        agent_kind: rework.agent_kind.map(str::to_string),
        reason: rework.reason.to_string(),
    }));
    let unmerged_base = current.and_then(|rework| rework.unmerged_base);
    let language = &options.language;
    let section = rework_brief_section(&reworks, unmerged_base, has_item_check, language);
    Ok(section)
}

pub(crate) struct StartTarget {
    pub(crate) workspace_id: String,
    pub(crate) tab_id: Option<String>,
    pub(crate) pane_id: String,
    /// Checkout path when this target is a worktree workspace.
    pub(crate) worktree_path: Option<String>,
    cleanup: StartCleanup,
}

/// Options for starting an independent reviewer agent on a Review item.
#[derive(Debug, Clone)]
pub struct ReviewOptions {
    pub agent_kind: String,
    /// Why that is the fallback and not the agent of the settings, if it is.
    pub instead_of: Option<Shortage>,
    pub agent_args: Vec<String>,
    pub dry_run: bool,
    /// That of the board, as in [`StartOptions::workspace_mode`].
    pub workspace_mode: WorkspaceMode,
    /// Configured Base Branch, as in [`StartOptions::base_branch`].
    pub base_branch: Option<String>,
    /// Language for the brief and the reviewer's replies.
    pub language: AgentLanguage,
    /// How long the board waits for a command that the reviewer runs in the background.
    pub agent_test_max_mins: u64,
    /// Definition of Done entries the reviewer must judge one by one.
    pub dod: Vec<DodItem>,
    /// The Automatic Review that asks. It returns a rejected item for Rework.
    pub auto_review: Option<i64>,
    /// Whether an approved item is accepted without a human, `review.auto_done`.
    pub auto_done: bool,
    /// Whether a Finalizer merges what is accepted.
    pub finalizer: bool,
}

impl Default for ReviewOptions {
    fn default() -> Self {
        Self {
            agent_kind: "claude".to_string(),
            instead_of: None,
            agent_args: Vec::new(),
            dry_run: false,
            workspace_mode: WorkspaceMode::Shared,
            base_branch: None,
            language: AgentLanguage::English,
            agent_test_max_mins: crate::config::DEFAULT_AGENT_TEST_MAX_MINS,
            dod: Vec::new(),
            auto_review: None,
            auto_done: false,
            finalizer: false,
        }
    }
}

impl ReviewOptions {
    /// How `config` wants Reviewers started on `board`. Without an `agent_kind`
    /// it is the configured one.
    pub fn from_config(config: &Config, board: &Board, agent_kind: Option<String>) -> Self {
        let settings = config.review_for(&board.slug);
        let agent_kind = agent_kind.unwrap_or(settings.agent);
        Self {
            agent_args: config.agent_args_for(&agent_kind, AgentRole::Reviewer),
            agent_kind,
            instead_of: None,
            dry_run: false,
            workspace_mode: config.workspace_mode_for(&board.slug),
            base_branch: config.base_branch_for(&board.slug),
            language: config.agent_language(),
            agent_test_max_mins: config.agent_test_max_mins(),
            dod: config.dod_for(&board.slug).items.clone(),
            auto_review: None,
            auto_done: settings.auto_done,
            finalizer: config.finalize_for(&board.slug).agent.is_some(),
        }
    }

    /// The same for a Reviewer that starts now and that nobody has chosen: the fallback, if the
    /// configured one is short of its quota. With a fallback in the settings this takes seconds.
    ///
    /// `recorded` is the latest shortage that a review recorded on any board; see
    /// [`quota::shortage`].
    pub fn for_next(config: &Config, board: &Board, recorded: Option<&Shortage>) -> Self {
        let shortage = quota::shortage(&config.review_for(&board.slug), recorded, Timestamp::now());
        Self::with_shortage(config, board, shortage)
    }

    /// The same when it is known already whether the configured Reviewer has a `shortage`.
    pub fn with_shortage(config: &Config, board: &Board, shortage: Option<Shortage>) -> Self {
        let settings = config.review_for(&board.slug);
        let fallback = quota::fallback_of(&settings).filter(|_| shortage.is_some());
        let instead_of = shortage.filter(|_| fallback.is_some());
        Self {
            instead_of,
            ..Self::from_config(config, board, fallback.map(str::to_string))
        }
    }
}

/// Start an independent reviewer agent for an item in Review.
///
/// The reviewer gets its own pane, agent name and one-time token. It is
/// explicitly forbidden from changing code; its only write action is
/// `item review finish`, which records a verdict. The item stays in Review
/// until it is accepted, by a human or because of `review.auto_done`.
pub fn request_review(
    store: &mut Store,
    board: &Board,
    item: &Item,
    options: &ReviewOptions,
) -> anyhow::Result<StartOutcome> {
    if item.status != Status::Review {
        return Err(Refusal::ReviewOutsideReview {
            key: item.key.clone(),
            status: item.status,
        }
        .into());
    }
    let herdr = Herdr::new();
    let item = &match options.dry_run {
        true => item.clone(),
        false => recognize_link(store, &herdr, item)?,
    };

    let Launch {
        repo_root,
        mode: effective_mode,
        warning,
        tab_label,
        workspace_label,
        branch,
    } = resolve_launch(
        board,
        item,
        mode_of_the_work(
            store,
            board,
            item,
            options.workspace_mode,
            options.base_branch.as_deref(),
        ),
        format!("{} · review", item_label(item)),
    )?;
    let repo = Path::new(repo_root);
    // Without a base the brief falls back to "the branch point": an item from
    // before the base was recorded can still be reviewed on a detached HEAD.
    let base_branch = branch.as_deref().and_then(|branch| {
        started_base_branch(repo, item, branch, options.base_branch.as_deref()).ok()
    });
    // Whoever has not chosen the agent has to know that it is not the one of the settings.
    let fallback = |reviewer: &str| {
        let shortage = options.instead_of.as_ref()?;
        Some(shortage.fallback(reviewer, &options.agent_kind))
    };
    let token = agent_token();
    let mut record = ReviewRecord::load(store, item)?;
    // Only in the item's own checkout. One that items share may hold another item's
    // work, and its agent goes on while the Reviewer looks.
    if branch.is_some()
        && let Some(checkout) = item_worktree_path(board, item)
    {
        record.passed = PassedChecks::find(store, &options.dod, item, &checkout)?;
    }

    // The Reviewer works in the item's checkout, which is its worktree when it has one.
    let known_worktree = branch
        .as_ref()
        .and_then(|_| item_worktree_path(board, item))
        .map(|path| path.display().to_string());
    if options.dry_run {
        let prompt_repo = known_worktree
            .clone()
            .unwrap_or_else(|| repo_root.to_string());
        let prompt = build_review_prompt(
            item,
            &record,
            &prompt_repo,
            &board.slug,
            &token,
            branch.as_deref(),
            base_branch.as_deref(),
            options,
        );
        let agent_name = agent_name_base("review", board, item);
        return Ok(StartOutcome {
            key: item.key.clone(),
            workspace_id: None,
            tab_id: None,
            pane_id: None,
            warning: join_warnings([warning, fallback(&agent_name)]),
            agent_name,
            workspace_label,
            tab_label,
            workspace_mode: effective_mode.as_str().to_string(),
            branch,
            base_branch,
            worktree_path: known_worktree,
            setup: None,
            prompt,
            agent_args: options.agent_args.clone(),
            dry_run: true,
            prompt_error: None,
            earlier_work: None,
            left_open: LeftOpen::default(),
        });
    }

    if item.archived_at.is_some() {
        let key = item.key.clone();
        return Err(Refusal::ReviewArchived { key }.into());
    }
    if let Some(branch) = branch.as_deref() {
        OwnWorktree::of(store, repo, item, branch)?.guard_review(repo, &item.key)?;
    }
    store.guard_unattended(item)?;

    close_waiting(&herdr, board, item);
    let reviewer_agent = unique_agent_name(&agent_name_base("review", board, item), &herdr)?;
    if item.agent_name.as_deref() == Some(reviewer_agent.as_str()) {
        return Err(Refusal::OwnReviewer {
            key: item.key.clone(),
            agent: reviewer_agent,
        }
        .into());
    }
    store.take_over_item(item.id)?;

    let (target, target_warning) = create_target(
        store,
        &herdr,
        board,
        item,
        repo,
        effective_mode,
        &tab_label,
        &workspace_label,
        branch.as_deref(),
        base_branch.as_deref(),
        Assignment::Review,
    )?;

    let prompt_repo = target
        .worktree_path
        .clone()
        .unwrap_or_else(|| repo_root.to_string());
    // Read before the Reviewer looks at anything: if its verdict is about more than
    // this, the item is not accepted without a human.
    let commit = head(Path::new(&prompt_repo));
    // Somebody may have committed while the tab opened.
    record.passed = record
        .passed
        .filter(|passed| commit.as_ref() == Some(&passed.commit));
    let prompt = build_review_prompt(
        item,
        &record,
        &prompt_repo,
        &board.slug,
        &token,
        branch.as_deref(),
        base_branch.as_deref(),
        options,
    );
    let settled = record.passed.as_ref().map(PassedChecks::verdicts);

    // Record the pending round before booting the reviewer so the TUI can show
    // "reviewing…" immediately; roll it back if herdr cannot start the agent.
    let round = store.start_review(NewReview {
        board_id: board.id,
        key: &item.key,
        reviewer_agent: &reviewer_agent,
        agent_kind: &options.agent_kind,
        instead_of: options.instead_of.as_ref(),
        reviewer_pane: Some(&target.pane_id),
        reviewer_workspace: Some(&target.workspace_id),
        reviewer_tab: target.tab_id.as_deref(),
        token: &token,
        base_ref: base_branch.as_deref(),
        head_ref: branch.as_deref(),
        commit: commit.as_deref(),
        auto_review: options.auto_review,
        settled: settled.as_deref().unwrap_or_default(),
    });
    let round = match round {
        Ok(round) => round,
        Err(error) => {
            close_start_target(&herdr, &target);
            return Err(error.into());
        }
    };

    let boot = Boot {
        herdr: &herdr,
        board,
        item,
        assignment: Assignment::Review,
        kind: &options.agent_kind,
        args: &options.agent_args,
        name: &reviewer_agent,
        target: &target,
    };
    let started = boot.start();
    // Booting takes a while, in which the item may have left Review.
    if !store
        .review_by_id(round.id)?
        .is_some_and(|it| it.is_pending())
    {
        close_start_target(&herdr, &target);
        let key = item.key.clone();
        return Err(Refusal::ReviewCancelled { key }.into());
    }

    if let Err(error) = started.and_then(|_| boot.brief(&prompt)) {
        if is_waiting(&error) {
            // The tab of a finished round is closed.
            let _ = store.clear_review_tab(round.id);
        }
        let _ = store.abandon_review(round.id, &error.to_string());
        boot.give_up(&error);
        return Err(error);
    }

    Ok(StartOutcome {
        key: item.key.clone(),
        workspace_id: Some(target.workspace_id),
        tab_id: target.tab_id,
        pane_id: Some(target.pane_id),
        warning: join_warnings([warning, fallback(&reviewer_agent), target_warning]),
        agent_name: reviewer_agent,
        workspace_label,
        tab_label,
        workspace_mode: effective_mode.as_str().to_string(),
        branch,
        base_branch,
        worktree_path: target.worktree_path,
        setup: None,
        prompt,
        agent_args: options.agent_args.clone(),
        dry_run: false,
        prompt_error: None,
        earlier_work: None,
        left_open: LeftOpen::default(),
    })
}

pub(crate) fn agent_token() -> String {
    let mut bytes = [0u8; 16];
    let filled = std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .is_ok();
    if !filled {
        use std::time::{SystemTime, UNIX_EPOCH};
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        bytes[..8].copy_from_slice(&nanos.to_le_bytes());
        bytes[8..].copy_from_slice(&u64::from(std::process::id()).to_le_bytes());
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What the board knows about the work that a Reviewer is to judge.
#[derive(Default)]
struct ReviewRecord {
    completion: Option<Completion>,
    /// The checks of this visit to Review, if they are through.
    checks: Option<(CheckRound, Vec<DodCheckResult>)>,
    /// Set if nobody has to run the checks on this work again, whoever ran them.
    passed: Option<PassedChecks>,
    /// What the item was returned for in the rounds before this one.
    reworks: Vec<Rework>,
    follow_ups: Vec<FollowUp>,
    /// What the item has said since the work began and does not say any more.
    replaced: Vec<Replaced>,
}

impl ReviewRecord {
    fn load(store: &Store, item: &Item) -> anyhow::Result<Self> {
        let events = store.events_for_item(item.id)?;
        Ok(Self {
            completion: store.completion(item)?,
            checks: finished_checks(store, item)?,
            passed: None,
            reworks: reworks_since_acceptance(&events),
            follow_ups: store.follow_ups_of_item(item.id)?,
            replaced: replaced_since_start(&events, item),
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn build_review_prompt(
    item: &Item,
    record: &ReviewRecord,
    repo_root: &str,
    board_slug: &str,
    token: &str,
    branch: Option<&str>,
    base_branch: Option<&str>,
    options: &ReviewOptions,
) -> String {
    let ReviewOptions { language, dod, .. } = options;
    let none = if language.is_chinese() {
        "（无）"
    } else {
        "(none)"
    };
    let criteria = Acceptance::read(item.acceptance.as_deref(), &[]);
    let acceptance = if criteria.is_empty() {
        none.to_string()
    } else {
        criteria.numbered()
    };
    let description = item.description.as_deref().unwrap_or(none);
    let report = review_section(record.completion.as_ref(), language);
    let follow_ups = follow_up_section(&record.follow_ups, language);
    let checks = match (&record.passed, &record.checks) {
        (Some(passed), _) => passed_section(passed, language),
        (None, Some((round, results))) => {
            check_section(round.commit.as_deref(), results, language) + "\n"
        }
        (None, None) => String::new(),
    };
    let run_tests = match (language.is_chinese(), record.passed.is_some()) {
        (true, false) => "运行相关的测试或构建命令，并说明你运行了什么。",
        (true, true) => {
            "把时间用在读代码、运行与验收标准有关的测试和实际试用这次改动上，并说明你运行了什么。"
        }
        (false, false) => "Run the relevant tests or build commands, and note what you ran.",
        (false, true) => {
            "Spend your time on reading the code, on running the tests that belong to the \
             acceptance criteria and on trying the change out, and note what you ran."
        }
    };
    let scrum = own_command();
    let key = &item.key;
    let test_command =
        format!("{scrum} --board {board_slug} item review test {key} --token {token} --");
    let how_to_test = brief_rule(
        Tester::Reviewer,
        &test_command,
        language,
        options.agent_test_max_mins,
    );
    let show_item = format!("{scrum} --board {board_slug} item show {key}");
    let replaced = replaced_texts::review_brief_section(&record.replaced, &show_item, language);
    let reworks = review_brief_section(&record.reworks, language);
    let finalizer_merges = options.finalizer && branch.is_some();
    let bar = rejection_bar(
        branch.is_some(),
        finalizer_merges,
        &record.reworks,
        language,
    );
    let after_rejection = match (language.is_chinese(), options.auto_review.is_some()) {
        (true, false) => "驳回同样停留在 Review，由人决定下一步。",
        (true, true) => {
            "驳回后，自动审核（Automatic Review）会把工作项直接退回返工（Rework）：\
             你的 `--note` 和每一条不满足的结论及其 `note` 会原样交给实现 Agent，\
             所以请写清每个问题、它的位置，以及怎样才算解决。"
        }
        (false, false) => "A rejection also leaves it in Review; a human decides the next move.",
        (false, true) => {
            "After a rejection, Automatic Review returns the item for Rework: the implementing \
             agent gets your `--note` and everything you marked as unmet, with its `note`, word \
             for word, so name every problem, where it is, and what would resolve it."
        }
    };
    let after_approval = match (language.is_chinese(), options.auto_done, finalizer_merges) {
        (true, false, _) => "审核通过后，工作项仍停留在 Review 等待人工接受。",
        (true, true, true) => {
            "没有人会再看一遍：审核通过后，工作项会被自动接受，并直接合并到它的基础分支。\
             驳回的门槛不变：缺少证据仍然要驳回，达不到门槛的仍然不是驳回的理由。只有你审核的那个提交会被接受，\
             所以不要在检出目录里留下任何改动或新文件，否则要由人来处理。"
        }
        (true, true, false) => {
            "没有人会再看一遍：审核通过后，工作项会被自动接受，直接进入 Done。\
             驳回的门槛不变：缺少证据仍然要驳回，达不到门槛的仍然不是驳回的理由。只有你审核的那个提交会被接受，\
             所以不要在检出目录里留下任何改动或新文件，否则要由人来处理。"
        }
        (false, false, _) => "An approval keeps the item in Review for a human to accept.",
        (false, true, true) => {
            "Nobody looks at the item again: once you approve it, it is accepted automatically and \
             merged into its Base Branch. The bar for a rejection stays the same: missing evidence \
             is still a reason to reject, and what is below the bar still is not. Only the \
             commit you review is accepted, so leave no changed or new files in the checkout, or a \
             human has to step in."
        }
        (false, true, false) => {
            "Nobody looks at the item again: once you approve it, it is accepted automatically and \
             goes to Done. The bar for a rejection stays the same: missing evidence is still a \
             reason to reject, and what is below the bar still is not. Only the commit you \
             review is accepted, so leave no changed or new files in the checkout, or a human has \
             to step in."
        }
    };
    let inspect = match (language.is_chinese(), branch, base_branch) {
        (true, Some(branch), Some(base)) => {
            let (branch_word, base_word) = (shell_word(branch), shell_word(base));
            format!(
                "`git log --oneline {base_word}..{branch_word}` 和 `git diff {base_word}...{branch_word}`（`{base}` 是它的基础分支）"
            )
        }
        (false, Some(branch), Some(base)) => {
            let (branch_word, base_word) = (shell_word(branch), shell_word(base));
            format!(
                "`git log --oneline {base_word}..{branch_word}` and `git diff {base_word}...{branch_word}` \
             (`{base}` is its Base Branch)"
            )
        }
        (true, ..) => "`git log --oneline -20` 和针对分叉点的 `git diff`".to_string(),
        (false, ..) => {
            "`git log --oneline -20` and `git diff` against the branch point".to_string()
        }
    };
    let diff_hint = match (language.is_chinese(), branch) {
        (true, Some(branch)) => format!(
            "工作位于分支 `{branch}` 上。用 {inspect} 检查它。\
             同时运行 `git status` 和 `git diff HEAD`：未提交的改动不在分支上，也不会被合并，\
             因此如果实现依赖这些改动，请驳回审核。"
        ),
        (true, None) => "用 `git status`、`git diff` 和 `git log` 检查工作区。".to_string(),
        (false, Some(branch)) => format!(
            "The work is on branch `{branch}`. Inspect it with {inspect}. Also run `git status` \
             and `git diff HEAD`: uncommitted changes are not on the branch and will not be \
             merged, so reject the review if the implementation depends on them."
        ),
        (false, None) => {
            "Inspect the working tree with `git status`, `git diff`, and `git log`.".to_string()
        }
    };

    // With criteria, a section of its own says how to judge them.
    let check_criteria = match (criteria.is_empty(), language.is_chinese()) {
        (false, _) => "",
        (true, true) => "- 对照每条验收标准检查实现。\n",
        (true, false) => "- Check the implementation against every acceptance criterion.\n",
    };
    // What the finish command needs besides the verdict; explained further down.
    let mut verdicts = String::new();
    if !criteria.is_empty() {
        verdicts.push_str(" --criteria-json '[...]'");
    }
    let left_to_judge: Vec<DodItem> = dod
        .iter()
        .filter(|entry| record.passed.is_none() || entry.check().is_none())
        .cloned()
        .collect();
    if !left_to_judge.is_empty() {
        verdicts.push_str(" --dod-json '[...]'");
    }

    let mut prompt = if language.is_chinese() {
        format!(
            "审核 Scrum 工作项 {key}：{title}\n\n\
仓库：{repo_root}\n\
看板：{board_slug}\n\
类型：{kind}\n\
优先级：P{priority}\n\n\
描述：\n{description}\n\n\
验收标准：\n{acceptance}\n\n\
{replaced}\
{report}\n\n\
{follow_ups}\
{checks}\
{reworks}\
你是一名独立审核者。\n\n\
规则：\n\
- 只做审核。不要修改代码、提交、推送，也不要移动、接受或退回工作项。\n\
{check_criteria}\
- {run_tests}\n\
- {how_to_test}\n\
- {diff_hint}\n\
- 绝不要打印或分享 token；只在这里给出的命令中使用它。\n\n\
{bar}\n\n\
用下面的命令记录恰好一条结论（token 证明你是审核者）：\n\
  {scrum} --board {board_slug} item review finish {key} --verdict approved --note \"...\"{verdicts} --token {token}\n\
  {scrum} --board {board_slug} item review finish {key} --verdict rejected --note \"...\"{verdicts} --token {token}\n\n\
{after_approval}\
{after_rejection}\n\n\
如果无法完成审核，不要直接停下，运行：\n\
  {scrum} --board {board_slug} item review cancel {key}\n\n\
如果命令说没有待处理的审核（no pending review），或者 token 不符，说明人已经接着处理了：到此为止。",
            title = item.title,
            kind = item.kind,
            priority = item.priority,
            description = description,
            acceptance = acceptance,
            repo_root = repo_root,
            board_slug = board_slug,
            diff_hint = diff_hint,
            token = token,
        )
    } else {
        format!(
            "Review Scrum item {key}: {title}\n\n\
Repository: {repo_root}\n\
Board: {board_slug}\n\
Type: {kind}\n\
Priority: P{priority}\n\n\
Description:\n{description}\n\n\
Acceptance criteria:\n{acceptance}\n\n\
{replaced}\
{report}\n\n\
{follow_ups}\
{checks}\
{reworks}\
You are the independent reviewer.\n\n\
Rules:\n\
- Review only. Do not modify code, commit or push, and do not move, accept or return the item.\n\
{check_criteria}\
- {run_tests}\n\
- {how_to_test}\n\
- {diff_hint}\n\
- Never print or share the token; use it only in the commands given here.\n\n\
{bar}\n\n\
Record exactly one verdict with this command (the token proves you are the reviewer):\n\
  {scrum} --board {board_slug} item review finish {key} --verdict approved --note \"...\"{verdicts} --token {token}\n\
  {scrum} --board {board_slug} item review finish {key} --verdict rejected --note \"...\"{verdicts} --token {token}\n\n\
{after_approval} \
{after_rejection}\n\n\
If you cannot complete the review, do not just stop, but run:\n\
  {scrum} --board {board_slug} item review cancel {key}\n\n\
If a command says that there is no pending review or that the token does not match, a human went \
on without you: stop there.",
            title = item.title,
            kind = item.kind,
            priority = item.priority,
            description = description,
            acceptance = acceptance,
            repo_root = repo_root,
            board_slug = board_slug,
            diff_hint = diff_hint,
            token = token,
        )
    };

    if !criteria.is_empty() {
        prompt.push_str("\n\n");
        prompt.push_str(&review_criteria_section(&criteria, language));
    }
    if !dod.is_empty() {
        prompt.push_str("\n\n");
        prompt.push_str(&match &record.passed {
            Some(passed) => settled_dod_section(&left_to_judge, passed, language),
            None => review_dod_section(dod, language),
        });
    }
    if let Some(directive) = language.reply_directive() {
        prompt.push_str("\n\n");
        prompt.push_str(&directive);
    }
    prompt
}

/// What the checks of this visit to Review have found, if they ran.
fn finished_checks(
    store: &Store,
    item: &Item,
) -> anyhow::Result<Option<(CheckRound, Vec<DodCheckResult>)>> {
    let round = store.current_check(item.id)?;
    let done = |round: &CheckRound| matches!(round.state, CheckState::Passed | CheckState::Failed);
    let Some(round) = round.filter(done) else {
        return Ok(None);
    };
    let results = store.latest_dod_check(item.id)?;
    Ok(results.map(|(_, results)| (round, results)))
}

/// The results of the Definition of Done checks on `commit`, for the Reviewer to judge.
fn check_section(
    commit: Option<&str>,
    results: &[DodCheckResult],
    language: &AgentLanguage,
) -> String {
    let zh = language.is_chinese();
    let commit = commit.map(short_commit);
    let mut section = match (zh, commit) {
        (true, Some(commit)) => format!("herdr-scrum 在提交 {commit} 上运行校验命令的结果：\n"),
        (true, None) => "herdr-scrum 在当前工作区运行校验命令的结果：\n".to_string(),
        (false, Some(commit)) => format!("What the checks found on commit {commit}:\n"),
        (false, None) => "What the checks found in the working tree:\n".to_string(),
    };
    for result in results {
        let (text, command) = (result.text.trim(), &result.command);
        section.push_str(&match (result.passed, zh) {
            (true, true) => format!("- {text}：通过（`{command}`）\n"),
            (true, false) => format!("- {text}: passed (`{command}`)\n"),
            (false, _) => failed_check(result, language),
        });
    }
    if results.iter().any(|result| !result.passed) {
        section.push_str(if zh {
            "有校验没有通过。请判断原因在于这项工作，还是与它无关，并据此给出结论。\n"
        } else {
            "Not every check passed. Find out whether this work is the cause, and judge it \
             accordingly.\n"
        });
    }
    section
}

/// The same when every check has passed on exactly what the Reviewer gets.
fn passed_section(passed: &PassedChecks, language: &AgentLanguage) -> String {
    let results = check_section(Some(&passed.commit), &passed.results, language);
    let rule = if language.is_chinese() {
        "你审核的就是这个提交，所以不要再运行这些命令。只有怀疑结果与运行环境有关时才重跑。\
         测试通过不等于覆盖了这次改动：没有覆盖时，仍然可以判为不满足。"
    } else {
        "This is the commit that you review, so do not run these commands again, unless you suspect \
         that a result depends on the environment. Tests that pass may still not cover this change: \
         if they do not, you can judge the entry unmet all the same."
    };
    format!("{results}{rule}\n\n")
}

/// What is worth another round of work, and what is only a suggestion.
///
/// Without a branch the work is not expected to be committed (`shared` and
/// `per-item` mode). What a human returned the item for counts whatever it is.
/// A conflict with the Base Branch is only ruled out if a Finalizer will resolve it.
fn rejection_bar(
    on_branch: bool,
    finalizer_merges: bool,
    reworks: &[Rework],
    language: &AgentLanguage,
) -> String {
    let zh = language.is_chinese();
    let uncommitted = match (on_branch, zh) {
        (true, true) => "- 实现依赖没有提交的改动。\n",
        (true, false) => "- The implementation depends on uncommitted changes.\n",
        (false, _) => "",
    };
    let by_human = reworks.iter().any(|rework| rework.by == ReworkBy::Human);
    let unresolved = match (by_human, zh) {
        (true, true) => "- 上面由人工退回的原因没有解决。\n",
        (true, false) => "- A reason above that a human gave is not resolved.\n",
        (false, _) => "",
    };
    let behind_base = match (finalizer_merges, zh) {
        (true, true) => {
            "和基础分支有冲突、落后于基础分支、缺少那里的新提交，都不是驳回的理由，也不用为此试着合并：\
             工作项被接受之后，收尾 Agent（Finalizer）会把基础分支合入工作项的分支，解决冲突并重新测试。\
             解决方式不明确或测试不通过时，它不会合并，而是报告失败。\n"
        }
        (true, false) => {
            "A conflict with the Base Branch, being behind it and lacking its new commits are no \
             reasons to reject, and you do not have to try the merge: once the item is accepted, the \
             Finalizer merges the Base Branch into the item's branch, resolves conflicts and tests \
             the result. If a resolution is not obvious or the tests fail, it does not merge the \
             item and reports the failure.\n"
        }
        (false, _) => "",
    };
    if zh {
        format!(
            "驳回的门槛：\n\
每次驳回都要再走一轮返工、校验和审核，所以只在有下面的问题时驳回：\n\
- 验收标准或完成定义（DoD）在实际会遇到的情况下没有满足。\n\
- 有会造成错误结果、崩溃、丢失数据或安全问题的缺陷。\n\
- 改坏了原有的行为。\n\
- 缺少证据，无法确认上面几点。不要盲目通过；请说明缺少什么。\n\
{uncommitted}\
{unresolved}\
其他的都达不到门槛：只在罕见的组合下才会出现的问题、措辞、风格、可以更好的写法。\
不要因为它们驳回，请通过。其中值得以后处理的，在通过的命令后面用 `--follow-up \"...\"` 记下来，每条一个，可以重复使用；\
由人决定它要不要成为新的工作项，所以每条都要单独能看懂，含有反引号或 `$` 时用单引号。没有值得处理的就不写。\
一条验收标准或完成定义是否满足，也按这个门槛判断。\n\
完工报告里写明的限制用同一个门槛判断：写明了不是驳回的理由，达到门槛的也不因为写明了就可以放过。\n\
{behind_base}\
驳回时，`--note` 里只写要在返工中解决的问题，不写建议，也不能用 `--follow-up`。"
        )
    } else {
        format!(
            "The bar for a rejection:\n\
Every rejection costs another round of Rework, checks and review, so reject only for one of these:\n\
- An acceptance criterion or a Definition of Done entry is not met in situations that really occur.\n\
- A defect causes wrong results, a crash, lost data or a security problem.\n\
- The change broke existing behaviour.\n\
- Evidence for the points above is missing. Do not approve on faith; say what is missing.\n\
{uncommitted}\
{unresolved}\
Everything else is below the bar: a problem that only a rare combination of circumstances brings out, \
wording, style, a better way to write it. Do not reject for those, approve. Add each one that is worth \
handling later to the command for the approval with `--follow-up \"...\"`, once for each. A human decides whether it \
becomes an item of its own, so make each one understandable by itself; use single quotes if it has \
backticks or `$`. Leave the option out if nothing is worth it. \
Whether a criterion or a Definition of Done entry is met is judged by the same bar.\n\
So is a limitation that the Completion Report states: stating it is no reason to reject, and no \
excuse for what reaches the bar.\n\
{behind_base}\
When you reject, put only what the Rework has to resolve in the `--note`: no \
suggestions, and no `--follow-up`."
        )
    }
}

/// The reviewer's duty to judge every acceptance criterion and report it.
fn review_criteria_section(criteria: &Acceptance, language: &AgentLanguage) -> String {
    let example = (1..=criteria.criteria().count())
        .map(|index| format!("{{\"index\":{index},\"met\":true,\"note\":\"...\"}}"))
        .collect::<Vec<_>>()
        .join(",");
    if language.is_chinese() {
        format!(
            "逐条验收：\n\
单独判断上面每一条编号的验收标准，在 `note` 里写依据；不满足时写缺少什么。在 finish 命令中用 `--criteria-json` 给出每一条的结论，`index` 是它的编号：\n\
  --criteria-json '[{example}]'\n\
有任何一条不满足或没有结论时，approved 不会被记录；请驳回，并把不满足的写成 `\"met\":false`。"
        )
    } else {
        format!(
            "Verdict on each acceptance criterion:\n\
Judge every numbered criterion above on its own. Put your evidence in `note`, or what is missing if it is unmet. Report each one with `--criteria-json` in the finish command, where `index` is its number:\n\
  --criteria-json '[{example}]'\n\
An approval is not recorded while any criterion is unmet or has no verdict; reject instead, with `\"met\":false` for what is unmet."
        )
    }
}

/// How the verdict on a Definition of Done entry is reported.
fn dod_example(text: &str, met: bool) -> String {
    let text = serde_json::to_string(text.trim()).unwrap_or_default();
    format!("{{\"text\":{text},\"met\":{met},\"note\":\"...\"}}")
}

/// The reviewer's Definition of Done duty: judge every entry and report it.
fn review_dod_section(dod: &[DodItem], language: &AgentLanguage) -> String {
    let checklist = crate::domain::dod::checklist(dod, language.is_chinese());
    let example = dod
        .iter()
        .map(|item| dod_example(&item.text, true))
        .collect::<Vec<_>>()
        .join(",");
    if language.is_chinese() {
        format!(
            "完成定义（Definition of Done）：\n{checklist}\n\
逐条判断上面的每一项是否满足（有校验命令的请亲自运行），并在 finish 命令中用 `--dod-json` 给出结论：\n\
  --dod-json '[{example}]'\n\
任何一项不满足时不得通过审核；请驳回并说明原因。"
        )
    } else {
        format!(
            "Definition of Done:\n{checklist}\n\
Judge every entry above (run the check commands yourself) and report it with `--dod-json` in the finish command:\n\
  --dod-json '[{example}]'\n\
Do not approve while any entry is unmet; reject and explain which entry fails."
        )
    }
}

/// The same once every check has passed: only the entries without one are left to judge.
fn settled_dod_section(
    left: &[DodItem],
    passed: &PassedChecks,
    language: &AgentLanguage,
) -> String {
    let zh = language.is_chinese();
    let judge = if left.is_empty() {
        let all = if zh {
            "完成定义（Definition of Done）：\n每一项都有校验命令，并且都已经通过（见上面的结果）。"
        } else {
            "Definition of Done:\nEvery entry has a check, and all of them have passed (see the \
             results above). "
        };
        all.to_string()
    } else {
        let checklist = crate::domain::dod::checklist(left, zh);
        let example = left
            .iter()
            .map(|entry| dod_example(&entry.text, true))
            .collect::<Vec<_>>()
            .join(",");
        if zh {
            format!(
                "完成定义（Definition of Done）中没有校验命令的条目：\n{checklist}\n\
逐条判断上面的每一项是否满足，并在 finish 命令中用 `--dod-json` 给出结论：\n\
  --dod-json '[{example}]'\n\
其他条目都有校验命令，并且都已经通过（见上面的结果）。"
            )
        } else {
            format!(
                "Definition of Done, the entries without a check:\n{checklist}\n\
Judge every entry above and report it with `--dod-json` in the finish command:\n\
  --dod-json '[{example}]'\n\
All other entries have a check that has passed (see the results above). "
            )
        }
    };
    let checked = passed.results.last().map(|result| result.text.as_str());
    let unmet = dod_example(checked.unwrap_or_default(), false);
    if zh {
        format!(
            "{judge}通过的条目不用写，herdr-scrum 会按校验结果补上。\
如果你认为其中某一项仍然不满足，就在 `--dod-json` 里写明，以你的结论为准：\n\
  {unmet}\n\
任何一项不满足时不得通过审核；请驳回并说明原因。"
        )
    } else {
        format!(
            "{judge}Leave those out: herdr-scrum fills them in from the results. If you find one of \
them unmet all the same, report it with `--dod-json`, and your verdict counts:\n\
  {unmet}\n\
Do not approve while any entry is unmet; reject and explain which entry fails."
        )
    }
}

/// Where and how an agent launch for an item will run, resolved before any
/// Herdr call so dry runs and real starts report the same plan.
struct Launch<'a> {
    repo_root: &'a str,
    /// Requested mode, downgraded when worktree mode has no Git repository.
    mode: WorkspaceMode,
    warning: Option<Message>,
    tab_label: String,
    workspace_label: String,
    /// Worktree branch; `None` outside worktree mode.
    branch: Option<String>,
}

/// `requested` is the mode of the item, not that of the board.
fn resolve_launch<'a>(
    board: &'a Board,
    item: &Item,
    requested: WorkspaceMode,
    tab_label: String,
) -> anyhow::Result<Launch<'a>> {
    let no_repository = || Refusal::NoRepository {
        board: board.slug.clone(),
    };
    let repo_root = board.repo_root.as_deref().ok_or_else(no_repository)?;
    let repo = Path::new(repo_root);
    if !repo.is_dir() {
        let repo = repo_root.to_string();
        return Err(Refusal::RepositoryGone { repo }.into());
    }

    // A worktree needs a Git working tree. Boards may legitimately point at a
    // plain directory (for example a workspace containing several repos), so
    // fall back to the default mode instead of failing the start.
    let mut mode = requested;
    let mut warning = None;
    if mode == WorkspaceMode::Worktree && !is_git_worktree(repo) {
        if item.always_worktree {
            let (key, repo) = (item.key.clone(), repo_root.to_string());
            return Err(Refusal::NeedsWorktree { key, repo }.into());
        }
        mode = WorkspaceMode::default();
        warning = Some(own_warnings::worktree_mode_fallback(
            repo_root,
            mode.as_str(),
        ));
    }

    let workspace_label = match mode {
        WorkspaceMode::Shared => shared_workspace_label(board),
        WorkspaceMode::PerItem | WorkspaceMode::Worktree => tab_label.clone(),
    };
    let branch = match mode {
        WorkspaceMode::Worktree => Some(worktree_branch(board, item)),
        WorkspaceMode::Shared | WorkspaceMode::PerItem => None,
    };
    Ok(Launch {
        repo_root,
        mode,
        warning,
        tab_label,
        workspace_label,
        branch,
    })
}

/// Open the Herdr surface an item's agent runs in for `mode`: a tab in the
/// board's shared workspace, a dedicated workspace, or a worktree workspace.
/// `start_point` is the commit or branch that a new worktree branch is cut from.
#[allow(clippy::too_many_arguments)]
fn create_target(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    item: &Item,
    repo: &Path,
    mode: WorkspaceMode,
    tab_label: &str,
    workspace_label: &str,
    branch: Option<&str>,
    start_point: Option<&str>,
    assignment: Assignment,
) -> anyhow::Result<(StartTarget, Option<Message>)> {
    match mode {
        WorkspaceMode::Shared => create_shared_tab(store, herdr, board, repo, tab_label)
            .map(|target| (target, None))
            .with_context(|| format!("open a tab for {}", item.key)),
        WorkspaceMode::PerItem => {
            let created = herdr
                .workspace_create(repo, workspace_label)
                .with_context(|| format!("create workspace for {}", item.key))?;
            let workspace_id = created.workspace.workspace_id;
            let pane_id = created.root_pane.pane_id;
            let tab_id = created
                .tab
                .map(|tab| tab.tab_id)
                .filter(|tab_id| !tab_id.is_empty())
                .or_else(|| created.root_pane.tab_id.clone());
            if workspace_id.is_empty() || pane_id.is_empty() {
                let _ = herdr.workspace_close(&workspace_id);
                return Err(anyhow!("herdr returned an incomplete workspace/pane id"));
            }
            Ok((
                StartTarget {
                    workspace_id,
                    tab_id,
                    pane_id,
                    worktree_path: None,
                    cleanup: StartCleanup::Workspace,
                },
                None,
            ))
        }
        WorkspaceMode::Worktree => {
            let branch = branch.expect("worktree mode always has a branch");
            worktree_target(
                store,
                herdr,
                board,
                item,
                repo,
                branch,
                start_point,
                workspace_label,
                assignment,
            )
        }
    }
}

/// Open a fresh tab in an existing workspace; the tab is what a failed start
/// closes again.
fn open_tab(
    herdr: &Herdr,
    workspace_id: &str,
    cwd: &Path,
    label: &str,
    worktree_path: Option<String>,
) -> anyhow::Result<StartTarget> {
    let created = herdr
        .tab_create(workspace_id, cwd, label)
        .with_context(|| format!("create tab {label}"))?;
    let tab_id = created.tab.tab_id;
    let pane_id = created.root_pane.pane_id;
    if tab_id.is_empty() || pane_id.is_empty() {
        let _ = herdr.tab_close(&tab_id);
        return Err(anyhow!("herdr returned an incomplete tab/pane id"));
    }
    Ok(StartTarget {
        workspace_id: workspace_id.to_string(),
        tab_id: Some(tab_id),
        pane_id,
        worktree_path,
        cleanup: StartCleanup::Tab,
    })
}

/// What a failed start should close. A worktree checkout is never deleted
/// here: only the Herdr surface is rolled back, so uncommitted work survives.
enum StartCleanup {
    Tab,
    Workspace,
}

/// Ensure the board's shared workspace exists and open one tab in `cwd`.
fn create_shared_tab(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    cwd: &Path,
    label: &str,
) -> anyhow::Result<StartTarget> {
    let repo = repository_or(board, cwd);
    let _opening = hold_workspaces(store, OPENING_LIMIT)?;
    let shared = ensure_shared_workspace(store, herdr, board, repo)?;
    tab_in(herdr, shared, repo, cwd, label, None)
}

/// The repository of the board, which is where its workspaces belong, whatever directory a tab
/// is for.
fn repository_or<'a>(board: &'a Board, cwd: &'a Path) -> &'a Path {
    board.repo_root.as_deref().map_or(cwd, Path::new)
}

/// Open a tab in a workspace in `repo`. If that was opened for it, its empty root tab is used.
fn tab_in(
    herdr: &Herdr,
    place: Place,
    repo: &Path,
    cwd: &Path,
    label: &str,
    worktree_path: Option<String>,
) -> anyhow::Result<StartTarget> {
    // Herdr takes a workspace for that of a worktree if it has no tab anywhere else.
    let Some(root) = place.root_tab.filter(|_| cwd == repo) else {
        return open_tab(herdr, &place.workspace_id, cwd, label, worktree_path);
    };
    let _ = herdr.tab_rename(&root.tab_id, label);
    Ok(StartTarget {
        workspace_id: place.workspace_id,
        tab_id: Some(root.tab_id),
        pane_id: root.pane_id,
        worktree_path,
        cleanup: StartCleanup::Tab,
    })
}

/// Create a tab for something that works on an item besides its agent: the finalizer, the
/// Definition of Done checks, or a command that starts one of the agents. `configured` is the
/// mode of the board.
///
/// It goes to the item's own workspace: that of its worktree, which is opened again if it is
/// closed, or in `per-item` mode the one of its agent. In `worktree` mode, an item without a
/// worktree has none yet, or not any more, and the tab goes to the workspace of the repository.
/// Everything else is in the shared one.
pub(crate) fn create_side_tab(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    item: &Item,
    configured: WorkspaceMode,
    cwd: &Path,
    label: &str,
) -> anyhow::Result<StartTarget> {
    let repo = repository_or(board, cwd);
    let mode = configured.for_item(item);
    // Whatever is on its branch by now is somebody else's.
    let has_lost_worktree = store
        .current_finalize(item.id)?
        .is_some_and(|round| round.is_of_merged_branch());
    {
        let _opening = hold_workspaces(store, OPENING_LIMIT)?;
        let listed = match herdr.worktree_list(repo) {
            Ok(listed) => Some(listed),
            Err(error) if error.is_not_git() || mode != WorkspaceMode::Worktree => None,
            Err(error) => return Err(worktree_list_failure(repo, error)),
        };
        if let Some(listed) = &listed
            && !has_lost_worktree
            && let Some(worktree) = worktree_of(listed, board, item)
        {
            return match own_workspace(store, herdr, listed, worktree)? {
                OwnWorkspace::Open(workspace) => open_tab(herdr, &workspace, cwd, label, None),
                OwnWorkspace::Closed => {
                    let place = repository_workspace(store, herdr, board, repo, listed)?;
                    let target = open_worktree(herdr, &place, repo, &worktree.path, item)?;
                    if let Some(tab) = &target.tab_id {
                        let _ = herdr.tab_rename(tab, label);
                    }
                    Ok(target)
                }
                OwnWorkspace::Occupied => {
                    let place = repository_workspace(store, herdr, board, repo, listed)?;
                    tab_in(herdr, place, repo, cwd, label, None)
                }
            };
        }
        if mode == WorkspaceMode::Worktree
            && let Some(listed) = &listed
        {
            let place = repository_workspace(store, herdr, board, repo, listed)?;
            return tab_in(herdr, place, repo, cwd, label, None);
        }
    }
    if let Some(workspace_id) = item.workspace_id.as_deref()
        && Some(workspace_id) != board.workspace_id.as_deref()
        && store.is_in_this_session(item.id)?
        && let Ok(open) = herdr.workspaces()
        && let mut open = open.workspaces.iter()
        && let Some(workspace) = open.find(|it| it.workspace_id == workspace_id)
        && !is_shared(store, workspace)?
        // It may have closed just now.
        && let Ok(target) = open_tab(herdr, workspace_id, cwd, label, None)
    {
        return Ok(target);
    }
    create_shared_tab(store, herdr, board, cwd, label)
}

/// Open the workspace of an item's worktree, which has none.
fn open_worktree(
    herdr: &Herdr,
    repository: &Place,
    repo: &Path,
    path: &str,
    item: &Item,
) -> anyhow::Result<StartTarget> {
    let opened = herdr
        .worktree_open(repository.parent(repo), path, &item_label(item), false)
        .with_context(|| format!("open worktree {path} for {}", item.key))?;
    target_from_worktree(herdr, opened, Some(path.to_string()))
}

pub(crate) fn close_start_target(herdr: &Herdr, target: &StartTarget) {
    match target.cleanup {
        StartCleanup::Tab => {
            if let Some(tab_id) = target.tab_id.as_deref() {
                let _ = close_tab(herdr, tab_id);
            }
        }
        StartCleanup::Workspace => {
            if !target.workspace_id.is_empty() {
                // Any checkout of the repository leads to its workspace.
                let checkout = target.worktree_path.as_deref().map(Path::new);
                let _ = close_workspace(herdr, &target.workspace_id, checkout);
            }
        }
    }
}

/// An item's worktree is identified by a deterministic branch, so restarts
/// reuse the checkout instead of piling up new ones.
pub(crate) fn worktree_branch(board: &Board, item: &Item) -> String {
    if let Some(branch) = &item.branch {
        return branch.clone();
    }
    format!(
        "scrum/{}/{}",
        branch_component(&board.slug),
        branch_component(&item.key)
    )
}

fn branch_component(value: &str) -> String {
    let mut component = String::with_capacity(value.len());
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            component.push(ch.to_ascii_lowercase());
        } else {
            component.push('-');
        }
    }
    let trimmed = component.trim_matches('-');
    if trimmed.is_empty() {
        "item".to_string()
    } else {
        trimmed.to_string()
    }
}

/// True when `repo` is inside a Git working tree (a bare repository has no
/// working tree, so worktrees cannot be checked out from it).
pub(super) fn is_git_worktree(repo: &Path) -> bool {
    process::output(
        Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["rev-parse", "--is-inside-work-tree"]),
    )
    .map(|output| {
        output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "true"
    })
    .unwrap_or(false)
}

/// Turn Herdr's `not_git_worktree` failure into an actionable message. A board
/// may legitimately point at a plain directory, which cannot host worktrees.
pub(super) fn worktree_list_failure(repo: &Path, error: HerdrError) -> anyhow::Error {
    if error.is_not_git() {
        let repo = repo.display().to_string();
        return Refusal::NotGit { repo }.into();
    }
    anyhow::Error::new(error).context("list herdr worktrees")
}

/// The worktree of an item whose branch exists, which is not where somebody else has that checked
/// out. If it has none yet, Herdr creates one, in the same place as for a start. Its workspace
/// stays open: that is where the item goes on. Returns the warning if the worktree was created
/// again because its directory had been deleted.
pub(super) fn ensure_worktree(
    store: &mut Store,
    board: &Board,
    item: &Item,
    repo: &Path,
) -> anyhow::Result<(PathBuf, Option<Message>)> {
    let branch = worktree_branch(board, item);
    let own = OwnWorktree::of(store, repo, item, &branch)?;
    own.guard(repo, &item.key)?;
    let existing = || item_worktree_path(board, item).filter(|path| path.is_dir());
    if let Some(path) = existing() {
        return Ok((path, None));
    }
    let herdr = Herdr::new();
    let label = item_label(item);
    let (target, warning) = worktree_target(
        store,
        &herdr,
        board,
        item,
        repo,
        &branch,
        None,
        &label,
        Assignment::Start,
    )?;
    if let StartCleanup::Tab = target.cleanup {
        // The workspace was open already, and nobody needs another tab in it.
        close_start_target(&herdr, &target);
    }
    let path =
        existing().ok_or_else(|| anyhow!("Herdr has not created a worktree for {}", item.key))?;
    Ok((path, warning))
}

/// Create, reopen or reuse the worktree workspace for an item. One at a time gets to do
/// that in a repository. Refused if somebody else has the branch checked out: whoever is started
/// would work in their directory. Only a Reviewer may look at what a human does there by hand.
#[allow(clippy::too_many_arguments)]
fn worktree_target(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    item: &Item,
    repo: &Path,
    branch: &str,
    start_point: Option<&str>,
    label: &str,
    assignment: Assignment,
) -> anyhow::Result<(StartTarget, Option<Message>)> {
    let _alone = hold_worktrees(repo, CREATION_LIMIT)?;
    let own = OwnWorktree::of(store, repo, item, branch)?;
    match assignment {
        Assignment::Review => own.guard_review(repo, &item.key)?,
        _ => own.guard(repo, &item.key)?,
    }
    let mut warning = None;
    let mut recovered = None;
    if let BranchCheckout::Deleted { path, locked } = branch_checkout(repo, &own) {
        warning = Some(recreate_deleted_worktree(
            repo, branch, &path, &item.key, locked,
        )?);
        recovered = Some(path);
    }
    let opening = hold_workspaces(store, OPENING_LIMIT)?;
    let listed = match herdr.worktree_list(repo) {
        Ok(listed) => listed,
        Err(error) => {
            return Err(worktree_list_failure(repo, error));
        }
    };
    let on_branch = || {
        let all = listed.worktrees.iter();
        all.filter(|worktree| worktree.branch.as_deref() == Some(branch))
    };
    let existing = on_branch().find(|worktree| own.is_at(Path::new(&worktree.path)));
    if let Some(existing) = existing.or_else(|| on_branch().next()) {
        if !existing.is_linked_worktree {
            return Err(Refusal::InMainCheckout {
                key: item.key.clone(),
                branch: branch.to_string(),
                checkout: existing.path.clone(),
            }
            .into());
        }
        let path = existing.path.clone();
        if !Path::new(&path).is_dir()
            && warning.is_none()
            && let BranchCheckout::Deleted {
                path: registered,
                locked,
            } = branch_checkout(repo, &own)
        {
            warning = Some(recreate_deleted_worktree(
                repo,
                branch,
                &registered,
                &item.key,
                locked,
            )?);
        }
        let cwd = Path::new(&path);
        // An older version has created it.
        if own.is_at(cwd) && store.recorded_worktree(item.id)?.is_none() {
            store.record_worktree(item.id, cwd)?;
        }
        let target = match own_workspace(store, herdr, &listed, existing)? {
            // Reuse the workspace but give this start a fresh shell pane; the
            // previous tab may still hold a finished agent.
            OwnWorkspace::Open(workspace) => {
                open_tab(herdr, &workspace, cwd, label, Some(path.clone()))
                    .with_context(|| format!("open worktree {path} for {}", item.key))
            }
            OwnWorkspace::Closed => {
                let place = repository_workspace(store, herdr, board, repo, &listed)?;
                open_worktree(herdr, &place, repo, &path, item)
            }
            OwnWorkspace::Occupied => {
                let place = repository_workspace(store, herdr, board, repo, &listed)?;
                tab_in(herdr, place, repo, cwd, label, Some(path.clone()))
            }
        };
        return target.map(|target| (target, warning));
    }

    // Herdr may no longer list a worktree whose directory was deleted, but Git still does. A
    // branch whose worktree was removed goes back to the place that the board recorded, also if
    // Herdr creates worktrees somewhere else by now.
    let recovered = match recovered {
        Some(path) => Some(path),
        None => match branch_checkout(repo, &own) {
            BranchCheckout::Worktree(path) => Some(path),
            BranchCheckout::Missing { .. } => match own.recorded_place() {
                Some(path) => {
                    restore_missing_worktree(repo, branch, path)?;
                    Some(path.to_path_buf())
                }
                None => None,
            },
            _ => None,
        },
    };
    let place = repository_workspace(store, herdr, board, repo, &listed)?;
    if let Some(path) = recovered {
        let path = path.display().to_string();
        let target = open_worktree(herdr, &place, repo, &path, item)?;
        return Ok((target, warning));
    }

    // That can take minutes in a large repository, and others only need the lock for a moment.
    // Until then the other lock keeps the workspace of the repository open.
    drop(opening);
    // Herdr checks out a branch that already exists; only a new one has a base.
    let base = start_point.filter(|_| !local_branch_exists(repo, branch));
    let created = herdr
        .worktree_create(place.parent(repo), branch, base, label)
        .with_context(|| format!("create worktree {branch} for {}", item.key))?;
    let mut target = target_from_worktree(herdr, created, None)?;
    // Herdr may not say where it is. Git does, and without symbolic links in the path.
    let path = item_worktree_path(board, item);
    if let Some(path) = path.or_else(|| target.worktree_path.as_ref().map(PathBuf::from)) {
        if target.worktree_path.is_none() {
            target.worktree_path = Some(path.display().to_string());
        }
        store.record_worktree(item.id, &path)?;
    }
    Ok((target, warning))
}

fn target_from_worktree(
    herdr: &Herdr,
    created: crate::herdr::WorktreeCreated,
    path_hint: Option<String>,
) -> anyhow::Result<StartTarget> {
    let workspace_id = created.workspace.workspace_id;
    let pane_id = created
        .root_pane
        .as_ref()
        .map(|pane| pane.pane_id.clone())
        .unwrap_or_default();
    let tab_id = created
        .tab
        .as_ref()
        .map(|tab| tab.tab_id.clone())
        .filter(|tab_id| !tab_id.is_empty())
        .or_else(|| {
            created
                .root_pane
                .as_ref()
                .and_then(|pane| pane.tab_id.clone())
        })
        .filter(|tab_id| !tab_id.is_empty());
    let worktree_path = created
        .worktree
        .map(|worktree| worktree.path)
        .filter(|path| !path.is_empty())
        .or(path_hint);

    if workspace_id.is_empty() || pane_id.is_empty() {
        if !workspace_id.is_empty() {
            let _ = herdr.workspace_close(&workspace_id);
        }
        return Err(anyhow!(
            "herdr returned an incomplete worktree workspace/pane id"
        ));
    }

    Ok(StartTarget {
        workspace_id,
        tab_id,
        pane_id,
        worktree_path,
        cleanup: StartCleanup::Workspace,
    })
}

/// Herdr accepts names of up to 32 characters, and `unique_agent_name` may add
/// `-20`.
const MAX_AGENT_NAME_BASE: usize = 29;

/// The Herdr name of an agent working on `item`: `scrum-<board>-s-12`.
///
/// All boards share one Herdr server and every board has an S-1. Without the
/// board in the name, two starts at the same moment compete for one name, and
/// an item whose agent is gone follows the agent of another board.
pub(crate) fn agent_name_base(role: &str, board: &Board, item: &Item) -> String {
    let key = branch_component(&item.key);
    let mut slug = branch_component(&board.slug);
    let room = MAX_AGENT_NAME_BASE.saturating_sub(role.len() + key.len() + 2);
    if slug != board.slug || slug.len() > room {
        // The id keeps boards apart whose slugs become the same here.
        let id = board.id.to_string();
        let kept = slug.len().min(room.saturating_sub(id.len() + 1));
        slug = format!("{}-{id}", slug[..kept].trim_end_matches('-'));
    }
    format!("{role}-{slug}-{key}")
}

/// Whether nothing says which Base Branch an item has: the only one that could be meant is its own
/// branch.
fn is_own_base_branch(error: &anyhow::Error) -> bool {
    matches!(error.downcast_ref(), Some(Refusal::OwnBaseBranch { .. }))
}

fn linked_agent_alive(store: &mut Store, herdr: &Herdr, item: &Item) -> bool {
    match super::herdr_runs::running_agent(store, herdr, item) {
        Ok(look) => look.same.is_some(),
        Err(_) => true,
    }
}

/// Whether this is the agent that `item` is linked to.
///
/// A pane on record is the better match: an agent can be renamed, while another agent can take
/// its name later.
pub(super) fn is_agent_of(agent: &Agent, item: &Item) -> bool {
    match item.pane_id.as_deref() {
        Some(pane) => agent.pane_id.as_deref() == Some(pane),
        None => item.agent_name.is_some() && agent.name == item.agent_name,
    }
}

pub(crate) fn unique_agent_name(base: &str, herdr: &Herdr) -> anyhow::Result<String> {
    let existing = herdr
        .agents()
        .map(|list| {
            list.agents
                .into_iter()
                .filter_map(|agent| agent.name)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    if !existing.iter().any(|name| name == base) {
        return Ok(base.to_string());
    }

    for suffix in 2..=20 {
        let candidate = format!("{base}-{suffix}");
        if !existing.iter().any(|name| name == &candidate) {
            return Ok(candidate);
        }
    }

    let base = base.to_string();
    Err(Refusal::NoFreeAgentName { base }.into())
}

pub(super) fn item_label(item: &Item) -> String {
    label_of(&item.key, &item.title)
}

/// What the board calls the tab and the workspace of an item.
pub(super) fn label_of(key: &str, title: &str) -> String {
    let mut label = format!("[{key}] {title}");
    if label.chars().count() > 80 {
        label = label.chars().take(77).collect::<String>() + "...";
    }
    label
}

/// Built-in task brief, still without what [`default_prompt_template`] adds. Placeholders are
/// expanded by [`build_prompt_with_dod`].
///
/// `{commit_instructions}` expands to the steps of [`Finish`], which only
/// `worktree` mode has.
pub const DEFAULT_PROMPT_TEMPLATE: &str = "\
You are working on Scrum item {key}: {title}\n\n\
Type: {kind}\n\
Priority: P{priority}\n\
Points: {points}\n\
Repository: {repo_root}\n\n\
Description:\n{description}\n\n\
Acceptance criteria:\n{acceptance}\n\n\
{earlier_work}{rework_reasons}{definition_of_done}\
Instructions:\n\
{steps_instructions}{commit_instructions}- Do not mark the item done yourself.\n\
{report_instructions}";

/// Chinese counterpart of [`DEFAULT_PROMPT_TEMPLATE`].
pub const DEFAULT_PROMPT_TEMPLATE_ZH: &str = "\
你正在处理 Scrum 工作项 {key}：{title}\n\n\
类型：{kind}\n\
优先级：P{priority}\n\
点数：{points}\n\
仓库：{repo_root}\n\n\
描述：\n{description}\n\n\
验收标准：\n{acceptance}\n\n\
{earlier_work}{rework_reasons}{definition_of_done}\
要求：\n\
{steps_instructions}{commit_instructions}- 不要自行把工作项标记为完成。\n\
{report_instructions}";

/// The built-in task brief for a language. It asks for tests if nothing else does. Custom briefs
/// say themselves what to test, so that is no placeholder.
fn default_prompt_template(language: &AgentLanguage, finish: &FinishSteps) -> String {
    let template = if language.is_chinese() {
        DEFAULT_PROMPT_TEMPLATE_ZH
    } else {
        DEFAULT_PROMPT_TEMPLATE
    };
    let commit = "{commit_instructions}";
    template.replace(commit, &format!("{}{commit}", finish.run_tests(language)))
}

const PROMPT_PLACEHOLDERS: &[&str] = &[
    "key",
    "title",
    "kind",
    "priority",
    "points",
    "repo_root",
    "description",
    "acceptance",
    "commit_instructions",
    "earlier_work",
    "rework_reasons",
    "definition_of_done",
    "steps_instructions",
    "report_instructions",
];

/// The steps of [`Finish`] for an agent that works on `item` as `options` say. If it is for a
/// Rework, `unmerged_base` is that of [`NewRework`].
pub(super) fn finish_steps(
    board: &Board,
    item: &Item,
    mode: WorkspaceMode,
    base_branch: Option<&str>,
    unmerged_base: Option<&str>,
    options: &StartOptions,
) -> FinishSteps {
    // Whether a Finalizer merges it is up to the Main Machine, and does not matter here.
    let at_hub = options.hub_base.as_ref().map(|base| format!("hub/{base}"));
    let finish = Finish {
        mode,
        dod: &options.dod,
        merged_into: match (unmerged_base, &at_hub) {
            (Some(base), _) => Some(base),
            (None, Some(base)) => Some(base),
            (None, None) => base_branch.filter(|_| options.finalizer),
        },
        is_merged_first: unmerged_base.is_some(),
    };
    finish.steps(&own_command(), &board.slug, &item.key, &options.language)
}

/// The `{definition_of_done}` section: a heading plus checklist, or empty
/// when no DoD is configured. The checklist has the commands only if the agent runs them itself,
/// and not with the `has_item_check` of [`FinishSteps`].
fn dod_brief_section(dod: &[DodItem], has_item_check: bool, language: &AgentLanguage) -> String {
    if dod.is_empty() {
        return String::new();
    }
    let checklist = match has_item_check {
        true => crate::domain::dod::checklist_for_item_check(dod, language.is_chinese()),
        false => crate::domain::dod::checklist(dod, language.is_chinese()),
    };
    if language.is_chinese() {
        format!("完成定义（报告完成前每一项都必须满足）：\n{checklist}\n")
    } else {
        format!(
            "Definition of Done (every entry must hold before you report completion):\n{checklist}\n"
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn build_prompt_with_dod(
    item: &Item,
    board_slug: &str,
    repo_root: &str,
    template: &str,
    finish: &FinishSteps,
    language: &AgentLanguage,
    dod: &[DodItem],
    earlier_work: &str,
    rework_section: &str,
    report_steps: &str,
    agent_test_max_mins: u64,
) -> String {
    let none = if language.is_chinese() {
        "（无）"
    } else {
        "(none)"
    };
    let points = item
        .points
        .map(|points| points.to_string())
        .unwrap_or_else(|| none.to_string());
    let report = report_instructions(
        &own_command(),
        board_slug,
        &item.key,
        language,
        agent_test_max_mins,
    );
    let dod_section = dod_brief_section(dod, finish.has_item_check, language);
    let values = [
        ("key", item.key.clone()),
        ("title", item.title.clone()),
        ("kind", item.kind.as_str().to_string()),
        ("priority", item.priority.to_string()),
        ("points", points),
        ("repo_root", repo_root.to_string()),
        (
            "description",
            item.description.clone().unwrap_or_else(|| none.to_string()),
        ),
        (
            "acceptance",
            item.acceptance.clone().unwrap_or_else(|| none.to_string()),
        ),
        ("commit_instructions", finish.steps.concat()),
        ("earlier_work", earlier_work.to_string()),
        ("rework_reasons", rework_section.to_string()),
        ("definition_of_done", dod_section.clone()),
        ("steps_instructions", report_steps.to_string()),
        ("report_instructions", report.clone()),
    ];
    let mut prompt = expand_prompt_template(template, &values);
    // An agent that does not know what is there begins from scratch, and the reasons are what a
    // new one is started for. So a custom brief that omits these placeholders still carries them.
    for section in [earlier_work, rework_section] {
        if !prompt.contains(section.trim_end()) {
            prompt.push_str("\n\n");
            prompt.push_str(section);
        }
    }
    // Like the commit step, the DoD is part of the contract: a custom brief
    // that omits the placeholder still carries it.
    if !dod_section.is_empty() && !prompt.contains(dod_section.trim_end()) {
        prompt.push('\n');
        prompt.push_str(&dod_section);
    }
    // A custom brief is otherwise authoritative, but dropping the commit step
    // in worktree mode would make the item impossible to review or merge, and
    // without the others its checks run twice. The check is on the expanded
    // prompt so placing the placeholder (or writing the exact instruction)
    // never duplicates one.
    let left_out = finish.steps.iter().filter(|step| !prompt.contains(*step));
    let left_out: String = left_out.map(String::as_str).collect();
    if !left_out.is_empty() {
        prompt.push_str(if language.is_chinese() {
            "\n提交要求：\n"
        } else {
            "\nCommit requirement:\n"
        });
        prompt.push_str(&left_out);
    }
    // Nobody else can say how far the agent has come.
    if !prompt.contains(report_steps) {
        prompt.push_str(if language.is_chinese() {
            "\n步骤：\n"
        } else {
            "\nSteps:\n"
        });
        prompt.push_str(report_steps);
    }
    // Without these steps the board could not tell a finished agent from one
    // that stopped to ask a question.
    if !prompt.contains(&report) {
        prompt.push_str(if language.is_chinese() {
            "\n报告要求：\n"
        } else {
            "\nReporting:\n"
        });
        prompt.push_str(&report);
    }
    if let Some(directive) = language.reply_directive() {
        prompt.push_str("\n\n");
        prompt.push_str(&directive);
    }
    prompt
}

/// Expand `{name}` placeholders in one pass. Unknown placeholders are kept
/// verbatim so a typo is visible instead of silently disappearing.
pub(super) fn expand_prompt_template(template: &str, values: &[(&str, String)]) -> String {
    let mut output = String::with_capacity(template.len());
    let mut rest = template;

    while let Some(start) = rest.find('{') {
        output.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            output.push('{');
            rest = after;
            continue;
        };
        let name = &after[..end];
        match values.iter().find(|(key, _)| *key == name) {
            Some((_, value)) => {
                output.push_str(value);
                rest = &after[end + 1..];
            }
            None => {
                output.push('{');
                rest = after;
            }
        }
    }

    output.push_str(rest);
    output
}

/// Placeholder names in `template` that [`build_prompt_with_dod`] does not expand.
pub fn unknown_prompt_placeholders(template: &str) -> Vec<String> {
    let mut unknown = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            break;
        };
        let name = &after[..end];
        if !name.is_empty()
            && !PROMPT_PLACEHOLDERS.contains(&name)
            && !unknown.iter().any(|seen| seen == name)
        {
            unknown.push(name.to_string());
        }
        rest = &after[end + 1..];
    }
    unknown
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::slice;

    use crate::config::TEST_HERDR_BIN;
    use crate::domain::{EditedField, Item, ItemKind, ReworkBy};
    use crate::service::bundle::tests::{branches, identify, shell};
    use crate::service::finish_steps::tests::assert_said_once;
    use crate::test_fake::write_fake;

    fn item() -> Item {
        Item {
            id: 1,
            board_id: 1,
            key: "S-12".to_string(),
            kind: ItemKind::Task,
            title: "Fix login timeout".to_string(),
            description: Some("Session expires too early.".to_string()),
            acceptance: Some("Users stay signed in for 24h.".to_string()),
            status: Status::Ready,
            priority: 2,
            points: Some(3),
            difficulty: None,
            sprint_id: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            blocked_by: None,
            labels: vec![],
            external_ref: None,
            created_at: "2026-12-10T00:00:00Z".to_string(),
            updated_at: "2026-12-10T00:00:00Z".to_string(),
            completed_at: None,
            archived_at: None,
            rank: 0,
            parent_id: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            awaiting_agent_work: false,
            waiting: None,
            base_branch: None,
            goal_item: false,
            machine: None,
            always_worktree: false,
            branch: None,
        }
    }

    fn build_prompt(
        item: &Item,
        repo_root: &str,
        template: &str,
        mode: WorkspaceMode,
        language: &AgentLanguage,
    ) -> String {
        let options = StartOptions {
            language: language.clone(),
            ..StartOptions::default()
        };
        let steps = finish_steps(&board(), item, mode, None, None, &options);
        let report_steps = steps_instructions(&board(), item, Round::New, &options);
        build_prompt_with_dod(
            item,
            "demo",
            repo_root,
            template,
            &steps,
            language,
            &[],
            "",
            "",
            &report_steps,
            crate::config::DEFAULT_AGENT_TEST_MAX_MINS,
        )
    }

    #[test]
    fn prompt_contains_item_and_human_gate() {
        let prompt = build_prompt(
            &item(),
            "/tmp/repo",
            DEFAULT_PROMPT_TEMPLATE,
            WorkspaceMode::Shared,
            &AgentLanguage::English,
        );
        assert!(prompt.contains("S-12"));
        assert!(prompt.contains("Fix login timeout"));
        assert!(prompt.contains("Users stay signed in for 24h."));
        assert!(prompt.contains("Do not mark the item done yourself"));
        // Shared/per-item review reads the working tree, so no commit step.
        assert!(!prompt.contains("Commit the completed work"));
    }

    #[test]
    fn chinese_prompt_uses_the_localized_template_and_directive() {
        let prompt = build_prompt(
            &item(),
            "/tmp/repo",
            DEFAULT_PROMPT_TEMPLATE_ZH,
            WorkspaceMode::Worktree,
            &AgentLanguage::Chinese,
        );
        assert!(prompt.contains("你正在处理 Scrum 工作项 S-12"));
        assert!(prompt.contains("不要自行把工作项标记为完成"));
        assert!(prompt.contains("只暂存属于该工作项的文件"));
        assert!(prompt.contains("请使用简体中文"));
    }

    #[test]
    fn custom_brief_in_chinese_gets_the_language_directive() {
        let prompt = build_prompt(
            &item(),
            "/repo",
            "处理 {key}",
            WorkspaceMode::Shared,
            &AgentLanguage::Chinese,
        );
        assert!(prompt.starts_with("处理 S-12"));
        assert!(prompt.contains("请使用简体中文"));
    }

    #[test]
    fn unsupported_language_keeps_the_english_brief_with_a_directive() {
        let language = AgentLanguage::Other("Japanese".to_string());
        let prompt = build_prompt(
            &item(),
            "/repo",
            DEFAULT_PROMPT_TEMPLATE,
            WorkspaceMode::Shared,
            &language,
        );
        assert!(prompt.contains("You are working on Scrum item"));
        assert!(prompt.contains("Use Japanese"));
    }

    #[test]
    fn worktree_prompt_requires_a_commit() {
        let prompt = build_prompt(
            &item(),
            "/tmp/repo",
            DEFAULT_PROMPT_TEMPLATE,
            WorkspaceMode::Worktree,
            &AgentLanguage::English,
        );
        assert!(prompt.contains("Commit the completed work on the item's branch"));
    }

    #[test]
    fn worktree_custom_brief_still_gets_the_commit_step() {
        let prompt = build_prompt(
            &item(),
            "/repo",
            "Do the thing for {key}",
            WorkspaceMode::Worktree,
            &AgentLanguage::English,
        );
        assert!(prompt.contains("Do the thing for S-12"));
        assert_eq!(prompt.matches("Commit the completed work").count(), 1);
        assert!(prompt.contains("Commit requirement:"));
    }

    #[test]
    fn a_custom_brief_can_place_the_commit_step_without_duplication() {
        let prompt = build_prompt(
            &item(),
            "/repo",
            "Do {key}.\n{commit_instructions}Then report.",
            WorkspaceMode::Worktree,
            &AgentLanguage::English,
        );
        assert_eq!(prompt.matches("Commit the completed work").count(), 1);
        assert!(!prompt.contains("Commit requirement:"));
    }

    /// Whatever a template has of the steps already is not said twice.
    #[test]
    fn every_worktree_brief_has_each_step_before_the_report_once() {
        for language in [AgentLanguage::English, AgentLanguage::Chinese] {
            let options = StartOptions {
                language: language.clone(),
                dod: vec![DodItem {
                    text: "tests pass".to_string(),
                    check: Some("cargo test".to_string()),
                }],
                finalizer: true,
                ..StartOptions::default()
            };
            let steps = |mode| finish_steps(&board(), &item(), mode, Some("main"), None, &options);
            let worktree = steps(WorkspaceMode::Worktree);
            assert_eq!(worktree.steps.len(), 4);
            let written_out = format!("Do {{key}}.\n{}", worktree.steps[1]);
            let built_in = default_prompt_template(&language, &worktree);
            let placed = "Do {key}.\n{commit_instructions}";
            for template in [&built_in, placed, "Do {key}.", &written_out] {
                let brief = |steps: &FinishSteps| {
                    let (item, dod) = (item(), &options.dod);
                    build_prompt_with_dod(
                        &item,
                        "demo",
                        "/repo",
                        template,
                        steps,
                        &language,
                        dod,
                        "",
                        "",
                        "",
                        crate::config::DEFAULT_AGENT_TEST_MAX_MINS,
                    )
                };
                let prompt = brief(&worktree);
                for step in &worktree.steps {
                    assert_eq!(prompt.matches(step).count(), 1, "{step} in {prompt}");
                }
                let shared = brief(&steps(WorkspaceMode::Shared));
                assert!(!shared.contains("item check S-12"), "{shared}");
            }
        }
    }

    /// Where `item check` runs the checks, their commands are of no use to the agent, and it has
    /// been told already what to test.
    #[test]
    fn a_brief_has_the_commands_and_the_rules_about_tests_only_where_they_are_needed() {
        let rework = Rework {
            at: "2026-12-20T10:00:00Z".to_string(),
            by: ReworkBy::AutomaticReview,
            reason: "a conflict".to_string(),
            kind: None,
            agent_kind: None,
        };
        let entry = |text: &str, check: Option<&str>| DodItem {
            text: text.to_string(),
            check: check.map(str::to_string),
        };
        for (language, by_item_check, by_hand) in [
            (
                AgentLanguage::English,
                "- [ ] all green (checked by `item check`)\n- [ ] docs\n",
                "- [ ] all green (verified by `make test`)\n- [ ] docs\n",
            ),
            (
                AgentLanguage::Chinese,
                "- [ ] all green（由 `item check` 校验）\n- [ ] docs\n",
                "- [ ] all green（校验命令：`make test`）\n- [ ] docs\n",
            ),
        ] {
            let brief = |mode, check, unmerged_base: Option<&str>, custom: Option<&str>| {
                let options = StartOptions {
                    language: language.clone(),
                    dod: vec![entry("all green", check), entry("docs", None)],
                    finalizer: true,
                    ..StartOptions::default()
                };
                let (board, item) = (board(), item());
                let base = Some("main");
                let finish = finish_steps(&board, &item, mode, base, unmerged_base, &options);
                let reworks = match unmerged_base {
                    Some(_) => std::slice::from_ref(&rework),
                    None => &[],
                };
                let checked = finish.has_item_check;
                let reworks = rework_brief_section(reworks, unmerged_base, checked, &language);
                let built_in = default_prompt_template(&language, &finish);
                let (template, dod) = (custom.unwrap_or(&built_in), &options.dod);
                build_prompt_with_dod(
                    &item,
                    "demo",
                    "/repo",
                    template,
                    &finish,
                    &language,
                    dod,
                    "",
                    &reworks,
                    "",
                    crate::config::DEFAULT_AGENT_TEST_MAX_MINS,
                )
            };
            let check = Some("make test");
            for unmerged_base in [None, Some("main")] {
                let worktree = brief(WorkspaceMode::Worktree, check, unmerged_base, None);
                assert!(worktree.contains(by_item_check), "{worktree}");
                assert!(!worktree.contains("make test"), "{worktree}");
                assert_said_once(&worktree, true);
                let merges = worktree.matches("`git merge main`").count();
                assert_eq!(merges, 1, "{worktree}");

                let unchecked = brief(WorkspaceMode::Worktree, None, unmerged_base, None);
                assert!(unchecked.contains("- [ ] all green\n"), "{unchecked}");
                assert_said_once(&unchecked, false);
            }
            for mode in [WorkspaceMode::Shared, WorkspaceMode::PerItem] {
                let own = brief(mode, check, None, None);
                assert!(own.contains(by_hand), "{own}");
                assert_said_once(&own, false);
            }

            // A custom brief gets the same list, and nothing about tests that it has left out.
            let custom = Some("Do {key}.");
            let worktree = brief(WorkspaceMode::Worktree, check, None, custom);
            assert_eq!(worktree.matches(by_item_check).count(), 1, "{worktree}");
            assert_said_once(&worktree, true);
            let shared = brief(WorkspaceMode::Shared, check, None, custom);
            assert_eq!(shared.matches(by_hand).count(), 1, "{shared}");
            for asked in ["relevant tests", "运行相关测试"] {
                assert!(!shared.contains(asked), "{shared}");
            }
        }
    }

    /// The Rework after a failed merge asks for that merge itself, here and on another machine.
    #[test]
    fn after_a_failed_merge_the_steps_do_not_ask_for_another_one() {
        for language in [AgentLanguage::English, AgentLanguage::Chinese] {
            for (hub_base, base) in [(None, "main"), (Some("main"), "hub/main")] {
                let options = StartOptions {
                    language: language.clone(),
                    dod: vec![DodItem {
                        text: "tests pass".to_string(),
                        check: Some("cargo test".to_string()),
                    }],
                    finalizer: hub_base.is_none(),
                    hub_base: hub_base.map(str::to_string),
                    ..StartOptions::default()
                };
                let steps = |unmerged_base| {
                    let (board, item, mode) = (board(), item(), WorkspaceMode::Worktree);
                    finish_steps(&board, &item, mode, Some("main"), unmerged_base, &options)
                };
                let mut usual = steps(None).steps;
                let merge = usual.remove(2);
                assert!(merge.contains(&format!("`git merge {base}`")), "{merge}");
                assert!(usual[2].contains(&format!("`{base}`")), "{usual:?}");
                assert_eq!(steps(Some(base)).steps, usual);
            }
        }
    }

    #[test]
    fn every_brief_says_once_how_to_report() {
        let command = "--board demo item move S-12 review --summary";
        for (template, appended) in [
            (DEFAULT_PROMPT_TEMPLATE, false),
            ("Do {key}.\n{report_instructions}Thanks.", false),
            ("Do {key}.", true),
        ] {
            let prompt = build_prompt(
                &item(),
                "/repo",
                template,
                WorkspaceMode::Shared,
                &AgentLanguage::English,
            );
            assert_eq!(prompt.matches(command).count(), 1, "{prompt}");
            assert_eq!(prompt.contains("\nReporting:\n"), appended, "{prompt}");
        }
        let zh = build_prompt(
            &item(),
            "/repo",
            DEFAULT_PROMPT_TEMPLATE_ZH,
            WorkspaceMode::Shared,
            &AgentLanguage::Chinese,
        );
        assert_eq!(zh.matches(command).count(), 1, "{zh}");
        assert!(!zh.contains("报告要求"), "{zh}");
    }

    #[test]
    fn every_brief_says_once_how_to_report_steps() {
        for (language, heading) in [
            (AgentLanguage::English, "\nSteps:\n"),
            (AgentLanguage::Chinese, "\n步骤：\n"),
        ] {
            let built_in = default_prompt_template(&language, &FinishSteps::default());
            for (template, appended) in [
                (built_in.as_str(), false),
                ("Do {key}.\n{steps_instructions}Thanks.", false),
                ("Do {key}.", true),
            ] {
                let brief = |hub_base: Option<&str>| {
                    let options = StartOptions {
                        language: language.clone(),
                        hub_base: hub_base.map(str::to_string),
                        ..StartOptions::default()
                    };
                    let steps = steps_instructions(&board(), &item(), Round::New, &options);
                    build_prompt_with_dod(
                        &item(),
                        "demo",
                        "/repo",
                        template,
                        &FinishSteps::default(),
                        &language,
                        &[],
                        "",
                        "",
                        &steps,
                        crate::config::DEFAULT_AGENT_TEST_MAX_MINS,
                    )
                };
                let prompt = brief(None);
                let command = "--board herdr-scrum item steps S-12 0/N\n";
                assert_eq!(prompt.matches(command).count(), 1, "{prompt}");
                assert_eq!(prompt.contains(heading), appended, "{prompt}");
                let report = prompt.find("item move S-12 review").expect("the report");
                assert!(prompt.find(command) < Some(report), "{prompt}");

                // The Main Machine is told about them.
                let from_another_machine = brief(Some("main"));
                assert_eq!(from_another_machine, prompt);
            }
        }
        assert!(unknown_prompt_placeholders("{steps_instructions}").is_empty());
    }

    #[test]
    fn shared_custom_brief_gets_no_commit_step() {
        let prompt = build_prompt(
            &item(),
            "/repo",
            "Do the thing for {key}",
            WorkspaceMode::Shared,
            &AgentLanguage::English,
        );
        assert!(!prompt.contains("Commit the completed work"));
        assert!(!prompt.contains("Commit requirement:"));
    }

    #[test]
    fn custom_template_expands_every_placeholder() {
        let template =
            "{key}|{title}|{kind}|{priority}|{points}|{repo_root}|{description}|{acceptance}";
        let prompt = build_prompt(
            &item(),
            "/repo",
            template,
            WorkspaceMode::Shared,
            &AgentLanguage::English,
        );
        assert_eq!(
            prompt.lines().next(),
            Some(
                "S-12|Fix login timeout|task|2|3|/repo|Session expires too early.|Users stay signed in for 24h."
            )
        );
    }

    #[test]
    fn the_review_brief_carries_the_checks_and_what_a_rejection_does() {
        let result = |text: &str, passed: bool| DodCheckResult {
            text: text.to_string(),
            command: format!("run {text}"),
            passed,
            exit_code: Some(i32::from(!passed)),
            output: "the cause".to_string(),
            commit: None,
            machine: None,
        };
        let round = CheckRound {
            id: 1,
            item_id: 1,
            state: CheckState::Failed,
            requested_at: "2026-12-26T00:00:00Z".to_string(),
            opened_at: None,
            workspace_id: None,
            tab_id: None,
            commit: Some("0123456789".to_string()),
            note: None,
            finished_at: None,
            ahead: None,
        };
        let checks = (round, vec![result("lint", true), result("tests", false)]);
        for (language, heading, passed, failed, by_hand, automatic) in [
            (
                AgentLanguage::English,
                "What the checks found on commit 0123456:\n",
                "- lint: passed (`run lint`)\n",
                "- tests: `run tests` failed with exit code 1\n    the cause\n",
                "a human decides the next move",
                "Automatic Review returns the item for Rework",
            ),
            (
                AgentLanguage::Chinese,
                "herdr-scrum 在提交 0123456 上运行校验命令的结果：\n",
                "- lint：通过（`run lint`）\n",
                "- tests：`run tests` 以退出码 1 失败\n    the cause\n",
                "由人决定下一步",
                "自动审核（Automatic Review）会把工作项直接退回返工（Rework）",
            ),
        ] {
            let brief = |checks, automatic: bool| {
                let record = ReviewRecord {
                    checks,
                    ..ReviewRecord::default()
                };
                let options = ReviewOptions {
                    language: language.clone(),
                    auto_review: automatic.then_some(1),
                    ..ReviewOptions::default()
                };
                let (item, base) = (item(), Some("main"));
                build_review_prompt(
                    &item, &record, "/repo", "demo", "token", base, base, &options,
                )
            };
            let asked = brief(Some(checks.clone()), true);
            for part in [heading, passed, failed, automatic] {
                assert!(asked.contains(part), "{part} in {asked}");
            }
            assert!(!asked.contains(by_hand), "{asked}");

            let plain = brief(None, false);
            assert!(plain.contains(by_hand), "{plain}");
            assert!(!plain.contains(heading), "{plain}");
            assert!(!plain.contains(automatic), "{plain}");
        }
    }

    #[test]
    fn the_review_brief_says_what_an_approval_does() {
        for (language, human, unseen, merged, done) in [
            (
                AgentLanguage::English,
                "for a human to accept",
                "Nobody looks at the item again",
                "merged into its Base Branch",
                "goes to Done",
            ),
            (
                AgentLanguage::Chinese,
                "等待人工接受",
                "没有人会再看一遍",
                "直接合并到它的基础分支",
                "直接进入 Done",
            ),
        ] {
            let brief = |auto_done, finalizer, branch: Option<&str>| {
                let options = ReviewOptions {
                    language: language.clone(),
                    auto_done,
                    finalizer,
                    ..ReviewOptions::default()
                };
                build_review_prompt(
                    &item(),
                    &ReviewRecord::default(),
                    "/repo",
                    "demo",
                    "token",
                    branch,
                    branch.and(Some("main")),
                    &options,
                )
            };
            let branch = Some("scrum/demo/s-12");
            for (prompt, wanted) in [
                (brief(false, true, branch), [true, false, false, false]),
                (brief(true, true, branch), [false, true, true, false]),
                // Nobody merges, or the work is on the Base Branch already.
                (brief(true, false, branch), [false, true, false, true]),
                (brief(true, true, None), [false, true, false, true]),
            ] {
                let has = [human, unseen, merged, done].map(|part| prompt.contains(part));
                assert_eq!(has, wanted, "{prompt}");
            }
        }
    }

    #[test]
    fn the_review_brief_says_what_is_worth_a_rejection() {
        for (language, bar, evidence, uncommitted, suggestion, not_then, same_bar) in [
            (
                AgentLanguage::English,
                "\n\nThe bar for a rejection:\n",
                "- Evidence for the points above is missing.",
                "- The implementation depends on uncommitted changes.\n",
                "with `--follow-up \"...\"`, once for each",
                "no suggestions, and no `--follow-up`.",
                "The bar for a rejection stays the same: missing evidence is still a reason",
            ),
            (
                AgentLanguage::Chinese,
                "\n\n驳回的门槛：\n",
                "- 缺少证据，",
                "- 实现依赖没有提交的改动。\n",
                "用 `--follow-up \"...\"` 记下来，每条一个",
                "不写建议，也不能用 `--follow-up`。",
                "驳回的门槛不变：缺少证据仍然要驳回",
            ),
        ] {
            let brief = |auto_done, branch: Option<&str>| {
                let options = ReviewOptions {
                    language: language.clone(),
                    auto_done,
                    ..ReviewOptions::default()
                };
                let record = ReviewRecord::default();
                build_review_prompt(
                    &item(),
                    &record,
                    "/repo",
                    "demo",
                    "token",
                    branch,
                    branch.and(Some("main")),
                    &options,
                )
            };
            let branch = Some("scrum/demo/s-12");
            for auto_done in [false, true] {
                let prompt = brief(auto_done, branch);
                for part in [bar, evidence, uncommitted, suggestion] {
                    assert_eq!(prompt.matches(part).count(), 1, "{part}: {prompt}");
                }
                // Only an approval can leave them.
                assert!(prompt.contains(not_then), "{prompt}");
                assert_eq!(prompt.contains(same_bar), auto_done, "{prompt}");
                assert!(!prompt.contains("any doubt"), "{prompt}");
                assert!(!prompt.contains("还有疑问"), "{prompt}");
                // Nobody has returned it yet.
                assert!(!prompt.contains("（Rework）：这个工作项"), "{prompt}");
                assert!(!prompt.contains("Rework: this item"), "{prompt}");
            }
            // Agents are not told to commit there.
            let shared = brief(false, None);
            assert!(shared.contains(bar), "{shared}");
            assert!(!shared.contains(uncommitted), "{shared}");
        }
    }

    #[test]
    fn the_review_brief_leaves_conflicts_with_the_base_branch_to_a_finalizer() {
        for (language, rule) in [
            (
                AgentLanguage::English,
                "\nA conflict with the Base Branch, being behind it and lacking its new commits are \
                 no reasons to reject, and you do not have to try the merge: once the item is \
                 accepted, the Finalizer merges the Base Branch into the item's branch,",
            ),
            (
                AgentLanguage::Chinese,
                "\n和基础分支有冲突、落后于基础分支、缺少那里的新提交，都不是驳回的理由，\
                 也不用为此试着合并：工作项被接受之后，收尾 Agent（Finalizer）会把基础分支合入",
            ),
        ] {
            let brief = |finalizer, auto_done, branch: Option<&str>| {
                let options = ReviewOptions {
                    language: language.clone(),
                    auto_done,
                    finalizer,
                    ..ReviewOptions::default()
                };
                build_review_prompt(
                    &item(),
                    &ReviewRecord::default(),
                    "/repo",
                    "demo",
                    "token",
                    branch,
                    branch.and(Some("main")),
                    &options,
                )
            };
            let branch = Some("scrum/demo/s-12");
            // Whoever accepts the item, the Finalizer comes after that.
            for auto_done in [false, true] {
                let merged = brief(true, auto_done, branch);
                assert_eq!(merged.matches(rule).count(), 1, "{merged}");
                // Nobody would resolve the conflict, or there is no branch to merge.
                for other in [
                    brief(false, auto_done, branch),
                    brief(true, auto_done, None),
                    brief(false, auto_done, None),
                ] {
                    assert!(!other.contains(rule), "{other}");
                    assert!(!other.contains("Finalizer"), "{other}");
                }
            }
        }
    }

    #[test]
    fn the_review_brief_after_a_rework_starts_with_the_reasons_for_it() {
        let rework = |by, reason: &str| Rework {
            at: "2026-12-20T10:00:00Z".to_string(),
            by,
            reason: reason.to_string(),
            kind: None,
            agent_kind: None,
        };
        for (language, unresolved, parts) in [
            (
                AgentLanguage::English,
                "\n- A reason above that a human gave is not resolved.\n",
                [
                    "\n\nRework: this item was returned from Review 2 times,",
                    "\n\n1. 2026-12-20T10:00:00Z, by Automatic Review:\nno tests\nfor {key}\n",
                    "\n\n2. 2026-12-20T10:00:00Z, by a human:\nno docs\n",
                    "\n\nCheck first whether each of these reasons is resolved",
                    "only if it reaches the bar.\n\nYou are the independent reviewer.",
                    "\n\nThe bar for a rejection:\n",
                ],
            ),
            (
                AgentLanguage::Chinese,
                "\n- 上面由人工退回的原因没有解决。\n",
                [
                    "\n\n返工（Rework）：这个工作项已从 Review 退回 2 次，",
                    "\n\n1. 2026-12-20T10:00:00Z，由自动审核（Automatic Review）退回：\nno tests\nfor {key}\n",
                    "\n\n2. 2026-12-20T10:00:00Z，由人工退回：\nno docs\n",
                    "\n\n先逐条核对这些原因是否已经解决",
                    "达到门槛才提出。\n\n你是一名独立审核者。",
                    "\n\n驳回的门槛：\n",
                ],
            ),
        ] {
            let options = ReviewOptions {
                language,
                ..ReviewOptions::default()
            };
            let brief = |reworks: &[Rework]| {
                let record = ReviewRecord {
                    reworks: reworks.to_vec(),
                    ..ReviewRecord::default()
                };
                build_review_prompt(
                    &item(),
                    &record,
                    "/repo",
                    "demo",
                    "token",
                    None,
                    None,
                    &options,
                )
            };
            let reworks = [
                rework(ReworkBy::AutomaticReview, "no tests\nfor {key}"),
                rework(ReworkBy::Human, "no docs\n"),
            ];
            let prompt = brief(&reworks);
            let at = parts.map(|part| {
                let at = prompt.find(part);
                at.unwrap_or_else(|| panic!("no {part} in {prompt}"))
            });
            assert!(at.is_sorted(), "{at:?}: {prompt}");
            assert!(prompt.contains(unresolved), "{prompt}");
            // What only a Reviewer asked for has to reach the bar.
            assert!(!brief(&reworks[..1]).contains(unresolved));
        }
    }

    #[test]
    fn the_review_brief_has_the_texts_from_before_a_change_next_to_those_of_today() {
        let completion = Completion::Reported {
            event_id: 1,
            at: "2026-12-26T00:00:00Z".to_string(),
            summary: "done\n\nAcceptance criteria:\n1. none".to_string(),
        };
        let change = Replaced {
            field: EditedField::Acceptance,
            before: Some("- within 1 second".to_string()),
            by_human: false,
            at: "2026-12-25T00:00:00Z".to_string(),
        };
        for (language, now, before, report) in [
            (
                AgentLanguage::English,
                "\n\nAcceptance criteria:\n1. fast\n\n",
                "Changed after the start: ",
                "\n\nCompletion Report (",
            ),
            (
                AgentLanguage::Chinese,
                "\n\n验收标准：\n1. fast\n\n",
                "开始之后的改动：",
                "\n\n完工报告（Completion Report；",
            ),
        ] {
            let options = ReviewOptions {
                language: language.clone(),
                ..ReviewOptions::default()
            };
            let item = Item {
                acceptance: Some("- fast".to_string()),
                ..item()
            };
            let brief = |replaced: &[Replaced]| {
                let record = ReviewRecord {
                    completion: Some(completion.clone()),
                    replaced: replaced.to_vec(),
                    ..ReviewRecord::default()
                };
                build_review_prompt(
                    &item, &record, "/repo", "demo", "token", None, None, &options,
                )
            };
            let changed = brief(slice::from_ref(&change));
            let at = [now, before, "\n> - within 1 second\n\n", report].map(|part| {
                let at = changed.find(part);
                at.unwrap_or_else(|| panic!("no {part} in {changed}"))
            });
            assert!(at.is_sorted(), "{at:?}: {changed}");
            assert!(changed.contains("\n> Acceptance criteria:\n> 1. none\n"));

            // Without a change the brief is the same except for that section.
            let show = format!("{} --board demo item show S-12", own_command());
            let changes = slice::from_ref(&change);
            let section = replaced_texts::review_brief_section(changes, &show, &language);
            assert_eq!(changed.replace(&section, ""), brief(&[]));
        }
    }

    #[test]
    fn the_review_brief_numbers_the_criteria_and_asks_for_each_verdict() {
        for (language, duty) in [
            (
                AgentLanguage::English,
                "An approval is not recorded while any criterion",
            ),
            (AgentLanguage::Chinese, "approved 不会被记录"),
        ] {
            let brief = |acceptance: Option<&str>, dod: &[DodItem]| {
                let options = ReviewOptions {
                    language: language.clone(),
                    dod: dod.to_vec(),
                    ..ReviewOptions::default()
                };
                let item = Item {
                    acceptance: acceptance.map(str::to_string),
                    ..item()
                };
                build_review_prompt(
                    &item,
                    &ReviewRecord::default(),
                    "/repo",
                    "demo",
                    "token",
                    None,
                    None,
                    &options,
                )
            };
            let dod = [DodItem {
                text: "Docs".to_string(),
                check: None,
            }];

            let both = brief(Some("- fast\n- safe"), &dod);
            assert!(both.contains("\n1. fast\n2. safe\n"), "{both}");
            assert!(both.contains(duty), "{both}");
            assert!(
                both.contains(
                    r#"--criteria-json '[{"index":1,"met":true,"note":"..."},{"index":2,"met":true,"note":"..."}]'"#
                ),
                "{both}"
            );
            // Both verdict commands name what they need.
            let flags = "\"...\" --criteria-json '[...]' --dod-json '[...]' --token token";
            assert_eq!(both.matches(flags).count(), 2, "{both}");

            let neither = brief(None, &[]);
            assert!(!neither.contains("-json"), "{neither}");
            assert_eq!(neither.matches("\"...\" --token token").count(), 2);
        }
    }

    /// Nearly no Reviewer reads the skill, so what it has to know is in its brief.
    #[test]
    fn the_review_brief_has_each_rule_once() {
        for (language, rules, check_criteria, dropped) in [
            (
                AgentLanguage::English,
                [
                    "Do not modify code, commit or push, and do not move, accept or return the item.",
                    "Go on within a minute after it has ended.",
                    "If you cannot complete the review, do not just stop,",
                    "no pending review or that the token does not match",
                    "Never print or share the token;",
                ],
                "- Check the implementation against every acceptance criterion.\n",
                ["final message", "The item is in Review"],
            ),
            (
                AgentLanguage::Chinese,
                [
                    "不要修改代码、提交、推送，也不要移动、接受或退回工作项。",
                    "它结束后，你要在一分钟内继续。",
                    "如果无法完成审核，不要直接停下",
                    "没有待处理的审核（no pending review），或者 token 不符",
                    "绝不要打印或分享 token；",
                ],
                "- 对照每条验收标准检查实现。\n",
                ["最终消息", "处于 Review 状态"],
            ),
        ] {
            let options = ReviewOptions {
                language,
                ..ReviewOptions::default()
            };
            for acceptance in [Some("- fast\n- safe"), None] {
                let item = Item {
                    acceptance: acceptance.map(str::to_string),
                    ..item()
                };
                let (record, base) = (ReviewRecord::default(), Some("main"));
                let brief = build_review_prompt(
                    &item, &record, "/repo", "demo", "token", base, base, &options,
                );
                for rule in rules {
                    assert_eq!(brief.matches(rule).count(), 1, "{rule}: {brief}");
                }
                for part in dropped {
                    assert!(!brief.contains(part), "{part}: {brief}");
                }
                // With criteria, they have a section of their own.
                assert_eq!(
                    brief.contains(check_criteria),
                    acceptance.is_none(),
                    "{brief}"
                );
            }
        }
    }

    #[test]
    fn the_review_brief_leaves_out_what_the_checks_have_settled() {
        let entry = |text: &str, check: Option<&str>| DodItem {
            text: text.to_string(),
            check: check.map(str::to_string),
        };
        let tests = entry("Tests", Some("cargo test"));
        let docs = entry("Docs", None);
        for (language, once, again) in [
            (
                AgentLanguage::English,
                "What the checks found on commit 0123456:\n- Tests: passed (`cargo test`)\n\
                 This is the commit that you review, so do not run these commands again",
                "Run the relevant tests or build commands",
            ),
            (
                AgentLanguage::Chinese,
                "herdr-scrum 在提交 0123456 上运行校验命令的结果：\n- Tests：通过（`cargo test`）\n\
                 你审核的就是这个提交，所以不要再运行这些命令。",
                "运行相关的测试或构建命令",
            ),
        ] {
            let brief = |dod: &[DodItem]| {
                let result = DodCheckResult {
                    text: "Tests".to_string(),
                    command: "cargo test".to_string(),
                    passed: true,
                    exit_code: Some(0),
                    output: String::new(),
                    commit: None,
                    machine: None,
                };
                let record = ReviewRecord {
                    passed: Some(PassedChecks {
                        commit: "0123456789".to_string(),
                        results: vec![result],
                    }),
                    ..ReviewRecord::default()
                };
                let options = ReviewOptions {
                    language: language.clone(),
                    dod: dod.to_vec(),
                    ..ReviewOptions::default()
                };
                let base = Some("main");
                build_review_prompt(
                    &item(),
                    &record,
                    "/repo",
                    "demo",
                    "token",
                    base,
                    base,
                    &options,
                )
            };
            let flag = " --dod-json '[...]'";
            let unmet = r#"{"text":"Tests","met":false,"note":"..."}"#;
            let both = brief(&[tests.clone(), docs.clone()]);
            assert!(both.contains(once), "{both}");
            assert!(both.contains(unmet), "{both}");
            assert!(!both.contains(again), "{both}");
            assert_eq!(both.matches(flag).count(), 2, "{both}");
            assert!(both.contains("\n- [ ] Docs\n"), "{both}");
            assert!(!both.contains("- [ ] Tests"), "{both}");

            let alone = brief(std::slice::from_ref(&tests));
            assert!(alone.contains(unmet), "{alone}");
            assert!(!alone.contains(flag), "{alone}");
            assert!(!alone.contains("- [ ] "), "{alone}");
        }
    }

    #[test]
    fn the_review_brief_names_the_diff_in_both_languages() {
        let brief = |base, language: AgentLanguage| {
            let branch = Some("scrum/demo/s-12");
            build_review_prompt(
                &item(),
                &ReviewRecord::default(),
                "/repo",
                "demo",
                "token",
                branch,
                base,
                &ReviewOptions {
                    language,
                    ..ReviewOptions::default()
                },
            )
        };
        for language in [AgentLanguage::English, AgentLanguage::Chinese] {
            let prompt = brief(Some("develop"), language.clone());
            assert!(
                prompt.contains("`git diff develop...scrum/demo/s-12`"),
                "{prompt}"
            );
            assert!(
                prompt.contains("`git log --oneline develop..scrum/demo/s-12`"),
                "{prompt}"
            );
            assert!(prompt.contains("`git diff HEAD`"), "{prompt}");

            let unknown = brief(None, language);
            assert!(unknown.contains("`git log --oneline -20`"), "{unknown}");
        }
    }

    #[test]
    fn every_brief_carries_the_earlier_work_once() {
        let brief = |template: &str, language: &AgentLanguage, section: &str| {
            build_prompt_with_dod(
                &item(),
                "demo",
                "/repo",
                template,
                &FinishSteps::default(),
                language,
                &[],
                section,
                "",
                "",
                crate::config::DEFAULT_AGENT_TEST_MAX_MINS,
            )
        };
        for (language, there, here) in [
            (
                AgentLanguage::English,
                "Earlier work: an agent has already done a part of this item, on the machine `mini`. ",
                "Earlier work: an agent has already done a part of this item, on this computer. ",
            ),
            (
                AgentLanguage::Chinese,
                "已有的进度：之前的 Agent 在机器 `mini` 上已经做过一部分。",
                "已有的进度：之前的 Agent 在这台电脑上已经做过一部分。",
            ),
        ] {
            let built_in = default_prompt_template(&language, &FinishSteps::default());
            for (from, opening) in [(Some("mini"), there), (None, here)] {
                let section = EarlierWork::for_brief(from).brief_section("main", &language);
                for template in [&built_in, "Do {key}", "{earlier_work}\nDo {key}"] {
                    let prompt = brief(template, &language, &section);
                    for part in [opening, "`git log main..HEAD`", "`git diff HEAD`"] {
                        assert_eq!(prompt.matches(part).count(), 1, "{part}: {prompt}");
                    }
                }
            }
            // Without any, the brief has nothing instead of it, not even an empty line.
            let without = built_in.replace("{earlier_work}", "");
            assert_eq!(
                brief(&built_in, &language, ""),
                brief(&without, &language, "")
            );
        }
        assert!(unknown_prompt_placeholders("{earlier_work}").is_empty());
    }

    #[test]
    fn every_brief_carries_the_rework_reasons_once() {
        let rework = |by, reason: &str| Rework {
            at: "2026-12-20T10:00:00Z".to_string(),
            by,
            reason: reason.to_string(),
            kind: None,
            agent_kind: None,
        };
        let reworks = [
            rework(ReworkBy::Human, "no tests"),
            rework(ReworkBy::AutomaticReview, "still {key}"),
        ];
        let brief = |template: &str, language: &AgentLanguage, reworks: &[Rework]| {
            build_prompt_with_dod(
                &item(),
                "demo",
                "/repo",
                template,
                &FinishSteps::default(),
                language,
                &[],
                "",
                &rework_brief_section(reworks, None, false, language),
                "",
                crate::config::DEFAULT_AGENT_TEST_MAX_MINS,
            )
        };
        for (language, count, human, automatic) in [
            (
                AgentLanguage::English,
                "returned from Review 2 times",
                "\n1. 2026-12-20T10:00:00Z, by a human:\nno tests\n",
                "\n2. 2026-12-20T10:00:00Z, by Automatic Review:\nstill {key}\n",
            ),
            (
                AgentLanguage::Chinese,
                "已从 Review 退回 2 次",
                "\n1. 2026-12-20T10:00:00Z，由人工退回：\nno tests\n",
                "\n2. 2026-12-20T10:00:00Z，由自动审核（Automatic Review）退回：\nstill {key}\n",
            ),
        ] {
            let built_in = default_prompt_template(&language, &FinishSteps::default());
            for template in [&built_in, "Do {key}", "{rework_reasons}\nDo {key}"] {
                let prompt = brief(template, &language, &reworks);
                for part in [count, human, automatic] {
                    assert_eq!(prompt.matches(part).count(), 1, "{part}: {prompt}");
                }
            }
            let first_time = brief(&built_in, &language, &[]);
            assert!(!first_time.contains("Rework"), "{first_time}");
            assert!(!first_time.contains("24h.\n\n\n"), "{first_time}");
        }
        assert!(unknown_prompt_placeholders("{rework_reasons}").is_empty());
    }

    #[test]
    fn unknown_placeholders_are_preserved() {
        let prompt = build_prompt(
            &item(),
            "/repo",
            "hello {nope} {key}",
            WorkspaceMode::Shared,
            &AgentLanguage::English,
        );
        assert_eq!(prompt.lines().next(), Some("hello {nope} S-12"));
        assert_eq!(
            unknown_prompt_placeholders("hello {nope} {key} {nope}"),
            vec!["nope"]
        );
    }

    #[test]
    fn missing_fields_render_as_none() {
        let mut item = item();
        item.description = None;
        item.acceptance = None;
        item.points = None;
        let en = build_prompt(
            &item,
            "/r",
            "{points}/{description}/{acceptance}",
            WorkspaceMode::Shared,
            &AgentLanguage::English,
        );
        assert_eq!(en.lines().next(), Some("(none)/(none)/(none)"));
        let zh = build_prompt(
            &item,
            "/r",
            "{points}/{description}/{acceptance}",
            WorkspaceMode::Shared,
            &AgentLanguage::Chinese,
        );
        assert!(zh.starts_with("（无）/（无）/（无）"), "{zh}");
        assert!(zh.contains("请使用简体中文"));
    }

    #[test]
    fn agent_names_say_the_role_the_board_and_the_item() {
        assert_eq!(
            agent_name_base("scrum", &board(), &item()),
            "scrum-herdr-scrum-s-12"
        );
    }

    #[test]
    fn any_board_slug_gives_a_name_that_is_valid_and_its_own() {
        let name = |id: i64, slug: &str| {
            let board = Board {
                id,
                slug: slug.to_string(),
                ..board()
            };
            agent_name_base("finalize", &board, &item())
        };

        // Herdr takes 32 characters, and a taken name may still get `-20`.
        assert_eq!(name(3, "fifteen-letters"), "finalize-fifteen-letters-s-12");
        assert_eq!(name(3, "sixteen--letters"), "finalize-sixteen--lett-3-s-12");
        assert_eq!(
            name(14, "sixteen--letterz"),
            "finalize-sixteen--let-14-s-12"
        );
        assert_eq!(
            name(3, "cut-right-at-a-dash"),
            "finalize-cut-right-at-3-s-12"
        );
        // An older version restored any text as a slug.
        assert_eq!(name(3, "Web"), "finalize-web-3-s-12");
        assert_eq!(name(3, "看板"), "finalize-item-3-s-12");
    }

    #[test]
    fn labels_put_the_item_key_first() {
        assert_eq!(item_label(&item()), "[S-12] Fix login timeout");
    }

    #[test]
    fn shared_workspace_is_named_after_the_board() {
        assert_eq!(shared_workspace_label(&board()), "herdr-scrum · scrum");
    }

    #[test]
    fn worktree_branch_is_deterministic_per_item() {
        assert_eq!(worktree_branch(&board(), &item()), "scrum/herdr-scrum/s-12");
        assert_eq!(branch_component("S-12/foo bar"), "s-12-foo-bar");
        assert_eq!(branch_component("///"), "item");
    }

    /// A repository whose branch `main` has these commits, and a Herdr that creates its
    /// worktrees in the same directory. The current thread uses it from now on.
    struct Repository {
        dir: tempfile::TempDir,
        commits: [String; 3],
    }

    impl Repository {
        fn script() -> &'static str {
            r#"#!/bin/sh
echo "$*" >> "${0%/*}/calls"
case "$1 $2" in
  "worktree list") echo '{"result":{"source":{"source_workspace_id":"w1"},"worktrees":[]}}' ;;
  "worktree create")
    new="${0%/*}/worktree"
    case "$7" in
      --base) git -C "$4" worktree add --quiet -b "$6" "$new" "$8" ;;
      *) git -C "$4" worktree add --quiet "$new" "$6" ;;
    esac || exit 1
    printf '{"result":{"workspace":{"workspace_id":"w8"},"root_pane":{"pane_id":"w8:p1"},"worktree":{"path":"%s"}}}' "$new" ;;
  "worktree open")
    printf '{"result":{"workspace":{"workspace_id":"w8"},"root_pane":{"pane_id":"w8:p1"},"worktree":{"path":"%s"}}}' "$6" ;;
  "agent list") echo '{"result":{"agents":[]}}' ;;
  "agent wait") echo '{"error":{"code":"timeout","message":"timed out"}}' >&2; exit 1 ;;
  "agent "*) echo '{"result":{"agent":{}}}' ;;
  *) echo '{"result":{}}' ;;
esac
"#
        }

        fn new() -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            let herdr = dir.path().join("herdr");
            write_fake(&herdr, Self::script());
            TEST_HERDR_BIN.set(herdr.to_string_lossy().into_owned());
            let mut repository = Self {
                commits: Default::default(),
                dir,
            };
            std::fs::create_dir(repository.path()).expect("mkdir");
            repository.git(&["init", "-q", "-b", "main"]);
            identify(&repository.path());
            repository.commits = ["first", "second", "third"].map(|message| {
                repository.git(&["commit", "-q", "--allow-empty", "-m", message]);
                repository.git(&["rev-parse", "HEAD"])
            });
            repository
        }

        fn path(&self) -> std::path::PathBuf {
            self.dir.path().join("repo")
        }

        fn worktree(&self) -> std::path::PathBuf {
            self.dir.path().join("worktree")
        }

        fn git(&self, args: &[&str]) -> String {
            git_in(&self.path(), args)
        }

        /// Herdr does not say where it has created the worktree.
        fn omit_worktree_path(&self) {
            let script = Self::script();
            let without_path = script.replace(
                r#"printf '{"result":{"workspace":{"workspace_id":"w8"},"root_pane":{"pane_id":"w8:p1"},"worktree":{"path":"%s"}}}' "$new" ;;"#,
                r#"printf '{"result":{"workspace":{"workspace_id":"w8"},"root_pane":{"pane_id":"w8:p1"}}}' ;;"#,
            );
            assert_ne!(
                without_path, script,
                "the script says where the worktree is"
            );
            write_fake(self.dir.path().join("herdr"), without_path);
        }

        /// What Herdr was asked to create so far.
        fn created(&self) -> usize {
            let calls = std::fs::read_to_string(self.dir.path().join("calls"));
            let calls = calls.unwrap_or_default();
            calls
                .lines()
                .filter(|call| call.contains(" create "))
                .count()
        }

        /// A store with S-1 in Ready, which always has a worktree or goes by its board.
        fn item(&self, always_worktree: bool) -> (Store, Board, Item) {
            let mut store = Store::open_in_memory().expect("store");
            let board = store.get_or_create_board("demo", "Demo", Some(&self.path()));
            let board = board.expect("board");
            let new = crate::service::moves::tests::new_item("work");
            let key = store.create_item(board.id, &new, None).expect("item").key;
            store
                .set_always_worktree(board.id, &key, always_worktree)
                .expect("mark");
            let item = store.move_item(board.id, &key, Status::Ready);
            (store, board, item.expect("ready"))
        }
    }

    fn git_in(dir: &Path, args: &[&str]) -> String {
        let output = process::output(Command::new("git").arg("-C").arg(dir).args(args));
        let output = output.expect("run git");
        assert!(output.status.success(), "git {args:?}: {output:?}");
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    /// The setting of the board is `shared`.
    fn from_commit(commit: Option<&str>) -> StartOptions {
        StartOptions {
            from_commit: commit.map(str::to_string),
            ..StartOptions::default()
        }
    }

    /// The Main Machine says where to begin, whatever the Base Branch is here by now.
    #[test]
    fn a_worktree_starts_from_the_given_commit_wherever_the_base_branch_is() {
        for (tip, from, starts_at) in [
            // It is older than the commit, newer, and the default.
            (0, Some(1), 1),
            (2, Some(1), 1),
            (2, None, 2),
        ] {
            let repository = Repository::new();
            let commits = &repository.commits;
            // Only this keeps the commits that `main` does not have yet.
            repository.git(&["update-ref", "refs/remotes/hub/main", &commits[2]]);
            repository.git(&["reset", "-q", "--hard", &commits[tip]]);
            let (mut store, board, item) = repository.item(true);
            let options = from_commit(from.map(|at: usize| commits[at].as_str()));

            let started = start_item(&mut store, &board, &item, &options, &mut |_| {});

            let started = started.expect("start");
            assert_eq!(started.workspace_mode, "worktree");
            assert_eq!(started.base_branch.as_deref(), Some("main"));
            let worktree = repository.worktree();
            let head = git_in(&worktree, &["rev-parse", "HEAD"]);
            assert_eq!(head, commits[starts_at], "main at {tip}, from {from:?}");
            let branch = git_in(&worktree, &["branch", "--show-current"]);
            assert_eq!(branch, "scrum/demo/s-1");
            let item = store.get_item(board.id, "S-1").unwrap().unwrap();
            assert_eq!(item.base_branch.as_deref(), Some("main"));
            assert_eq!(item.status, Status::InProgress);
            // The Base Branch here has not moved.
            assert_eq!(repository.git(&["rev-parse", "main"]), commits[tip]);
        }
    }

    #[test]
    fn an_item_whose_branch_exists_goes_on_with_it_whatever_commit_is_given() {
        let repository = Repository::new();
        repository.git(&["branch", "scrum/demo/s-1", "main"]);
        // The repository does not even have the last one.
        for commit in [repository.commits[0].as_str(), &"0".repeat(40)] {
            let (mut store, board, item) = repository.item(true);
            let options = from_commit(Some(commit));
            start_item(&mut store, &board, &item, &options, &mut |_| {}).expect("start");
            let worktree = repository.worktree();
            let head = git_in(&worktree, &["rev-parse", "HEAD"]);
            assert_eq!(head, repository.commits[2]);
            let worktree = worktree.to_str().expect("UTF-8");
            repository.git(&["worktree", "remove", worktree]);
        }
    }

    /// Once its pane is closed, Herdr cannot say it any more.
    #[test]
    fn a_start_a_review_and_a_rework_record_the_kind_of_their_agent() {
        let repository = Repository::new();
        let (mut store, board, item) = repository.item(true);
        let kinds = |store: &Store| {
            let kinds = crate::service::agent_kinds(store, &board, &[]).expect("kinds");
            let [developer, reviewer] = [kinds.developers, kinds.reviewers]
                .map(|kinds| kinds.get(&item.id).cloned().unwrap_or_default());
            (developer, reviewer)
        };
        let is = |developer: &str, reviewer: &str| (developer.to_string(), reviewer.to_string());
        let with = |kind: &str| StartOptions {
            agent_kind: kind.to_string(),
            ..StartOptions::default()
        };
        start_item(&mut store, &board, &item, &with("codex"), &mut |_| {}).expect("start");
        assert_eq!(kinds(&store), is("codex", ""));

        let review = store.move_item(board.id, "S-1", Status::Review);
        let options = ReviewOptions {
            agent_kind: "pi".to_string(),
            ..ReviewOptions::default()
        };
        // Its worktree is still there, but this Herdr does not list it.
        let worktree = repository.worktree();
        let worktree = worktree.to_str().expect("UTF-8");
        repository.git(&["worktree", "remove", worktree]);
        request_review(&mut store, &board, &review.expect("review"), &options).expect("review");
        assert_eq!(kinds(&store), is("codex", "pi"));

        let round = store.current_review(item.id).expect("look up");
        let round = round.expect("a round").id;
        store.abandon_review(round, "enough").expect("cancel");
        repository.git(&["worktree", "remove", worktree]);
        let rework = NewRework {
            by: ReworkBy::Human,
            reason: "no tests",
            commit: None,
            unmerged_base: None,
            kind: None,
            agent_kind: None,
        };
        let returned = crate::service::rework_item(
            &mut store,
            &board,
            &Config::default(),
            "S-1",
            rework,
            &with("omp"),
            &mut |_| {},
        );
        returned.expect("rework").started.expect("a new agent");
        assert_eq!(kinds(&store), is("omp", ""));
    }

    /// As on the Main Machine, where the commits of another one arrive without a checkout.
    #[test]
    fn a_review_and_a_rework_open_a_worktree_for_the_branch_that_is_there() {
        for is_review in [true, false] {
            let repository = Repository::new();
            repository.git(&["branch", "scrum/demo/s-1", &repository.commits[1]]);
            let (mut store, board, _) = repository.item(true);
            for status in [Status::InProgress, Status::Review] {
                store.move_item(board.id, "S-1", status).expect("move");
            }
            let item = store.get_item(board.id, "S-1").unwrap().unwrap();
            let opened = if is_review {
                request_review(&mut store, &board, &item, &ReviewOptions::default())
            } else {
                let rework = NewRework {
                    by: ReworkBy::Human,
                    reason: "no tests",
                    commit: None,
                    unmerged_base: None,
                    kind: None,
                    agent_kind: None,
                };
                let (config, options) = (Config::default(), StartOptions::default());
                let returned = crate::service::rework_item(
                    &mut store,
                    &board,
                    &config,
                    "S-1",
                    rework,
                    &options,
                    &mut |_| {},
                );
                returned.map(|outcome| outcome.started.expect("a new agent"))
            };
            assert_eq!(opened.expect("open").workspace_mode, "worktree");
            let head = git_in(&repository.worktree(), &["rev-parse", "HEAD"]);
            assert_eq!(head, repository.commits[1], "review: {is_review}");
        }
    }

    #[test]
    fn a_start_that_cannot_begin_at_the_given_commit_opens_nothing() {
        let repository = Repository::new();
        let unknown = "0".repeat(40);
        for (always_worktree, commit, why) in [
            (true, unknown.as_str(), "does not have it"),
            // The agent would get whatever is checked out.
            (false, &repository.commits[0], "has no worktree"),
        ] {
            let (mut store, board, item) = repository.item(always_worktree);
            let options = from_commit(Some(commit));
            let started = start_item(&mut store, &board, &item, &options, &mut |_| {});
            let error = started.expect_err(why).to_string();
            assert!(error.contains(why) && error.contains(commit), "{error}");
            assert_eq!(repository.created(), 0);
            let item = store.get_item(board.id, "S-1").unwrap().unwrap();
            assert_eq!((item.status, item.base_branch), (Status::Ready, None));
        }
    }

    /// Herdr need not say where it created the worktree. Git does, and the Reviewer has to work
    /// in it and judge its commit, not what the main checkout happens to be at.
    #[test]
    fn a_review_of_a_worktree_that_herdr_did_not_name_is_in_the_right_one() {
        let repository = Repository::new();
        repository.git(&["branch", "scrum/demo/s-1", &repository.commits[1]]);
        let (mut store, board, _) = repository.item(true);
        for status in [Status::InProgress, Status::Review] {
            store.move_item(board.id, "S-1", status).expect("move");
        }
        let item = store.get_item(board.id, "S-1").unwrap().unwrap();
        repository.omit_worktree_path();
        let options = ReviewOptions {
            workspace_mode: WorkspaceMode::Worktree,
            ..ReviewOptions::default()
        };

        let started = request_review(&mut store, &board, &item, &options).expect("review");

        let let_worktree = std::fs::canonicalize(repository.worktree()).expect("its worktree");
        let reported = started.worktree_path.as_deref().expect("a worktree path");
        assert_eq!(
            std::fs::canonicalize(reported).expect("the reported path"),
            let_worktree
        );
        assert!(started.prompt.contains(reported), "{}", started.prompt);
        let round = store.current_review(item.id).unwrap().unwrap();
        assert_eq!(
            round.commit.as_deref(),
            Some(repository.commits[1].as_str())
        );
    }

    #[test]
    fn non_git_worktree_board_gets_an_actionable_error() {
        let error = HerdrError::Command {
            command: "herdr worktree list".to_string(),
            status: "exit status: 1".to_string(),
            message:
                "not_git_worktree: Herdr worktree actions require a path inside a Git work tree"
                    .to_string(),
        };
        let message = worktree_list_failure(Path::new("/tmp/plain"), error).to_string();
        assert!(message.contains("needs a Git repository"), "{message}");
        assert!(message.contains("/tmp/plain"), "{message}");
        assert!(message.contains("workspace_mode"), "{message}");
    }

    fn board() -> Board {
        Board {
            id: 1,
            slug: "herdr-scrum".to_string(),
            name: "herdr-scrum".to_string(),
            repo_root: Some("/tmp/repo".to_string()),
            workspace_id: None,
            created_at: "2026-12-10T00:00:00Z".to_string(),
            archived_at: None,
        }
    }

    /// A branch name that the shell would split or expand still reaches Git as one word.
    #[test]
    fn the_review_brief_quotes_branches_with_shell_characters() {
        let names = [("fix\"x", "a$b"), ("a$b", "a;b"), ("a;b", "fix\"x")];
        for (base, branch) in names {
            let (_dir, repo) = branches(&[base, branch]);
            for language in [AgentLanguage::English, AgentLanguage::Chinese] {
                let prompt = build_review_prompt(
                    &item(),
                    &ReviewRecord::default(),
                    "/repo",
                    "demo",
                    "token",
                    Some(branch),
                    Some(base),
                    &ReviewOptions {
                        language,
                        ..ReviewOptions::default()
                    },
                );
                let commands: Vec<&str> = prompt
                    .split('`')
                    .skip(1)
                    .step_by(2)
                    .filter(|part| {
                        part.starts_with("git log --oneline ") && part.contains("..")
                            || part.starts_with("git diff ") && part.contains("...")
                    })
                    .collect();
                assert_eq!(commands.len(), 2, "{prompt}");
                for command in commands {
                    shell(&repo, command);
                }
            }
        }
    }
}
