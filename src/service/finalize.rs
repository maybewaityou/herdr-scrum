//! Accepting an item: starting its Finalizer with a brief, merging the tested work into the Base
//! Branch and moving the item to Done.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, anyhow};
use serde::Serialize;

use crate::config::{AgentLanguage, AgentRole, Config, FinalizeSettings, WorkspaceMode};
use crate::domain::{
    Assignment, AutoReview, Board, ChosenAgent, DodItem, ExtraChanges, Item, ItemFinalize,
    MergeAhead, NextStep, ShownItem, Status, short_commit,
};
use crate::herdr::{Herdr, WRITE_TIMEOUT, WorktreeEntry};
use crate::process;
use crate::service::agent_tests::brief_rule;
use crate::service::auto_review::{self, tab::Alive};
use crate::service::board_pane::{close_tab, close_workspace};
use crate::service::boot::{Boot, close_waiting, is_waiting};
use crate::service::dod::{PassedChecks, changes, head, is_clean};
use crate::service::earlier_work;
use crate::service::extra_changes::{self, NewWork};
use crate::service::herdr_runs::recognize_link;
use crate::service::leftovers::Leftovers;
use crate::service::merge_queue;
use crate::service::moves::{Begun, tell_its_machine};
use crate::service::refusal::Refusal;
use crate::service::release::LeftOpen;
use crate::service::start::{
    StartOutcome, agent_name_base, agent_token, close_start_target, create_side_tab,
    unique_agent_name, worktree_branch, worktree_list_failure,
};
use crate::service::workspaces::{OwnWorkspace, is_opened_for, own_workspace};
use crate::service::worktree::{
    BranchCheckout, OwnWorktree, branch_checkout, hold_worktrees, local_branch_exists,
    recreate_command, started_base_branch,
};
use crate::store::{BuiltOn, FinalizeOutcome, NewFinalize, NewMerge, Store, StoreError, Tester};

/// How long the worktree of a merged item waits for one that somebody else creates.
///
/// Longer than Herdr may take for that. A removal that does not wait until the end can make
/// the creation fail, and an item of the Start Queue then loses its place.
///
/// Less than two minutes, with some time left for the rest of `item finalize finish`: an
/// agent runs it, and the tool that it does that with often stops a command after two
/// minutes.
const REMOVAL_LIMIT: Duration = WRITE_TIMEOUT.saturating_add(Duration::from_secs(10));
const _: () = assert!(REMOVAL_LIMIT.as_secs() + extra_changes::LIMIT.as_secs() < 120);

/// Options for starting a finalizer agent.
#[derive(Debug, Clone)]
pub struct FinalizeOptions {
    pub agent_kind: String,
    pub agent_args: Vec<String>,
    /// Whether the human chose this agent for this item. An item that has to wait for
    /// its turn otherwise gets the one that the settings name by then.
    pub is_chosen: bool,
    pub dry_run: bool,
    /// Language for the brief and the finalizer's replies.
    pub language: AgentLanguage,
    /// How long the board waits for a command that the finalizer runs in the background.
    pub agent_test_max_mins: u64,
    /// The Automatic Review that accepts the item; `None` for a human.
    pub auto_review: Option<i64>,
    /// What the branch of the item was at when the human decided, if that was a while ago: see
    /// [`tip_to_accept`].
    pub accepted: Option<String>,
    /// Whether Automatic Review is on. It judges what is newer than the acceptance, and returns an
    /// item that was accepted without a human if it cannot be merged without a change to it.
    pub returns_unmerged: bool,
    /// The Definition of Done. What has passed its checks is not tested again.
    pub dod: Vec<DodItem>,
    /// The mode of the board.
    pub workspace_mode: WorkspaceMode,
}

impl FinalizeOptions {
    /// What the settings say, with the agent that the human `chose`, if they did. `None`
    /// if nobody says which agent merges.
    pub fn from_config(
        config: &Config,
        board: &Board,
        chosen: Option<ChosenAgent>,
    ) -> Option<Self> {
        let is_chosen = chosen.is_some();
        let agent = match chosen {
            Some(agent) => agent,
            None => {
                let kind = config.finalize_for(&board.slug).agent?;
                let args = config.agent_args_for(&kind, AgentRole::Finalizer);
                ChosenAgent { kind, args }
            }
        };
        Some(Self {
            agent_kind: agent.kind,
            agent_args: agent.args,
            is_chosen,
            dry_run: false,
            language: config.agent_language(),
            agent_test_max_mins: config.agent_test_max_mins(),
            auto_review: None,
            accepted: None,
            returns_unmerged: auto_review::is_on(config, board),
            dod: config.dod_for(&board.slug).items.clone(),
            workspace_mode: config.workspace_mode_for(&board.slug),
        })
    }
}

/// What came of accepting an item that has something to merge or to close.
#[derive(Debug)]
pub enum Merge {
    /// Its Finalizer is at work, or would be in a dry run.
    Started(Box<StartOutcome>),
    /// It waits in the Merge Queue.
    Queued(Box<ItemFinalize>),
}

/// The worktree/source information collected before starting a finalizer.
#[derive(Debug, Clone)]
pub struct FinalizeTarget {
    /// Git repository used for worktree listing and removal.
    pub repo: PathBuf,
    /// The user's main checkout. The finalizer works in the worktree instead.
    pub source: PathBuf,
    pub worktree: Option<WorktreeEntry>,
    /// Branch to merge, when a linked worktree exists. Without one, the branch if it is merged
    /// already: an earlier round was interrupted once it had removed the worktree.
    pub branch: Option<String>,
    /// Ref to merge into, when a merge is needed.
    pub base_ref: Option<String>,
}

impl FinalizeTarget {
    pub fn worktree_path(&self) -> Option<String> {
        self.worktree.as_ref().map(|worktree| worktree.path.clone())
    }

    /// Whether the work is in the Base Branch already and its worktree is gone, so that there is
    /// nothing to merge or to test.
    fn is_merged(&self) -> bool {
        self.worktree.is_none() && self.branch.is_some()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FinalizeFinish {
    pub finalize: ItemFinalize,
    #[serde(serialize_with = "ShownItem::of")]
    pub item: Item,
    /// Non-fatal cleanup problems, for example closing an already-gone tab.
    pub warnings: Vec<String>,
    /// What merge commits change beyond the merge, for the human to look at.
    pub extra_changes: Vec<ExtraChanges>,
    /// Workspace of the removed worktree, still open. The finalizer usually runs
    /// in it and dies with it, so the caller closes it as its very last step.
    #[serde(skip)]
    worktree_workspace: Option<String>,
    /// What its agents have left running, which ends together with that.
    #[serde(skip)]
    leftovers: Leftovers,
}

impl FinalizeFinish {
    /// Close what is still open of the item. Nothing may follow this: if this process runs in
    /// there, Herdr ends it as well. Returns what went wrong.
    pub fn close(self, board: &Board) -> Option<String> {
        self.leftovers.end();
        let workspace = self.worktree_workspace?;
        let repo = board.repo_root.as_deref().map(Path::new);
        let error = close_workspace(&Herdr::new(), &workspace, repo).err()?;
        Some(format!("close workspace {workspace}: {error}"))
    }
}

/// Resolve the merge/cleanup target for an item.
///
/// `None` means there is nothing for a finalizer to do: no worktree, no branch and no Herdr
/// surfaces. Boards without a repository also resolve to `None`. A branch with commits that are
/// not merged is an error if the worktree that the board has created is not there to merge them
/// from: that only looks as if there were nothing to merge. So is a branch whose repository is
/// not there.
fn finalize_target(
    store: &Store,
    herdr: &Herdr,
    board: &Board,
    item: &Item,
    settings: &FinalizeSettings,
) -> anyhow::Result<Option<FinalizeTarget>> {
    let has_link = item.workspace_id.is_some()
        || item.pane_id.is_some()
        || item.tab_id.is_some()
        || item.agent_name.is_some();

    let Some(repo_root) = board.repo_root.as_deref().map(PathBuf::from) else {
        return Ok(None);
    };
    let configured = settings.base_branch.as_deref();
    if !repo_root.is_dir() {
        return match why_unmergeable(store, board, item, configured)? {
            Some(refusal) => Err(refusal.into()),
            None => Ok(None),
        };
    }

    let branch = worktree_branch(board, item);
    let listed = herdr.worktree_list(&repo_root);
    let merged_into = || merged_into(&repo_root, item, &branch, configured);
    let own = OwnWorktree::of(store, &repo_root, item, &branch)?;
    let worktree = listed
        .iter()
        .flat_map(|listed| &listed.worktrees)
        .filter(|entry| entry.branch.as_ref() == Some(&branch))
        .find(|entry| own.is_at(Path::new(&entry.path)));
    // Once a round has merged the branch and removed its worktree, whatever is there by now is
    // somebody else's.
    let round = store.current_finalize(item.id)?;
    let round = round.filter(|round| round.head_ref.as_ref() == Some(&branch));
    let worktree = worktree.filter(|entry| match &round {
        None => true,
        Some(round) => {
            let path = round.worktree_path.as_deref().map(Path::new);
            path.is_some_and(|path| same_path(path, Path::new(&entry.path)))
                || merged_into().is_none()
        }
    });
    let worktree = worktree.cloned();

    let source = listed
        .as_ref()
        .ok()
        .and_then(|listed| listed.source.as_ref())
        .and_then(|source| source.source_checkout_path.clone())
        .map(PathBuf::from)
        .unwrap_or_else(|| repo_root.clone());

    // Herdr also lists a worktree whose directory was deleted.
    if let Some(refusal) = why_unmergeable(store, board, item, configured)? {
        return Err(refusal.into());
    }
    let base_ref = match &worktree {
        Some(_) => Some(started_base_branch(&repo_root, item, &branch, configured)?),
        None => merged_into(),
    };
    if base_ref.is_none() && local_branch_exists(&repo_root, &branch) {
        // Git has it in the worktree of the board, but Herdr has not named that.
        return Err(match listed {
            Err(error) => worktree_list_failure(&repo_root, error),
            Ok(_) => anyhow!(
                "Herdr lists no worktree on {branch}, so nothing would merge it; \
                 accept {} again",
                item.key
            ),
        });
    }
    // A merged branch is left to delete, and the merge to record, also if the item has lost its link.
    if base_ref.is_none() && !has_link {
        return Ok(None);
    }

    Ok(Some(FinalizeTarget {
        repo: repo_root,
        source,
        branch: base_ref.as_ref().map(|_| branch),
        worktree,
        base_ref,
    }))
}

/// Why an item cannot be merged, if so: its branch has commits that its Base Branch lacks, and is
/// not checked out in the worktree that the board has created. An interrupted `finish` leaves that
/// on a detached HEAD (see [`merge_in_checkout`]), and somebody may have removed it. The branch may
/// be checked out in a directory of the human instead, or in the main checkout.
///
/// Nothing is changed: a human may have their own work in these directories. The refusal has the
/// command that brings the worktree back.
///
/// If nobody knows that the board has started the item, its branch and where that is checked out
/// belong to somebody else, who has to merge it. Nobody can tell either what is merged while the
/// only Base Branch that could be meant is the branch itself.
///
/// While the repository is not there, nobody can tell what is merged. An item that has a branch
/// has to wait for it.
pub fn why_unmergeable(
    store: &Store,
    board: &Board,
    item: &Item,
    configured: Option<&str>,
) -> anyhow::Result<Option<Refusal>> {
    let Some(repo) = board.repo_root.as_deref().map(Path::new) else {
        return Ok(None);
    };
    if !repo.is_dir() {
        return repository_away(store, board, item);
    }
    let (key, branch) = (item.key.clone(), worktree_branch(board, item));
    let own = OwnWorktree::of(store, repo, item, &branch)?;
    let checkout = branch_checkout(repo, &own);
    if let BranchCheckout::NoBranch = checkout {
        return Ok(None);
    }
    let base = match started_base_branch(repo, item, &branch, configured) {
        Ok(base) => base,
        Err(error) => return error.downcast().map(Some),
    };
    let head = format!("refs/heads/{branch}");
    let is_merged = branch_is_merged(repo, &head, &base).unwrap_or(false);
    if is_merged {
        return Ok(None);
    }
    if local_branch(repo, &base).is_none() {
        return Ok(Some(Refusal::BaseBranchNotLocal {
            base,
            repo: repo.display().to_string(),
        }));
    }
    if !own.is_known() {
        let merge = own.merge_by_hand(repo, &base);
        return Ok(Some(Refusal::NotStartedByBoard {
            key,
            branch,
            base,
            merge,
        }));
    }
    if let Some((place, restore)) = own.held_by_others(repo, Some(&base)) {
        return Ok(Some(Refusal::CheckedOutByOthers {
            key,
            branch,
            base,
            place: place.display().to_string(),
            restore,
        }));
    }
    let restore = match checkout {
        BranchCheckout::Worktree(_) | BranchCheckout::Main | BranchCheckout::NoBranch => {
            return Ok(None);
        }
        BranchCheckout::Deleted {
            path,
            locked: Some(reason),
        } => return Ok(Some(Refusal::locked(repo, &key, &path, reason))),
        BranchCheckout::Deleted { path, locked: None } if own.is_at(&path) => {
            recreate_command(repo, &path, &branch)
        }
        BranchCheckout::Deleted { path, locked: None } => own.restore_instead_of(repo, &path),
        BranchCheckout::Elsewhere { .. } => own.restore(repo),
        // It may be in a directory that is not named after its branch.
        BranchCheckout::Missing { reopen } => own.switch_back(repo).unwrap_or(reopen),
    };
    Ok(Some(Refusal::NothingToMergeFrom {
        key,
        branch,
        base,
        restore,
    }))
}

/// Why an item has to wait for its repository, which is not there. `None` if it never had a branch.
fn repository_away(store: &Store, board: &Board, item: &Item) -> anyhow::Result<Option<Refusal>> {
    let Some(repo) = &board.repo_root else {
        return Ok(None);
    };
    let has_branch = item.branch.is_some()
        || item.base_branch.is_some()
        || store
            .current_finalize(item.id)?
            .is_some_and(|round| round.head_ref.is_some());
    Ok(has_branch.then(|| Refusal::RepositoryAway {
        key: item.key.clone(),
        repo: repo.clone(),
    }))
}

/// What the branch of an item is at, if it has one. A human accepts this and nothing else, so
/// whoever lets time pass before [`request_finalize`] has to ask first: the checks of the Done gate
/// can take minutes, in which an agent may commit.
pub(super) fn tip_to_accept(board: &Board, item: &Item) -> Option<String> {
    let repo = board.repo_root.as_deref().map(Path::new)?;
    tip_of(repo, &worktree_branch(board, item))
}

/// Accept a Review item and start its finalizer agent, or put it into the Merge Queue
/// if another item of the board is being merged.
///
/// Refused for an item that was dispatched to this computer: the Main Machine merges it.
///
/// Returns `Ok(None)` when there is nothing to finalize; the caller should
/// perform the ordinary Review -> Done move in that case. The item stays in
/// Review until the finalizer calls `item finalize finish`. `begun` hears that the item is accepted
/// before its Finalizer has started.
pub(super) fn request_finalize(
    store: &mut Store,
    board: &Board,
    item: &Item,
    settings: &FinalizeSettings,
    options: &FinalizeOptions,
    begun: Option<Begun<'_, '_>>,
) -> anyhow::Result<Option<Merge>> {
    store.guard_decided_here(item)?;
    let herdr = Herdr::new();
    let Some(target) = target_to_merge(store, &herdr, board, item, settings, options)? else {
        return Ok(None);
    };
    store.guard_unattended(item)?;
    if options.dry_run {
        let plan = Plan::new(store, &herdr, board, item, &target, options, None)?;
        let outcome = plan.outcome(board, item, target, options);
        return Ok(Some(Merge::Started(Box::new(outcome))));
    }

    store.guard_not_queued(item)?;
    if options.auto_review.is_none() {
        store.take_over_item(item.id)?;
    }
    let chosen = options.is_chosen.then(|| ChosenAgent {
        kind: options.agent_kind.clone(),
        args: options.agent_args.clone(),
    });
    // What they accept is this. What comes later has to be judged first.
    let accepted = match (&options.accepted, &target.branch) {
        (Some(accepted), _) => Some(accepted.clone()),
        (None, Some(branch)) => tip_of(&target.source, branch),
        (None, None) => head(&target.source),
    };
    if options.accepted.is_some()
        && let (Some(branch), Some(base)) = (&target.branch, &target.base_ref)
        && let Some(what) = new_on_branch(&target.source, branch, base, accepted.as_deref())?
    {
        return Err(stays(&what, NOTHING_MERGED, options.returns_unmerged));
    }
    let round = store.queue_finalize(NewMerge {
        board_id: board.id,
        key: &item.key,
        base_ref: target.base_ref.as_deref(),
        head_ref: target.branch.as_deref(),
        worktree_path: target.worktree_path().as_deref(),
        source_checkout: Some(&target.source.to_string_lossy()),
        accepted_commit: accepted.as_deref(),
        auto_review: options.auto_review,
        chosen_agent: chosen.as_ref(),
    })?;
    if let Some(begun) = begun {
        begun(NextStep::Merging);
    }
    if !round.is_starting() {
        return Ok(Some(Merge::Queued(Box::new(round))));
    }
    let _alive = Alive::hold(store, &merge_queue::lock_name(round.id));
    let started = start_finalizer(store, &herdr, board, item, target, &round, options, false)?;
    Ok(Some(Merge::Started(Box::new(started))))
}

/// Start the Finalizer of an item that has waited in the Merge Queue, now that it is its
/// turn. The caller has claimed the `round`.
pub(super) fn start_queued(
    store: &mut Store,
    board: &Board,
    item: &Item,
    round: &ItemFinalize,
    settings: &FinalizeSettings,
    options: &FinalizeOptions,
) -> anyhow::Result<StartOutcome> {
    let herdr = Herdr::new();
    let target = target_to_merge(store, &herdr, board, item, settings, options)?;
    let target = target.filter(|it| it.branch.is_some() || round.head_ref.is_none());
    // It would go to Done, and nobody is looking who could tell that nothing was merged.
    let target = target.ok_or_else(|| {
        let branch = round.head_ref.as_deref().unwrap_or("its branch");
        anyhow!("{branch} does not exist any more, so there is nothing to merge")
    })?;
    // Its Finalizer would test in vain.
    if round.head_ref.is_some()
        && let Some(what) = not_accepted(board, round)?
    {
        return Err(stays(&what, NOTHING_MERGED, options.returns_unmerged));
    }
    store.guard_unattended(item)?;
    start_finalizer(store, &herdr, board, item, target, round, options, true)
}

/// [`finalize_target`], for an item in Review.
pub(super) fn target_to_merge(
    store: &Store,
    herdr: &Herdr,
    board: &Board,
    item: &Item,
    settings: &FinalizeSettings,
    options: &FinalizeOptions,
) -> anyhow::Result<Option<FinalizeTarget>> {
    if item.status != Status::Review {
        return Err(outside_review(item).into());
    }
    let target = finalize_target(store, herdr, board, item, settings)?;
    // A human sees that it was merged before. Nobody looks at what Automatic Review accepts, and
    // without a worktree that cannot tell whether what was merged is what was reviewed.
    if options.auto_review.is_some()
        && let Some(FinalizeTarget {
            worktree: None,
            branch: Some(branch),
            ..
        }) = &target
    {
        return Err(anyhow!(
            "{branch} was merged before and has no worktree any more; accept {} yourself",
            item.key
        ));
    }
    Ok(target)
}

/// What a Finalizer is called and told.
pub(super) struct Plan {
    pub agent: String,
    pub token: String,
    pub tab_label: String,
    pub prompt: String,
}

impl Plan {
    /// `ahead` is what the Finalizer is to prepare, if it is not the turn of the item yet.
    pub(super) fn new(
        store: &Store,
        herdr: &Herdr,
        board: &Board,
        item: &Item,
        target: &FinalizeTarget,
        options: &FinalizeOptions,
        ahead: Option<&MergeAhead>,
    ) -> anyhow::Result<Self> {
        let token = agent_token();
        let agent = unique_agent_name(&agent_name_base("finalize", board, item), herdr)?;
        let approved = match options.auto_review {
            Some(id) => store.current_auto_review(item.id)?.filter(|it| it.id == id),
            None => None,
        };
        let checked = match ahead {
            // It has never been tested together with the item before it.
            Some(_) => None,
            None => checked_commit(store, item, target, &options.dod)?,
        };
        let prompt = build_finalize_prompt(
            board,
            item,
            target,
            ahead,
            checked.as_deref(),
            &token,
            approved.as_ref(),
            options.returns_unmerged,
            &options.language,
            options.agent_test_max_mins,
        );
        Ok(Self {
            agent,
            token,
            tab_label: match ahead {
                Some(_) => format!("{} · prepare ahead", item_label(item)),
                None => format!("{} · finalize", item_label(item)),
            },
            prompt,
        })
    }

    /// What a dry run shows. Without the tab, that is also what a start has to say.
    fn outcome(
        self,
        board: &Board,
        item: &Item,
        target: FinalizeTarget,
        options: &FinalizeOptions,
    ) -> StartOutcome {
        StartOutcome {
            key: item.key.clone(),
            workspace_id: None,
            tab_id: None,
            pane_id: None,
            agent_name: self.agent,
            workspace_label: format!("{} · scrum", board.name),
            tab_label: self.tab_label,
            workspace_mode: "shared".to_string(),
            worktree_path: target.worktree_path(),
            branch: target.branch,
            base_branch: target.base_ref,
            setup: None,
            prompt: self.prompt,
            agent_args: options.agent_args.clone(),
            dry_run: options.dry_run,
            prompt_error: None,
            earlier_work: None,
            warning: None,
            left_open: LeftOpen::default(),
        }
    }
}

/// Start the Finalizer for the `round` that this process has claimed. If that fails, the
/// round is over. `waited` says that it was in the Merge Queue before.
#[allow(clippy::too_many_arguments)]
fn start_finalizer(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    item: &Item,
    target: FinalizeTarget,
    round: &ItemFinalize,
    options: &FinalizeOptions,
    waited: bool,
) -> anyhow::Result<StartOutcome> {
    let give_up = |store: &mut Store, error: &anyhow::Error| {
        let note = format!("{error:#}");
        // Whoever has accepted it a while ago does not see this error.
        let _ = if waited && options.auto_review.is_none() {
            store.fail_to_start(round.id, &note)
        } else {
            store.abandon_finalize(round.id, &note)
        };
    };
    let item = &recognize_link(store, herdr, item).inspect_err(|error| give_up(store, error))?;
    close_waiting(herdr, board, item);
    // A test command run without a path has to test the item's checkout.
    let worktree_path = target.worktree_path();
    let cwd = worktree_path.as_deref().map(Path::new);
    let cwd = cwd.unwrap_or(&target.source);
    let planned = Plan::new(store, herdr, board, item, &target, options, None).and_then(|plan| {
        let (mode, label) = (options.workspace_mode, &plan.tab_label);
        let spawn = create_side_tab(store, herdr, board, item, mode, cwd, label)?;
        Ok((plan, spawn))
    });
    let (plan, spawn) = planned.inspect_err(|error| give_up(store, error))?;

    // The round is pending before the agent boots: the TUI can then show "finalizing…"
    // as soon as the tab exists, instead of waiting for herdr to start the agent.
    let source = target.source.to_string_lossy().to_string();
    let pending = store.start_finalize(NewFinalize {
        queued: Some(round.id),
        board_id: board.id,
        key: &item.key,
        agent: &plan.agent,
        pane_id: Some(&spawn.pane_id),
        workspace_id: Some(&spawn.workspace_id),
        tab_id: spawn.tab_id.as_deref(),
        token: &plan.token,
        base_ref: target.base_ref.as_deref(),
        head_ref: target.branch.as_deref(),
        worktree_path: worktree_path.as_deref(),
        source_checkout: Some(source.as_str()),
        auto_review: options.auto_review,
        ahead: None,
    });
    if let Err(error) = pending {
        let error = match error {
            StoreError::LeftMergeQueue(key) => Refusal::MergeCancelled { key }.into(),
            error => anyhow::Error::from(error),
        };
        give_up(store, &error);
        close_start_target(herdr, &spawn);
        return Err(error);
    }

    let boot = Boot {
        herdr,
        board,
        item,
        assignment: Assignment::Finalize,
        kind: &options.agent_kind,
        args: &options.agent_args,
        name: &plan.agent,
        target: &spawn,
    };
    let started = boot.start();
    // Booting takes a while, in which the human may have changed their mind.
    if !store
        .finalize_by_id(round.id)?
        .is_some_and(|it| it.is_pending())
    {
        close_start_target(herdr, &spawn);
        let key = item.key.clone();
        return Err(Refusal::MergeCancelled { key }.into());
    }
    if let Err(error) = started.and_then(|_| boot.brief(&plan.prompt)) {
        if is_waiting(&error) {
            // The tab of a finished round is closed.
            let _ = store.clear_finalize_tab(round.id);
        }
        give_up(store, &error);
        boot.give_up(&error);
        return Err(error);
    }
    // It is at work. Without this the board only takes longer to notice that it stops.
    let _ = store.finalizer_is_briefed(round.id);

    Ok(StartOutcome {
        workspace_id: Some(spawn.workspace_id),
        tab_id: spawn.tab_id,
        pane_id: Some(spawn.pane_id),
        left_open: LeftOpen::of(herdr, store, item)?,
        ..plan.outcome(board, item, target, options)
    })
}

fn outside_review(item: &Item) -> Refusal {
    Refusal::FinalizeOutsideReview {
        key: item.key.clone(),
        status: item.status,
    }
}

/// The commit to merge, if there is nothing left to test: it has passed every check and
/// contains the Base Branch, so the merge does not change what was checked.
fn checked_commit(
    store: &Store,
    item: &Item,
    target: &FinalizeTarget,
    dod: &[DodItem],
) -> anyhow::Result<Option<String>> {
    let (Some(worktree), Some(base)) = (&target.worktree, &target.base_ref) else {
        return Ok(None);
    };
    let Some(passed) = PassedChecks::find(store, dod, item, Path::new(&worktree.path))? else {
        return Ok(None);
    };
    // Git resolves the Base Branch by whatever name it has.
    // Without an answer the finalizer tests, and says what is wrong.
    let is_all = branch_is_merged(&target.repo, base, &passed.commit).unwrap_or(false);
    Ok(is_all.then_some(passed.commit))
}

/// Refuse to finish a `round` that has no branch to merge while the item has one: it has come back
/// since, or an older version has not seen it. The item would be Done without its work. Nobody can
/// tell while the repository is not there.
fn guard_branch_is_known(
    store: &Store,
    board: &Board,
    item: &Item,
    round: &ItemFinalize,
) -> anyhow::Result<()> {
    let branch = worktree_branch(board, item);
    let repo = board.repo_root.as_deref().map(Path::new);
    if repo.is_some_and(|repo| !repo.is_dir())
        && let Some(refusal) = repository_away(store, board, item)?
    {
        return Err(refusal.into());
    }
    if round.head_ref.is_some() || !repo.is_some_and(|repo| local_branch_exists(repo, &branch)) {
        return Ok(());
    }
    Err(anyhow!(
        "{branch} exists, but this merge was started without it; nothing was changed. \
         Accept {} again",
        item.key
    ))
}

/// Merge the tested work into the Base Branch, remove the worktree, move the
/// item to Done, then delete its branch and close the implementation surfaces.
///
/// Only what was accepted is merged ([`new_work`]), and the item is not Done as long as it has more
/// than that. Its agent may commit and report at any moment of this: [`left_over`] says how nothing
/// gets lost in between.
///
/// Done cannot be taken back, so whatever has to succeed comes before it, and
/// the item then stays in Review with nothing closed.
pub fn finish_finalize(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
    token: &str,
    note: Option<&str>,
) -> anyhow::Result<FinalizeFinish> {
    let finalize = store
        .current_finalize(item.id)?
        .filter(ItemFinalize::is_pending)
        .ok_or_else(|| anyhow!("{} has no pending finalize", item.key))?;
    if finalize.token != token {
        return Err(anyhow!(
            "finalize token for {} does not match the finalizer's token",
            item.key
        ));
    }
    if item.status != Status::Review {
        return Err(outside_review(item).into());
    }

    let ahead = store.used_ahead(finalize.id)?;
    let merged = guard_branch_is_known(store, board, item, &finalize)
        .map_err(MergeError::Refused)
        .and_then(|()| merge_round(store, board, config, &finalize, ahead.as_ref()));
    let merged = match merged {
        Ok(merged) => merged,
        Err(MergeError::Retry(error)) => return Err(error),
        Err(MergeError::Refused(error)) => {
            let reason = format!("{error:#}");
            let _ = store.fail_finalize(board.id, &item.key, token, Some(&reason));
            return Err(error);
        }
    };
    complete(store, board, config, item, &finalize, merged, note)
}

/// Merge the tested work of a `round` into its Base Branch. `None` if there is nothing to merge.
/// `ahead` is where it was tested if it was Prepared Ahead.
///
/// Once it is merged, this looks for Extra Changes and records them at once: whatever goes wrong
/// later, the next attempt finds the work merged and does not look again. They keep nothing from
/// being merged, and neither does it if they cannot be found.
pub(super) fn merge_round(
    store: &mut Store,
    board: &Board,
    config: &Config,
    round: &ItemFinalize,
    ahead: Option<&MergeAhead>,
) -> Result<Option<Merged>, MergeError> {
    let (Some(head), Some(base)) = (round.head_ref.as_deref(), round.base_ref.as_deref()) else {
        return Ok(None);
    };
    let repo = round
        .source_checkout
        .as_deref()
        .or(board.repo_root.as_deref())
        .map(PathBuf::from)
        .ok_or_else(|| {
            // Nothing that the finalizer could do about it, but it did nothing wrong either.
            MergeError::Retry(anyhow!("no source checkout recorded for this finalize"))
        })?;
    let built_on = store.was_built_on(round.item_id);
    let accepted = accepted_commit(round);
    let mut merged = merge_into_base(&Merging {
        repo: &repo,
        checkout: round.worktree_path.as_deref().map(Path::new),
        head,
        base,
        ahead,
        accepted,
        is_judged: auto_review::is_on(config, board),
        built_on: &built_on.map_err(anyhow::Error::from)?,
        merge_args: &config.finalize_for(&board.slug).merge_args,
    })?;
    if let (Some(from), Some(accepted)) = (&merged.from, accepted) {
        let work = NewWork {
            repo: &repo,
            checkout: &from.place,
            tested: &from.tested,
            accepted,
            old: &from.old,
        };
        let (extra, problem) = extra_changes::find(&work, extra_changes::LIMIT);
        merged.warnings.extend(problem);
        if !extra.is_empty()
            && let Err(error) = store.record_extra_changes(round.item_id, &extra)
        {
            let problem = format!("the history lacks what merge commits also change: {error}");
            merged.warnings.push(problem);
        }
        merged.extra = extra;
    }
    Ok(Some(merged))
}

/// The commit that was accepted with the merge `round`: what a Reviewer has approved if no human has
/// accepted the item, and otherwise what was there when they did. `None` if that is not on record.
pub(super) fn accepted_commit(round: &ItemFinalize) -> Option<&str> {
    let reviewed = round.reviewed_commit.as_deref();
    reviewed.or(round.accepted_commit.as_deref())
}

/// What an item has that was not accepted with the merge `round`, see [`new_work`]. `None` if there
/// is nothing, or if the Base Branch has it by now.
///
/// Without a branch of its own, an item can have uncommitted work as well, which its agent is not
/// told to commit. Other items may share that checkout, so this is only worth asking if its agent
/// has reported.
pub(super) fn not_accepted(board: &Board, round: &ItemFinalize) -> anyhow::Result<Option<String>> {
    let accepted = accepted_commit(round);
    let place = round.source_checkout.as_deref();
    let Some(repo) = place.or(board.repo_root.as_deref()).map(Path::new) else {
        return Ok(None);
    };
    if let (Some(branch), Some(base)) = (&round.head_ref, &round.base_ref) {
        return new_on_branch(repo, branch, base, accepted);
    }
    let is_same = accepted.is_some() && head(repo).as_deref() == accepted && is_clean(repo)?;
    Ok((!is_same).then(|| "its checkout may have new work".to_string()))
}

/// [`new_work`] on the branch of an item that is to be merged into `base`.
fn new_on_branch(
    repo: &Path,
    branch: &str,
    base: &str,
    accepted: Option<&str>,
) -> anyhow::Result<Option<String>> {
    // Git resolves the Base Branch by whatever name it has.
    match (tip_of(repo, branch), rev_parse(repo, base)) {
        (Some(own), Some(old)) => new_work(repo, branch, &own, accepted, &old),
        _ => Ok(None),
    }
}

fn tip_of(repo: &Path, branch: &str) -> Option<String> {
    rev_parse(repo, &format!("refs/heads/{branch}"))
}

/// What `tested` has that nobody has accepted: commits that are neither in the `accepted` commit
/// nor in the Base Branch, which is at `old`. `what` says in the text what has them.
///
/// Merges do not count. A Finalizer makes such commits, as often as the Base Branch moves on: it
/// brings that in, and resolves the conflicts in the same commit. Nothing else tells its commits
/// from those of the item's agent, because both work as the same user of Git. As whatever a merge
/// brings in does count, only merges of accepted work with the Base Branch get through, and also if
/// the agent has made one. The text of a merge is not looked at: what resolves a conflict can be
/// anything.
///
/// It makes no difference whether the agent has reported what is new: the report can come at any
/// moment, also right after the merge.
pub(super) fn new_work(
    repo: &Path,
    what: &str,
    tested: &str,
    accepted: Option<&str>,
    old: &str,
) -> anyhow::Result<Option<String>> {
    if branch_is_merged(repo, tested, old)? {
        return Ok(None);
    }
    let Some(accepted) = accepted else {
        return Ok(Some(format!(
            "{what} may have commits that were not accepted"
        )));
    };
    let new = new_commits(repo, tested, accepted, old)?;
    let short = short_commit(accepted);
    if !branch_is_merged(repo, accepted, tested)? {
        let instead = match new.is_empty() {
            true => String::new(),
            false => format!(", but {}", listed(&new)),
        };
        return Ok(Some(format!(
            "{what} no longer contains the accepted commit {short}{instead}"
        )));
    }
    let count = match new.len() {
        0 => return Ok(None),
        1 => "a commit that is".to_string(),
        count => format!("{count} commits that are"),
    };
    Ok(Some(format!(
        "{what} has {count} newer than the accepted commit {short}: {}",
        listed(&new)
    )))
}

/// A commit, and the first line of its message.
type NewCommit = (String, String);

/// The commits that `tested` has and that are neither in `accepted` nor in the Base Branch, which is
/// at `old`, apart from merges. The oldest one comes first.
fn new_commits(
    repo: &Path,
    tested: &str,
    accepted: &str,
    old: &str,
) -> anyhow::Result<Vec<NewCommit>> {
    let (not_accepted, not_old) = (format!("^{accepted}"), format!("^{old}"));
    let range = [
        "rev-list",
        "--no-merges",
        "--reverse",
        "--format=%s",
        tested,
        &not_accepted,
        &not_old,
    ];
    let new = git(repo, &range)?;
    let new = String::from_utf8_lossy(&new);
    let mut lines = new.lines();
    let mut commits = Vec::new();
    // Git writes `commit` and the id before what was asked for.
    while let (Some(commit), Some(subject)) = (lines.next(), lines.next()) {
        let commit = commit.trim_start_matches("commit ");
        commits.push((commit.to_string(), subject.to_string()));
    }
    Ok(commits)
}

/// How many commits are named in one text. The human can see all of them with `item diff`.
const LISTED: usize = 8;

fn listed(commits: &[NewCommit]) -> String {
    let named = commits.iter().take(LISTED).map(|(commit, subject)| {
        let named = format!("{} {subject}", short_commit(commit));
        named.trim_end().to_string()
    });
    let named = named.collect::<Vec<_>>().join(", ");
    match commits.len().saturating_sub(LISTED) {
        0 => named,
        more => format!("{named} and {more} more"),
    }
}

/// What has become of the accepted work, for [`stays`].
const NOTHING_MERGED: &str = "nothing was merged";

/// Why an item stays in Review: because of [`what`](new_work) is new. `merged` is what has become of
/// the accepted work, and `is_judged` whether Automatic Review is on.
fn stays(what: &str, merged: &str, is_judged: bool) -> anyhow::Error {
    let next = match is_judged {
        true => {
            "Automatic Review judges what is new once the item's agent has reported it; otherwise \
             look at it, then accept the item again"
        }
        false => "Look at what is new, then accept the item again",
    };
    anyhow!("{what}; {merged}. {next}")
}

/// What keeps an item from going to Done after its merge `round`, and how many reports of its
/// agent that takes into account. Without a branch there is nothing to merge, and only Automatic
/// Review asks whether there is new work (`is_judged`).
///
/// The reports are counted first, and Done is refused if there is another one by then
/// ([`Store::finish_finalize_as_seen`]). An agent commits before it reports, so whatever it has
/// reported is either found here or makes the caller look again. A report that comes after Done is
/// refused.
fn left_over(
    store: &Store,
    board: &Board,
    round: &ItemFinalize,
    is_judged: bool,
) -> anyhow::Result<(u32, Option<String>)> {
    let now = store.finalize_by_id(round.id)?;
    let reports = now.map_or(0, |now| now.reports);
    let has_branch = round.head_ref.is_some() && round.base_ref.is_some();
    let what = match has_branch || (is_judged && reports > 0) {
        true => not_accepted(board, round)?,
        false => None,
    };
    Ok((reports, what))
}

/// Move an item to Done once `look` has found nothing that keeps it from that, and only if its
/// agent has not reported since: then that looks again. It returns how many reports it knows of,
/// see [`left_over`].
fn done(
    store: &mut Store,
    item: &Item,
    round: &ItemFinalize,
    note: Option<&str>,
    commit: Option<&str>,
    mut look: impl FnMut(&mut Store) -> anyhow::Result<u32>,
) -> anyhow::Result<FinalizeOutcome> {
    loop {
        let seen = look(store)?;
        let (board, key, token) = (item.board_id, &item.key, &round.token);
        match store.finish_finalize_as_seen(board, key, token, note, commit, Some(seen)) {
            Err(StoreError::ReportedMeanwhile(_)) => {}
            done => return done.context("complete finalize"),
        }
    }
}

/// What is left to do for an item once its work is `merged`, see [`finish_finalize`].
pub(super) fn complete(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
    finalize: &ItemFinalize,
    mut merged: Option<Merged>,
    note: Option<&str>,
) -> anyhow::Result<FinalizeFinish> {
    let fail = |store: &mut Store, error: &anyhow::Error| {
        let (key, why) = (&item.key, format!("{error:#}"));
        let _ = store.fail_finalize(board.id, key, &finalize.token, Some(&why));
    };
    let is_judged = auto_review::is_on(config, board);
    let rest = match &merged {
        Some(_) => "what was accepted is merged, and the item stays in Review for the rest",
        None => "the item stays in Review",
    };
    let look = |store: &mut Store| -> anyhow::Result<u32> {
        let found = left_over(store, board, finalize, is_judged);
        let found = found.and_then(|(reports, what)| match what {
            None => Ok(reports),
            Some(what) => Err(stays(&what, rest, is_judged)),
        });
        found.inspect_err(|error| fail(store, error))
    };
    // Whoever goes on with the item needs the worktree.
    look(store)?;

    let elsewhere = store.other_session_of_item(item.id)?;
    let finalizer_is_here = store.other_session_of_finalize(finalize.id)?.is_none();

    let herdr = Herdr::new();
    let mut warnings = Vec::new();
    let mut extra_changes = Vec::new();
    if let Some(merged) = &mut merged {
        warnings.append(&mut merged.warnings);
        extra_changes.append(&mut merged.extra);
    }
    let path = finalize.worktree_path.as_deref();
    let branch = finalize.head_ref.as_deref();
    // While Git still knows the worktree. Nothing ends before the item is Done.
    let worktree = path.map(Path::new);
    let leftovers = Leftovers::of_item(store, &herdr, board, item, &[], worktree);
    let worktree_workspace =
        match remove_worktree(store, &herdr, board, item, path, branch, &mut warnings) {
            Ok(workspace) => workspace,
            Err(error) => {
                fail(store, &error);
                return Err(error);
            }
        };
    // If an earlier round has removed the worktree, Herdr cannot say any more which one was its.
    let worktree_workspace = worktree_workspace.or_else(|| {
        let has_branch = elsewhere.is_none() && branch.is_some();
        let workspace = item.workspace_id.as_ref().filter(|_| has_branch)?;
        is_dedicated(&herdr, item, workspace).then(|| workspace.clone())
    });

    // The commit also anchors the Increment in the Sprint Review.
    let commit = merged.as_ref().map(|merged| merged.commit.as_str());
    let outcome = done(store, item, finalize, note, commit, look)?;
    tell_its_machine(store, &outcome.item);
    if let Some(Merged { repo, tip, .. }) = &merged {
        let branch = branch.unwrap_or_default();
        if let Err(error) = delete_branch(repo, branch, tip) {
            warnings.push(format!("branch {branch} was not deleted: {error:#}"));
        }
        earlier_work::forget(repo, &item.key);
    }
    if elsewhere.is_some() {
        // The ids of the item are those of somebody else here.
        let left_open = LeftOpen::of(&herdr, store, item)?.messages();
        warnings.extend(left_open.iter().map(ToString::to_string));
    } else {
        close_implementation_surfaces(
            &herdr,
            board,
            item,
            finalizer_is_here.then_some(finalize),
            worktree_workspace.as_deref(),
            &mut warnings,
        );
    }
    Ok(FinalizeFinish {
        finalize: outcome.finalize,
        item: outcome.item,
        warnings,
        extra_changes,
        worktree_workspace,
        leftovers,
    })
}

/// Why an item's work did not reach its Base Branch, which has not moved then.
#[derive(Debug)]
pub(super) enum MergeError {
    /// The finalizer can put it right and finish again: the round goes on.
    Retry(anyhow::Error),
    /// Only a human can put it right: the round has failed.
    Refused(anyhow::Error),
}

impl From<anyhow::Error> for MergeError {
    fn from(error: anyhow::Error) -> Self {
        Self::Refused(error)
    }
}

/// An item's work in its Base Branch.
#[derive(Debug)]
pub(super) struct Merged {
    repo: PathBuf,
    /// The tip of the Base Branch, which contains the work that was tested.
    pub commit: String,
    /// The tip of the item's branch, which `commit` contains.
    tip: String,
    /// What was merged just now. `None` if the Base Branch had it already.
    from: Option<MergedFrom>,
    extra: Vec<ExtraChanges>,
    /// What went wrong without keeping the work from being merged.
    warnings: Vec<String>,
}

#[derive(Debug)]
struct MergedFrom {
    /// The checkout that it was tested in.
    place: PathBuf,
    tested: String,
    /// Where the Base Branch was before.
    old: String,
}

/// What is to be merged, and all that says whether it may be.
struct Merging<'a> {
    repo: &'a Path,
    /// The checkout of the item, which is on `head`.
    checkout: Option<&'a Path>,
    head: &'a str,
    base: &'a str,
    /// Where it was tested instead, if it was Prepared Ahead.
    ahead: Option<&'a MergeAhead>,
    /// What may get into `base`, apart from merges with that, if it is on record.
    accepted: Option<&'a str>,
    /// Whether Automatic Review judges what is newer.
    is_judged: bool,
    /// What it was ever tested on top of, and that others had not merged at the time.
    built_on: &'a [BuiltOn],
    merge_args: &'a [String],
}

/// Merge `head` into `base`.
///
/// The finalizer has merged `base` into `head` and tested the result in
/// `checkout`, unless that is still the commit that had passed its checks. What
/// `base` gets has to be exactly that, so nothing happens if it has moved on since,
/// and it only moves once everything else is settled.
///
/// What was Prepared Ahead was tested in a checkout of its own, and `head` does not have the
/// merge. It goes from there to `base`, so that `head` never gets a commit of another item.
///
/// Neither `head` nor what was Prepared Ahead may have any other work than what was `accepted`.
fn merge_into_base(merging: &Merging<'_>) -> Result<Merged, MergeError> {
    let &Merging {
        repo, head, base, ..
    } = merging;
    let tip = |branch: &str| {
        rev_parse(repo, &format!("refs/heads/{branch}"))
            .ok_or_else(|| anyhow!("branch {branch} does not exist in {}", repo.display()))
    };
    let merged = |commit: String, tip: String, from: Option<MergedFrom>| Merged {
        repo: repo.to_path_buf(),
        commit,
        tip,
        from,
        extra: Vec::new(),
        warnings: Vec::new(),
    };
    let _turn = take_turn(repo)?;
    let own = tip(head)?;
    let local = local_branch(repo, base);
    let old = match &local {
        Some(local) => tip(local)?,
        None => rev_parse(repo, base).ok_or_else(|| {
            MergeError::Refused(
                Refusal::BaseBranchNotLocal {
                    base: base.to_string(),
                    repo: repo.display().to_string(),
                }
                .into(),
            )
        })?,
    };
    if branch_is_merged(repo, &own, &old)? {
        // An earlier round got this far, or a human merged it.
        return Ok(merged(old, own, None));
    }
    // Work can only be merged into a local branch: a remote-tracking branch or a tag tells
    // where it would go, but moving it would change or replace what it names.
    let Some(local) = local.as_deref() else {
        return Err(MergeError::Refused(
            Refusal::BaseBranchNotLocal {
                base: base.to_string(),
                repo: repo.display().to_string(),
            }
            .into(),
        ));
    };
    let base = local;
    let guard_accepted = |what: &str, commit: &str| {
        guard_foreign(repo, what, commit, &old, merging.built_on)?;
        match new_work(repo, what, commit, merging.accepted, &old)? {
            Some(new) => Err(stays(&new, NOTHING_MERGED, merging.is_judged)),
            None => Ok(()),
        }
    };
    // First: nobody has to test what is not merged anyway.
    guard_accepted(head, &own)?;
    let checkout = merging
        .checkout
        .filter(|checkout| checkout.is_dir())
        .ok_or_else(|| anyhow!("the worktree of {head} is gone, so it cannot be merged"))?;
    let (place, tested) = match merging.ahead {
        Some(ahead) => {
            let place = Path::new(&ahead.checkout);
            let tested = rev_parse(place, "HEAD").ok_or_else(|| {
                let place = place.display();
                anyhow!("{place} is gone, where {head} was tested, so it cannot be merged")
            })?;
            (place, tested)
        }
        None => (checkout, own.clone()),
    };
    let untested = |branch: &str, what: &str| {
        let place = place.display();
        let word = shell_word(branch);
        MergeError::Retry(anyhow!(
            "{branch} has commits that {what} was not tested with; nothing was changed. \
             Run `git merge {word}` and the tests again in {place}, then retry finish"
        ))
    };
    if merging.ahead.is_some() && !branch_is_merged(repo, &own, &tested)? {
        return Err(untested(head, "the merge"));
    }
    let built_on = merging.ahead.map(|ahead| ahead.built_on.as_str());
    if !covers(repo, &tested, &old, built_on)? {
        return Err(untested(base, head));
    }
    if rev_parse(checkout, "HEAD").as_ref() != Some(&own) {
        let checkout = checkout.display();
        return Err(MergeError::Retry(anyhow!(
            "{checkout} is not on {head}, so the tests did not cover that branch; nothing was \
             changed. Check it out there, run the tests again, then retry finish"
        )));
    }
    if merging.ahead.is_some() {
        guard_accepted(PREPARED, &tested)?;
    }
    for checkout in [Some(checkout), merging.ahead.map(|_| place)] {
        let Some(checkout) = checkout else { continue };
        let changes = changes(checkout)?;
        if !changes.is_empty() {
            return Err(MergeError::Refused(anyhow!(
                "{} contains modified or untracked files, which would be lost with it; \
                 commit or remove them, then accept the item again:\n{}",
                checkout.display(),
                changes.trim_end()
            )));
        }
    }

    let is_ahead = merging.ahead.is_some();
    let commit = merge_in_checkout(place, &old, head, &tested, is_ahead, merging.merge_args)?;
    match advance(repo, base, &old, &commit) {
        Ok(()) => {
            let place = place.to_path_buf();
            Ok(merged(commit, own, Some(MergedFrom { place, tested, old })))
        }
        Err(_) if tip(base)? != old => Err(untested(base, head)),
        Err(error) => Err(MergeError::Refused(error)),
    }
}

/// Whether `tested` has all that the Base Branch has at `old`.
///
/// What was Prepared Ahead on top of `built_on` may lack the last commit of the Base Branch: the
/// one that has merged the item before it, and that changes no file.
pub(super) fn covers(
    repo: &Path,
    tested: &str,
    old: &str,
    built_on: Option<&str>,
) -> anyhow::Result<bool> {
    if branch_is_merged(repo, old, tested)? {
        return Ok(true);
    }
    let Some(built_on) = built_on else {
        return Ok(false);
    };
    Ok(branch_is_merged(repo, built_on, tested)? && has_become(repo, old, built_on)?)
}

/// Whether the Base Branch, which is at `base`, has got `built_on` and nothing else.
pub(super) fn has_become(repo: &Path, base: &str, built_on: &str) -> anyhow::Result<bool> {
    Ok(branch_is_merged(repo, built_on, base)? && have_same_files(repo, base, built_on)?)
}

fn have_same_files(repo: &Path, one: &str, other: &str) -> anyhow::Result<bool> {
    let [one, other] = [one, other].map(|commit| format!("{commit}^{{tree}}"));
    let trees = git(repo, &["rev-parse", &one, &other])?;
    let trees = String::from_utf8_lossy(&trees);
    let mut trees = trees.lines();
    Ok(trees.next() == trees.next())
}

/// Refuse what has commits of another item that never got into the Base Branch, which is at
/// `old`: the item was once tested on top of them, and nobody has accepted them with it. That
/// happens in a checkout of its own, so this should find nothing.
fn guard_foreign(
    repo: &Path,
    head: &str,
    tested: &str,
    old: &str,
    built_on: &[BuiltOn],
) -> anyhow::Result<()> {
    for other in built_on {
        let commit = &other.commit;
        // Git may have cleaned it up since, and then nothing contains it.
        if rev_parse(repo, commit).is_none()
            || !branch_is_merged(repo, commit, tested)?
            || branch_is_merged(repo, commit, old)?
            || branch_is_merged(repo, commit, &other.started_from).unwrap_or(false)
        {
            continue;
        }
        return Err(anyhow!(
            "{head} has commit {} of {}, which is not merged; nothing was changed. Take it out \
             of the branch, then accept the item again",
            short_commit(commit),
            other.key
        ));
    }
    Ok(())
}

/// What was Prepared Ahead, in the text of [`new_work`]. It is not on the branch of the item.
const PREPARED: &str = "what was prepared ahead";

/// Refuse what the Finalizer that prepares the item of `round` has `tested` in the checkout `place`,
/// on top of `built_on`, if it has added more than merges to what was accepted.
pub(super) fn guard_prepared(
    place: &Path,
    round: &ItemFinalize,
    tested: &str,
    built_on: &str,
) -> anyhow::Result<()> {
    match new_work(place, PREPARED, tested, accepted_commit(round), built_on)? {
        None => Ok(()),
        Some(what) => Err(anyhow!(
            "{what}; {NOTHING_MERGED}. Nothing of that is on the branch of the item; accept the \
             item again to have it merged without that"
        )),
    }
}

/// Wait until nobody else moves a branch of this repository to what was merged, and keep
/// the next one waiting until the returned file is dropped.
///
/// Git releases the index of a checkout before it moves the branch. Two
/// fast-forwards at once could end with the branch of one and the files of both.
pub(super) fn take_turn(repo: &Path) -> anyhow::Result<File> {
    let directory = git(repo, &["rev-parse", "--git-common-dir"])?;
    let directory = repo.join(String::from_utf8_lossy(&directory).trim());
    File::open(&directory)
        .and_then(|file| file.lock().map(|()| file))
        .with_context(|| format!("lock {}", directory.display()))
}

/// Create the commit that merges `head` into `old`, without moving a branch. `head` was `tested`,
/// or was merged into that if it `is_ahead`.
///
/// `tested` already contains `old`, or something with the same files, so this cannot
/// conflict; it only gives the history the shape `merge_args` asks for. It takes a detached
/// HEAD, but only until this returns: everything else finds the checkout by its branch.
fn merge_in_checkout(
    checkout: &Path,
    old: &str,
    head: &str,
    tested: &str,
    is_ahead: bool,
    merge_args: &[String],
) -> anyhow::Result<String> {
    git_once_unlocked(checkout, &["checkout", "--quiet", "--detach", old])?;
    // Without this the message would say "into HEAD".
    let mut merge = vec!["-c", "merge.suppressDest=HEAD", "merge"];
    merge.extend(merge_args.iter().map(String::as_str));
    // The history names the branch, also if something else has to be merged.
    let message = format!("Merge branch '{head}'");
    if is_ahead && !merge_args.iter().any(|arg| is_message(arg)) {
        merge.extend(["-m", &message]);
    }
    merge.push(if is_ahead { tested } else { head });
    let outcome = git_once_unlocked(checkout, &merge);
    let merged = rev_parse(checkout, "HEAD");
    // Fails when there is no merge left to abort, which is the usual case.
    let _ = git(checkout, &["merge", "--abort"]);
    let back: &[&str] = if is_ahead {
        &["checkout", "--quiet", "--detach", tested]
    } else {
        // Someone may have `head` checked out elsewhere as well.
        &[
            "checkout",
            "--quiet",
            "--ignore-other-worktrees",
            head,
            "--",
        ]
    };
    git_once_unlocked(checkout, back)?;
    outcome.with_context(|| format!("merge {head} after its tests"))?;

    let merged = merged.ok_or_else(|| anyhow!("no merge commit in {}", checkout.display()))?;
    let parents = git(checkout, &["rev-parse", &format!("{merged}^@")])?;
    let parents = String::from_utf8_lossy(&parents);
    if merged != old && merged != tested && !parents.lines().eq([old, tested]) {
        // Nobody has looked at that. It may be on no branch, so this has to name it.
        let new = new_commits(checkout, &merged, tested, old)?.pop();
        let commit = new.map_or(merged, |(commit, _)| commit);
        return Err(anyhow!(
            "somebody has made commit {commit} in {} during the merge; nothing was merged",
            checkout.display()
        ));
    }
    if !branch_is_merged(checkout, tested, &merged)? || !have_same_files(checkout, tested, &merged)?
    {
        return Err(anyhow!(
            "`git merge {}` did not merge {head} as it was tested; check [finalize] merge_args",
            merge_args.join(" ")
        ));
    }
    Ok(merged)
}

/// Whether an argument of `git merge` says what the message of the commit is.
fn is_message(arg: &str) -> bool {
    ["-m", "-F", "--message", "--file"]
        .iter()
        .any(|option| arg.starts_with(option))
}

/// Move `base` from `old` to its descendant `new`, or leave everything alone.
///
/// A checkout on `base` has to move along, or its files would look like a
/// revert of the merge. All other checkouts keep their branch and files.
fn advance(repo: &Path, base: &str, old: &str, new: &str) -> anyhow::Result<()> {
    let Some(checkout) = checkout_on(repo, base)? else {
        let base = format!("refs/heads/{base}");
        // Naming `old` makes Git refuse if another item was merged just now.
        git(repo, &["update-ref", "-m", "finalize", &base, new, old])?;
        return Ok(());
    };
    // Git refuses to overwrite uncommitted changes, but not ignored files unless
    // told so. The last two options rule out what the user may have configured
    // for their own merges.
    let forward = [
        "merge",
        "--ff-only",
        "--quiet",
        "--no-overwrite-ignore",
        "--no-autostash",
        "--no-squash",
        new,
    ];
    git_once_unlocked(&checkout, &forward).with_context(|| {
        format!(
            "{} is on {base} and could not be fast-forwarded",
            checkout.display()
        )
    })?;
    Ok(())
}

/// Delete `branch`, unless it is checked out or no longer on `tested`, which is
/// all that is known to be merged.
///
/// `git branch -d` is no help: it wants the branch merged into whatever the main
/// checkout is on, and `-D` would drop a commit made in the meantime.
pub(super) fn delete_branch(repo: &Path, branch: &str, tested: &str) -> anyhow::Result<()> {
    if let Some(checkout) = checkout_on(repo, branch)? {
        return Err(anyhow!("it is checked out in {}", checkout.display()));
    }
    let reference = format!("refs/heads/{branch}");
    // Naming `tested` makes Git compare and delete in one step.
    match git(repo, &["update-ref", "-d", &reference, tested]) {
        Ok(_) => {}
        Err(_) if rev_parse(repo, &reference).is_some_and(|tip| tip != tested) => {
            return Err(anyhow!("it has changed since it was tested and merged"));
        }
        Err(error) => return Err(error),
    }
    // A new branch of that name would inherit its settings, such as the upstream.
    // Most branches have none, and then this fails.
    let settings = format!("branch.{branch}");
    let _ = git(repo, &["config", "--local", "--remove-section", &settings]);
    Ok(())
}

/// Like [`git`], but waits up to two seconds for the index of the checkout. An
/// editor locks it for a moment whenever it refreshes its Git status.
pub(super) fn git_once_unlocked(checkout: &Path, args: &[&str]) -> anyhow::Result<Vec<u8>> {
    for _ in 0..20 {
        match git(checkout, args) {
            Err(error) if error.to_string().contains("index.lock") => {
                std::thread::sleep(Duration::from_millis(100));
            }
            outcome => return outcome,
        }
    }
    git(checkout, args)
}

/// The checkout that is on `branch`, be it the main one or a linked worktree.
pub(super) fn checkout_on(repo: &Path, branch: &str) -> anyhow::Result<Option<PathBuf>> {
    let listing = git(repo, &["worktree", "list", "--porcelain"])?;
    let on_branch = format!("branch refs/heads/{branch}");
    Ok(String::from_utf8_lossy(&listing)
        .split("\n\n")
        .filter(|entry| entry.lines().any(|line| line == on_branch))
        .filter_map(|entry| entry.lines().next()?.strip_prefix("worktree "))
        .map(PathBuf::from)
        // Git also lists worktrees whose directory was deleted.
        .find(|path| path.is_dir()))
}

pub(super) fn rev_parse(repo: &std::path::Path, reference: &str) -> Option<String> {
    let output = process::output(
        Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["rev-parse", "--verify", "--quiet"])
            .arg(format!("{reference}^{{commit}}")),
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let commit = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!commit.is_empty()).then_some(commit)
}

/// Remove an item's checkout, which is at `path` and on `branch`, and return the workspace Herdr
/// has open for it, unless others are at work in there.
///
/// An earlier attempt may have removed it. Then another checkout on the branch is somebody else's,
/// and so is one of another branch that is at `path` by now: both stay. So does one that the board
/// has not created, whoever names its path here.
///
/// This is only the first half of `herdr worktree remove`, which also closes the
/// workspace and so would kill a finalizer in there before Done is recorded.
pub(super) fn remove_worktree(
    store: &Store,
    herdr: &Herdr,
    board: &Board,
    item: &Item,
    path: Option<&str>,
    branch: Option<&str>,
    warnings: &mut Vec<String>,
) -> anyhow::Result<Option<String>> {
    let (Some(repo), Some(path)) = (board.repo_root.as_deref().map(PathBuf::from), path) else {
        return Ok(None);
    };
    // Others may be starting at the moment, and could stumble over what is half removed.
    // The merge is done, so it is not worth failing if they take long.
    let _alone = hold_worktrees(&repo, REMOVAL_LIMIT).ok();
    let registered = registered_at(&repo, path)?;
    if let Some(on) = &registered
        && on.as_deref() != branch
    {
        let on = on.as_deref().unwrap_or("no branch");
        warnings.push(format!("worktree {path} stays: it is on {on} by now"));
        return Ok(None);
    }
    let own = OwnWorktree::of(store, &repo, item, &worktree_branch(board, item))?;
    if registered.is_some() && !own.is_at(Path::new(path)) {
        warnings.push(format!(
            "worktree {path} stays: the board has not created it"
        ));
        return Ok(None);
    }
    let listed = match herdr.worktree_list(&repo) {
        Ok(listed) => Some(listed),
        Err(error) => {
            warnings.push(format!("herdr worktree list failed: {error}"));
            None
        }
    };
    let entry = listed.as_ref().and_then(|listed| {
        let mut worktrees = listed.worktrees.iter();
        worktrees.find(|entry| same_path(Path::new(&entry.path), Path::new(path)))
    });
    let Some(entry) = entry else {
        // Herdr no longer knows the worktree; make sure Git does not either.
        if registered.is_some() {
            git_worktree_remove(&repo, path)?;
        }
        return Ok(None);
    };
    if !entry.is_linked_worktree {
        // Never remove the source checkout.
        return Ok(None);
    }

    if registered.is_some() {
        git_worktree_remove(&repo, &entry.path)?;
    } else {
        warnings.push(format!("worktree {} was already gone", entry.path));
    }
    let own = listed
        .as_ref()
        .map(|listed| own_workspace(store, herdr, listed, entry));
    Ok(match own {
        Some(Ok(OwnWorkspace::Open(workspace))) => Some(workspace),
        Some(Err(error)) => {
            warnings.push(format!("its workspace stays open: {error:#}"));
            None
        }
        _ => None,
    })
}

/// Close what `item` has in this Herdr session, except for what the Finalizer runs
/// in. `finalize` is its round if it is in this session as well.
fn close_implementation_surfaces(
    herdr: &Herdr,
    board: &Board,
    item: &Item,
    finalize: Option<&ItemFinalize>,
    worktree_workspace: Option<&str>,
    warnings: &mut Vec<String>,
) {
    let item_workspace = item.workspace_id.as_deref();
    if item_workspace.is_some() && item_workspace == worktree_workspace {
        // The caller closes it, with every tab in it.
        return;
    }
    let finalizer_workspace = finalize.and_then(|round| round.workspace_id.as_deref());
    let finalizer_tab = finalize.and_then(|round| round.tab_id.as_deref());
    let board_workspace = board.workspace_id.as_deref();

    // A shared-mode item is one tab in the board workspace. A dedicated item
    // workspace is closed as a whole, unless it is the finalizer's own.
    let dedicated = item_workspace.filter(|workspace| {
        Some(*workspace) != board_workspace
            && Some(*workspace) != finalizer_workspace
            && is_dedicated(herdr, item, workspace)
    });
    if let Some(workspace) = dedicated
        && let Err(error) =
            close_workspace(herdr, workspace, board.repo_root.as_deref().map(Path::new))
    {
        warnings.push(format!("close workspace {workspace}: {error}"));
    }

    if let Some(tab) = item.tab_id.as_deref()
        && Some(tab) != finalizer_tab
        && dedicated.is_none()
        && let Err(error) = close_tab(herdr, tab)
    {
        warnings.push(format!("close tab {tab}: {error}"));
    }
}

/// Whether `workspace` is open and was opened for `item`. Anything else is the human's, or that of
/// other items, whatever the item has a tab in there for.
fn is_dedicated(herdr: &Herdr, item: &Item, workspace: &str) -> bool {
    let open = herdr.workspaces().map(|list| list.workspaces);
    let mut open = open.iter().flatten();
    open.any(|it| it.workspace_id == workspace && is_opened_for(item, it))
}

/// What to merge and to test for an item that is Prepared Ahead, and what comes of it. `others`
/// are the checkouts to leave alone.
fn how_to_prepare_ahead(
    ahead: &MergeAhead,
    branch: &str,
    base: &str,
    others: [&str; 2],
    language: &AgentLanguage,
) -> String {
    let (checkout, first, commit) = (&ahead.checkout, &ahead.after, &ahead.built_on);
    let [own, source] = others;
    let path = shell_quote(checkout);
    let message = shell_quote(&format!("Merge {first} into {branch}"));
    if language.is_chinese() {
        format!(
            "前一项 {first} 正在合并到 `{base}`，接下来就轮到这一项。你来提前准备它，轮到它时就只剩最后的合并。\n\
该工作项的改动在分支 `{branch}` 上，要合并到的基础分支是 `{base}`。{checkout} 是专门为此准备的检出目录：\
它在该分支的最新提交上，但不在任何分支上（detached HEAD）。先在这个目录里合入 `{base}` 加上 {first} 之后的内容，\
也就是提交 {commit}，再在这个目录里运行测试：\n\
  git -C {path} merge -m {message} {commit}\n\
即使显示 Already up to date 也要测试。只在这个目录里操作：不要改动 {own} 和 {source}，\
也不要检出、移动 `{branch}` 或 `{base}`，或者在它们上面提交：{first} 合并以前，它的提交不能进入这个工作项的分支。\n\
如果 {first} 最后没有合并，或者 `{base}` 有了别的提交，你准备的结果就作废：你的标签页会被关闭，这一项之后照常合并。\
这不算这一项失败，你什么都不用做。如果命令说这一项不再提前准备了（not prepared ahead any more），也到此为止。\
你记录的失败也只在 {first} 合并以后才算数。\n\
如果 finish 要求重试，说明什么都没有改动：按它的提示处理，再运行 finish。其他错误都已记录，到此为止即可。"
        )
    } else {
        format!(
            "The item before this one, {first}, is being merged into `{base}` right now, and this one \
is next. You prepare it ahead, so that only the last merge is left when its turn comes.\n\
The item's work is on branch `{branch}`, and its Base Branch is `{base}`. {checkout} is a checkout \
made for this: it is at the last commit of that branch, but on no branch (detached HEAD). Bring in \
there what `{base}` will be with {first}, which is commit {commit}, then run the tests there:\n\
  git -C {path} merge -m {message} {commit}\n\
Test even if it says Already up to date. Work only in that checkout: leave {own} and {source} \
alone, and do not check out, move or commit to `{branch}` or `{base}`. As long as {first} is not \
merged, its commits must not get onto the branch of this item.\n\
If {first} is not merged after all, or `{base}` gets other commits, what you have prepared does not \
count: your tab is closed, and this item is merged in the ordinary way later. That is no failure of \
this item, and you do not have to do anything. If a command says that the item is not prepared ahead \
any more, stop there as well. A failure that you record only counts once {first} is merged, too.\n\
If finish asks you to retry, nothing has changed: do what it says, then run finish again. Any other \
error is already recorded, so stop there."
        )
    }
}

/// How an agent should call this very build: by name when a shell would find
/// it under that name, by its quoted path otherwise.
///
/// Herdr does not put plugins on PATH, and older builds stay on disk after an
/// update. An agent that had to look for the CLI could pick one of those, and
/// would then finish the way that version did.
pub(super) fn own_command() -> String {
    let name = "herdr-scrum";
    let Ok(exe) = std::env::current_exe().and_then(|exe| exe.canonicalize()) else {
        return name.to_string();
    };
    // The board often runs with the Herdr server's bare PATH. An agent's shell
    // reads the user's startup files and usually has ~/.local/bin on top.
    let path = std::env::var_os("PATH").unwrap_or_default();
    let local = std::env::var_os("HOME").map(|home| Path::new(&home).join(".local/bin"));
    let found = std::env::split_paths(&path)
        .chain(local)
        .map(|dir| dir.join(name))
        .find(|file| file.is_file());
    if found.and_then(|file| file.canonicalize().ok()).as_ref() == Some(&exe) {
        return name.to_string();
    }
    shell_quote(&exe.to_string_lossy())
}

pub fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// `text` as one word of a shell command. It is quoted only if it has to be, so
/// that an ordinary name stays as it is and a placeholder works inside the user's
/// own quotes as well.
pub fn shell_word(text: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "-_./+@%:,=".contains(c);
    if !text.is_empty() && text.chars().all(plain) {
        text.to_string()
    } else {
        shell_quote(text)
    }
}

/// The one place of the brief that says it. `ahead` is set if the item is Prepared Ahead.
fn what_finish_does(
    target: &FinalizeTarget,
    ahead: Option<&MergeAhead>,
    language: &AgentLanguage,
) -> String {
    let merges = target.branch.is_some();
    let steps = match (language.is_chinese(), merges) {
        (true, _) if target.is_merged() => {
            "把工作项移到 Done、删除已合并的工作项分支，最后关闭实现工作区/标签页/Agent。"
        }
        (false, _) if target.is_merged() => {
            "moves the item to Done, deletes the item's merged branch, and closes the \
implementation workspace/tab/agent last."
        }
        (true, true) => {
            "合并到基础分支、移除 Git worktree、把工作项移到 Done、删除已合并的工作项分支，\
最后关闭实现工作区/标签页/Agent。"
        }
        (true, false) => "把工作项移到 Done，最后关闭实现工作区/标签页/Agent。",
        (false, true) => {
            "merges into the Base Branch, removes the Git worktree, moves the item to Done, \
deletes the item's merged branch, and closes the implementation workspace/tab/agent last."
        }
        (false, false) => {
            "moves the item to Done and closes the implementation workspace/tab/agent last."
        }
    };
    match (language.is_chinese(), ahead.map(|ahead| &ahead.after)) {
        (true, None) => format!("finish 命令会{steps}"),
        (false, None) => format!("The finish command {steps}"),
        (true, Some(first)) => format!(
            "如果 {first} 还在合并，finish 命令只记录这一项已经准备好：{first} 合并后，这一项会自动合并，不再测试。\
如果 {first} 那时已经合并，finish 命令会{steps}"
        ),
        (false, Some(first)) => format!(
            "If {first} is still being merged, the finish command only records that this item is \
ready: it is merged by itself right after {first}, without another test. If {first} is merged by \
then, the finish command {steps}"
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_finalize_prompt(
    board: &Board,
    item: &Item,
    target: &FinalizeTarget,
    ahead: Option<&MergeAhead>,
    checked: Option<&str>,
    token: &str,
    approved: Option<&AutoReview>,
    returns_unmerged: bool,
    language: &AgentLanguage,
    agent_test_max_mins: u64,
) -> String {
    let none = if language.is_chinese() {
        "（无）"
    } else {
        "(none)"
    };
    let acceptance = item.acceptance.as_deref().unwrap_or(none);
    let description = item.description.as_deref().unwrap_or(none);
    let scrum = own_command();
    let merge = match (
        target.branch.as_deref(),
        target.base_ref.as_deref(),
        target.worktree_path().as_deref(),
        ahead,
    ) {
        (Some(branch), Some(base), Some(worktree), Some(ahead)) => {
            let source = target.source.display().to_string();
            how_to_prepare_ahead(ahead, branch, base, [worktree, &source], language)
        }
        (Some(branch), Some(base), Some(worktree), None) => {
            let source = target.source.display();
            let path = shell_quote(worktree);
            let base_word = shell_word(base);
            // Its HEAD tells whether anything is new, also what somebody committed on the
            // branch in the meantime.
            let steps = match (language.is_chinese(), checked) {
                (true, None) => format!(
                    "先在这个目录里合入 `{base}`，再在这个目录里运行测试：\n\
  git -C {path} merge {base_word}\n\
即使显示 Already up to date 也要测试。"
                ),
                (true, Some(commit)) => format!(
                    "提交 {commit} 已经通过完成定义的全部校验，而且 `{base}` 没有新提交。\
在这个目录里合入 `{base}`，确认仍然如此：\n\
  git -C {path} merge {base_word} && git -C {path} rev-parse HEAD\n\
如果 HEAD 还是上面的提交，要合并的就是已经校验过的内容：不要再测试，直接运行 finish。\
如果不是，就是有了新提交：先在这个目录里运行测试。"
                ),
                (false, None) => format!(
                    "Bring in `{base}` in that checkout, then run the tests there:\n\
  git -C {path} merge {base_word}\n\
Test even if it says Already up to date. "
                ),
                (false, Some(commit)) => format!(
                    "Commit {commit} has passed every check of the Definition of Done, and `{base}` \
has nothing new. Bring in `{base}` in that checkout to make sure that this is still so:\n\
  git -C {path} merge {base_word} && git -C {path} rev-parse HEAD\n\
If HEAD is still the commit above, you merge exactly what was checked: do not test it again, and run \
finish right away. If it is not, there are new commits: run the tests in that checkout first. "
                ),
            };
            if language.is_chinese() {
                format!(
                    "该工作项的改动在分支 `{branch}` 上，检出目录是 {worktree}，要合并到的基础分支是 `{base}`。\n\
{steps}只在这个目录里操作：不要检出、合并到或移动 `{base}`，也不要改动 {source}。\n\
如果 finish 要求重试（通常是因为 `{base}` 在此期间有了新提交），说明什么都没有改动：按它的提示重新合并和测试，再运行 finish。其他错误都已记录为失败，到此为止即可。"
                )
            } else {
                format!(
                    "The item's work is on branch `{branch}`, checked out in {worktree}. Its Base Branch is `{base}`.\n\
{steps}Work only in that checkout: do not check out, merge into or \
move `{base}`, and leave {source} alone.\n\
If finish asks you to retry, usually because `{base}` has new commits by now, nothing has changed: merge \
and test again as it says, then run finish again. Any other error is already recorded as a failure, so stop there."
                )
            }
        }
        (Some(branch), Some(base), None, _) if language.is_chinese() => format!(
            "该工作项的分支 `{branch}` 已经合并到基础分支 `{base}`，worktree 也已经移除，\
例如之前的合并在工作项移到 Done 之前中断了。没有需要合并或测试的内容，直接运行 finish，由它完成剩下的步骤。"
        ),
        (Some(branch), Some(base), None, _) => format!(
            "The item's branch `{branch}` is already merged into its Base Branch `{base}`, and its \
worktree is gone, for example because an earlier merge was interrupted before the item was moved to \
Done. There is nothing to merge or to test. Run finish right away; it does the rest."
        ),
        _ if language.is_chinese() => {
            "没有可合并的关联 worktree 分支。请验证结果后继续。".to_string()
        }
        _ => "There is no linked worktree branch to merge. Verify the result and continue."
            .to_string(),
    };

    let accepted = match (language.is_chinese(), approved) {
        (true, None) => "人工已从 Review 接受了该工作项".to_string(),
        (false, None) => "A human accepted this item from Review".to_string(),
        (true, Some(review)) => match &review.commit {
            Some(commit) => format!(
                "Reviewer 通过了提交 {}，自动审核（Automatic Review）随即接受了该工作项，没有人看过",
                short_commit(commit)
            ),
            None => "Reviewer 通过后，自动审核（Automatic Review）随即接受了该工作项，没有人看过"
                .to_string(),
        },
        (false, Some(review)) => match &review.commit {
            Some(commit) => format!(
                "Automatic Review accepted this item without a human once a Reviewer had approved \
commit {}",
                short_commit(commit)
            ),
            None => "Automatic Review accepted this item without a human once a Reviewer had \
approved it"
                .to_string(),
        },
    };
    // What to do if the code has to change is said with `--needs-rework`, if there is that.
    let needs_rework = approved.is_some() && returns_unmerged;
    // `finish` lets nothing through that is newer than the acceptance.
    let is_merged_as_is = approved.is_none() && target.worktree.is_some();
    let only_merge = match (language.is_chinese(), approved.is_some(), needs_rework) {
        (true, false, _) if is_merged_as_is => {
            "- 除了合入基础分支的合并提交，不要提交任何改动，冲突的解决也放在这个合并提交里：\
finish 会拒绝接受之后的新提交。如果必须改代码测试才能通过，就记录失败。\n"
        }
        (false, false, _) if is_merged_as_is => {
            "- Commit nothing but the merge of the Base Branch, with what resolves its conflicts in \
that same commit: finish refuses commits that are newer than the acceptance. If the tests only pass \
with a change to the code, record the failure.\n"
        }
        (_, false, _) => "",
        (true, true, true) => {
            "- 除了合入基础分支的合并提交，不要提交任何改动，冲突的解决也放在这个合并提交里：\
finish 会拒绝没有审核过的提交。\n"
        }
        (true, true, false) => {
            "- 除了合入基础分支的合并提交，不要提交任何改动，冲突的解决也放在这个合并提交里：\
finish 会拒绝没有审核过的提交。如果必须改代码测试才能通过，就记录失败。\n"
        }
        (false, true, true) => {
            "- Commit nothing but the merge of the Base Branch, with what resolves its conflicts in \
that same commit: finish refuses commits that no Reviewer has seen.\n"
        }
        (false, true, false) => {
            "- Commit nothing but the merge of the Base Branch, with what resolves its conflicts in \
that same commit: finish refuses commits that no Reviewer has seen. If the tests only pass with a \
change to the code, record the failure.\n"
        }
    };

    let is_tested = checked.is_some() || target.is_merged();
    let run_tests = match (language.is_chinese(), is_tested) {
        (true, false) => "合并后运行相关测试或构建命令。没有通过就不要运行 finish。",
        (true, true) => "有新提交时，合并后运行相关测试或构建命令，没有通过就不要运行 finish。",
        (false, false) => {
            "Run the relevant tests or build commands after merging. Never run finish unless they \
             pass."
        }
        (false, true) => {
            "If there are new commits, run the relevant tests or build commands after merging, and \
             do not run finish unless they pass."
        }
    };

    let key = &item.key;
    let test_command = format!(
        "{scrum} --board {} item finalize test {key} --token {token} --",
        board.slug
    );
    let how_to_test = brief_rule(
        Tester::Finalizer,
        &test_command,
        language,
        agent_test_max_mins,
    );
    let fail = format!("{scrum} --board {} item finalize fail {key}", board.slug);
    // The plain command comes last: it is the one for everything else.
    // An agent that gets the item back works where its branch is checked out.
    let where_it_is = match (language.is_chinese(), ahead) {
        (true, None) => "，以及合并提交还在分支上还是已经撤销。\
之后它会在同一个检出目录里工作，所以先结束或撤销没有完成的合并，并把这个命令作为最后一步"
            .to_string(),
        (true, Some(ahead)) => format!(
            "，以及这是和 {} 合在一起后才出现的：它的分支上没有你的合并，也看不到你的检出目录。\
把这个命令作为最后一步",
            ahead.after
        ),
        (false, None) => ", and whether the merge is still on the branch or undone. It goes on in \
the same checkout, so conclude or undo an unfinished merge first, and make this command your last \
step"
            .to_string(),
        (false, Some(ahead)) => format!(
            ", and that it happened together with {}: your merge is not on its branch, and it does \
not see your checkout. Make this command your last step",
            ahead.after
        ),
    };
    let on_failure = match (language.is_chinese(), needs_rework) {
        (true, false) => format!(
            "如果合并或测试失败，让工作项留在 Review 并记录原因：\n  \
{fail} --note \"...\" --token {token}"
        ),
        (false, false) => format!(
            "If the merge or tests fail, leave the item in Review and record why:\n  \
{fail} --note \"...\" --token {token}"
        ),
        (true, true) => format!(
            "如果必须修改这个工作项的代码才能合并，加上 `--needs-rework` 记录失败：\
它和基础分支合在一起后测试不通过，或者冲突的解决方式不明确。\
工作项会自动退回给它的 Agent 返工，然后重新审核和合并。\
`--note` 就是那个 Agent 看到的原因：写清哪些测试失败或哪里冲突、你认为的原因{where_it_is}：\n  \
{fail} --needs-rework --note \"...\" --token {token}\n\n\
其他失败（例如环境或权限问题，或者只有基础分支时测试也不通过）改这个工作项解决不了，由人处理。\
让工作项留在 Review 并记录原因：\n  \
{fail} --note \"...\" --token {token}"
        ),
        (false, true) => format!(
            "If the item cannot be merged without a change to its code, record the failure with \
`--needs-rework`: the tests fail on it together with the Base Branch, or it is not obvious how to \
resolve a conflict. The item then goes back to its agent for Rework by itself, and is reviewed and \
merged again. That agent gets your `--note` as the reason: say which tests fail or what conflicts, \
what you think the cause is{where_it_is}:\n  \
{fail} --needs-rework --note \"...\" --token {token}\n\n\
Any other failure is for a human, because no change to this item would help: a problem with the \
environment or permissions, for example, or tests that also fail on the Base Branch alone. Leave \
the item in Review and record why:\n  \
{fail} --note \"...\" --token {token}"
        ),
    };

    let what_finish_does = what_finish_does(target, ahead, language);

    let mut prompt = if language.is_chinese() {
        format!(
            "完成 Scrum 工作项 {key}：{title}\n\n\
源检出：{source}\n\
仓库：{repo}\n\
看板：{board}\n\
类型：{kind}\n\
优先级：P{priority}\n\n\
描述：\n{description}\n\n\
验收标准：\n{acceptance}\n\n\
你是收尾 Agent（finalizer）。{accepted}，因此只有你的合并与清理成功，它才能进入 Done。\n\n\
{merge}\n\n\
规则：\n\
- 只在本地合并。不要推送、不要改写历史、不要强制合并。\n\
- 如果合并冲突，只在解决方式显然时解决并提交，否则用 `git merge --abort` 撤销并记录失败。\n\
- {run_tests}\n\
- {how_to_test}\n\
{only_merge}\
- 不要提交或删除不是你产生的未提交改动，应停止并记录失败。\n\
- 绝不要打印或分享 token；只在这里给出的命令中使用它。\n\n\
成功时，照抄以下命令记录完成：\n\
  {scrum} --board {board} item finalize finish {key} --note \"...\" --token {token}\n\n\
{on_failure}\n\n\
{what_finish_does}\
如果你就运行在那个工作区里，你会随它一起结束：把 finish 作为最后一步，要交代的都写进 --note。\n\n\
运行 finish 或 fail 之前不要停下，除非有问题要问人；得到答复后接着做，这两条命令仍然有效。\
如果命令说没有待处理的合并（no pending finalize），或者 token 不符，说明人已经接着处理了：到此为止，也不要再合并。",
            title = item.title,
            kind = item.kind,
            priority = item.priority,
            description = description,
            acceptance = acceptance,
            source = target.source.display(),
            repo = target.repo.display(),
            board = board.slug,
            merge = merge,
            token = token,
        )
    } else {
        format!(
            "Finalize Scrum item {key}: {title}\n\n\
Source checkout: {source}\n\
Repository: {repo}\n\
Board: {board}\n\
Type: {kind}\n\
Priority: P{priority}\n\n\
Description:\n{description}\n\n\
Acceptance criteria:\n{acceptance}\n\n\
You are the finalizer. {accepted}, so it must not move to Done \
until your merge and cleanup succeed.\n\n\
{merge}\n\n\
Rules:\n\
- Merge locally only. Do not push, do not rewrite history, and do not force a merge.\n\
- If the merge conflicts, resolve and commit it only when the resolution is obvious. Otherwise \
undo it with `git merge --abort` and record the failure.\n\
- {run_tests}\n\
- {how_to_test}\n\
{only_merge}\
- Do not commit or delete uncommitted changes that are not yours. Stop and record the failure.\n\
- Never print or share the token; use it only in the commands given here.\n\n\
On success, record completion with this exact command:\n\
  {scrum} --board {board} item finalize finish {key} --note \"...\" --token {token}\n\n\
{on_failure}\n\n\
{what_finish_does} If you run in that workspace, you are closed with it: make finish your last step \
and put everything worth keeping in `--note`.\n\n\
Do not stop before you have run finish or fail, unless you have a question for the human. Go on after \
the answer: both commands still work. If a command says that there is no pending finalize or that the \
token does not match, a human went on without you: stop there, and do not merge anything.",
            title = item.title,
            kind = item.kind,
            priority = item.priority,
            description = description,
            acceptance = acceptance,
            source = target.source.display(),
            repo = target.repo.display(),
            board = board.slug,
            merge = merge,
            token = token,
        )
    };

    if let Some(directive) = language.reply_directive() {
        prompt.push_str("\n\n");
        prompt.push_str(&directive);
    }
    prompt
}

fn item_label(item: &Item) -> String {
    let mut label = format!("[{}] {}", item.key, item.title);
    if label.chars().count() > 80 {
        label = label.chars().take(77).collect::<String>() + "...";
    }
    label
}

pub fn branch_is_merged(repo: &Path, head: &str, base: &str) -> anyhow::Result<bool> {
    let output = process::output(
        Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["merge-base", "--is-ancestor"])
            .args([head, base]),
    )
    .with_context(|| format!("run git merge-base in {}", repo.display()))?;
    if output.status.success() {
        return Ok(true);
    }
    if output.status.code() == Some(1) {
        return Ok(false);
    }
    Err(anyhow!(
        "git merge-base --is-ancestor {head} {base} failed in {}: {}",
        repo.display(),
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

/// The short name of the local branch that `base` names, if it names one.
pub(super) fn local_branch(repo: &Path, base: &str) -> Option<String> {
    let branch = base.strip_prefix("refs/heads/").unwrap_or(base);
    local_branch_exists(repo, branch).then(|| branch.to_string())
}

/// The Base Branch of an item if that has all commits of its `branch`. `None` without a branch, and
/// if Git cannot say. `configured` is the Base Branch in the settings of the board.
///
/// Git resolves the Base Branch by whatever name it has: a local branch, a remote-tracking branch
/// or a tag. A name Git cannot resolve counts as not merged.
pub(super) fn merged_into(
    repo: &Path,
    item: &Item,
    branch: &str,
    configured: Option<&str>,
) -> Option<String> {
    let tip = rev_parse(repo, &format!("refs/heads/{branch}"))?;
    let base = started_base_branch(repo, item, branch, configured).ok()?;
    let is_merged = branch_is_merged(repo, &tip, &base);
    is_merged.unwrap_or(false).then_some(base)
}

pub(super) fn worktree_registered(repo: &Path, path: &str) -> anyhow::Result<bool> {
    let target = Path::new(path);
    Ok(git_worktree_paths(repo)?
        .iter()
        .any(|entry| same_path(entry, target)))
}

/// What Git has checked out in the worktree at `path`: a branch, or `Some(None)` for a detached HEAD.
/// `None` if there is no worktree.
fn registered_at(repo: &Path, path: &str) -> anyhow::Result<Option<Option<String>>> {
    let listing = git(repo, &["worktree", "list", "--porcelain"])?;
    let listing = String::from_utf8_lossy(&listing);
    let mut entries = listing.split("\n\n");
    let entry = entries.find(|entry| {
        let first = entry.lines().next();
        let place = first.and_then(|line| line.strip_prefix("worktree "));
        place.is_some_and(|place| same_path(Path::new(place), Path::new(path)))
    });
    Ok(entry.map(|entry| {
        let mut lines = entry.lines();
        let branch = lines.find_map(|line| line.strip_prefix("branch refs/heads/"));
        branch.map(ToString::to_string)
    }))
}

/// Git canonicalises worktree paths (`/var/...` may be reported as
/// `/private/var/...` on macOS), so compare resolved paths when possible.
pub(super) fn same_path(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn git_worktree_paths(repo: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let output = git(repo, &["worktree", "list", "--porcelain"])?;
    let mut paths = Vec::new();
    for line in String::from_utf8_lossy(&output).lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            paths.push(PathBuf::from(path.trim()));
        }
    }
    Ok(paths)
}

fn git_worktree_remove(repo: &Path, path: &str) -> anyhow::Result<()> {
    let output = process::output(
        Command::new("git")
            .arg("-C")
            .arg(repo)
            // Git only refuses to delete the untracked files that it would show.
            .args(["-c", "status.showUntrackedFiles=normal"])
            .args(["worktree", "remove", path]),
    )
    .with_context(|| format!("run git worktree remove in {}", repo.display()))?;
    if output.status.success() {
        return Ok(());
    }
    Err(anyhow!(
        "git worktree remove {path} failed in {}: {}",
        repo.display(),
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

pub(super) fn git(repo: &Path, args: &[&str]) -> anyhow::Result<Vec<u8>> {
    let output = process::output(Command::new("git").arg("-C").arg(repo).args(args))
        .with_context(|| format!("run git {} in {}", args.join(" "), repo.display()))?;
    if !output.status.success() {
        return Err(anyhow!(
            "git {} failed in {}: {}",
            args.join(" "),
            repo.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{AheadState, AutoReviewStep};
    use crate::service::bundle::tests::{identify, shell};
    use crate::service::moves::tests::new_item;

    /// A repository on `main`, and a worktree with one commit for each branch.
    fn repository(branches: &[&str]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).expect("mkdir");
        run(&repo, &["init", "-q", "-b", "main"]);
        identify(&repo);
        run(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
        for branch in branches {
            let checkout = dir.path().join(branch);
            let path = checkout.to_str().expect("utf8");
            run(&repo, &["worktree", "add", "-q", "-b", branch, path]);
            std::fs::write(checkout.join(branch), "work\n").expect("write");
            run(&checkout, &["add", "."]);
            run(&checkout, &["commit", "-q", "-m", branch]);
        }
        (dir, repo)
    }

    fn run(repo: &Path, args: &[&str]) {
        git(repo, args).expect("git");
    }

    /// The branch is merged as it is now, and was accepted like that.
    fn finish(repo: &Path, branch: &str) -> Result<Merged, MergeError> {
        let accepted = tip_of(repo, branch);
        merge(repo, branch, None, accepted.as_deref(), &[])
    }

    fn refused(result: Result<Merged, MergeError>) -> String {
        match result {
            Err(MergeError::Refused(error)) => error.to_string(),
            other => panic!("{other:?}"),
        }
    }

    fn merge(
        repo: &Path,
        branch: &str,
        ahead: Option<&MergeAhead>,
        accepted: Option<&str>,
        built_on: &[BuiltOn],
    ) -> Result<Merged, MergeError> {
        merge_into_base(&Merging {
            repo,
            checkout: Some(&repo.with_file_name(branch)),
            head: branch,
            base: "main",
            ahead,
            accepted,
            is_judged: false,
            built_on,
            merge_args: &["--no-ff".to_string()],
        })
    }

    /// The Finalizer brings in the Base Branch, again if that moves on, and resolves the conflicts.
    #[test]
    fn what_the_finalizer_merges_does_not_count_as_new() {
        let (dir, repo) = repository(&["one", "two", "three"]);
        let accepted = tip_of(&repo, "one").expect("one");
        let one = dir.path().join("one");
        run(&repo, &["merge", "-q", "--no-ff", "two"]);
        run(&one, &["merge", "-q", "main"]);
        run(&repo, &["merge", "-q", "--no-ff", "three"]);
        std::fs::write(repo.join("one"), "main\n").expect("write");
        run(&repo, &["add", "."]);
        run(&repo, &["commit", "-q", "-m", "conflict"]);
        git(&one, &["merge", "-q", "main"]).expect_err("a conflict");
        std::fs::write(one.join("one"), "both\n").expect("write");
        run(&one, &["add", "."]);
        run(&one, &["commit", "-q", "--no-edit"]);

        merge(&repo, "one", None, Some(&accepted), &[]).expect("merged");
        assert!(branch_is_merged(&repo, "one", "main").expect("ancestry"));
        let text = git(&repo, &["show", "main:one"]).expect("show");
        assert_eq!(text, b"both\n");
    }

    /// The Base Branch is whatever Git resolves when it is asked whether the branch is merged:
    /// a remote-tracking branch or a tag counts as well, and a name Git cannot resolve is not
    /// merged.
    #[test]
    fn merged_into_resolves_the_base_branch_as_git_does() {
        let (_dir, repo) = repository(&["one"]);
        let work = rev_parse(&repo, "refs/heads/one").expect("work");
        let main = rev_parse(&repo, "main").expect("main");
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", Some(&repo))
            .expect("board");
        let item = store
            .create_item(board.id, &new_item("work"), None)
            .expect("item");
        run(&repo, &["update-ref", "refs/remotes/origin/main", &main]);
        run(&repo, &["tag", "v1", &main]);
        let with_base = |base: &str| Item {
            base_branch: Some(base.to_string()),
            ..item.clone()
        };
        for base in ["origin/main", "v1"] {
            assert_eq!(
                merged_into(&repo, &with_base(base), "one", None),
                None,
                "{base} lacks the work"
            );
        }
        assert_eq!(
            merged_into(&repo, &with_base("no-such-base"), "one", None),
            None
        );

        run(&repo, &["update-ref", "refs/remotes/origin/main", &work]);
        run(&repo, &["tag", "-f", "v1", &work]);
        for base in ["origin/main", "v1"] {
            assert_eq!(
                merged_into(&repo, &with_base(base), "one", None).as_deref(),
                Some(base),
                "{base} has the work"
            );
        }
    }

    /// Work can only be merged into a local branch: a remote-tracking branch or a tag is refused
    /// and stays where it is, also when the work is already in it.
    #[test]
    fn work_is_merged_into_a_remote_branch_or_tag_but_never_moved_there() {
        for (base, reference) in [
            ("origin/main", "refs/remotes/origin/main"),
            ("v1", "refs/tags/v1"),
        ] {
            let (_dir, repo) = repository(&["one"]);
            let main = rev_parse(&repo, "main").expect("main");
            let work = rev_parse(&repo, "one").expect("one");
            let checkout = repo.with_file_name("one");
            run(&repo, &["update-ref", reference, &main]);
            let merge = |accepted: &str| {
                merge_into_base(&Merging {
                    repo: &repo,
                    checkout: Some(&checkout),
                    head: "one",
                    base,
                    ahead: None,
                    accepted: Some(accepted),
                    is_judged: false,
                    built_on: &[],
                    merge_args: &[],
                })
            };

            let why = refused(merge(&work));
            let says = format!("base branch {base} is not a local branch");
            assert!(why.contains(&says), "{base}: {why}");
            assert!(why.contains("[worktree] base_branch"), "{base}: {why}");
            assert_eq!(rev_parse(&repo, reference), Some(main.clone()), "{base}");
            assert_eq!(rev_parse(&repo, "main"), Some(main.clone()), "{base}");
            assert_eq!(rev_parse(&repo, &format!("refs/heads/{base}")), None);

            run(&repo, &["update-ref", reference, &work]);
            let merged = merge(&work).expect("already merged there");
            assert_eq!(merged.commit, work, "{base}");
            assert_eq!(rev_parse(&repo, reference), Some(work.clone()), "{base}");
            assert_eq!(rev_parse(&repo, "main"), Some(main), "{base}");
            assert_eq!(rev_parse(&repo, &format!("refs/heads/{base}")), None);
        }
    }

    /// Whoever has accepted it, and whether or not its agent has reported that.
    #[test]
    fn work_that_nobody_has_accepted_is_not_merged() {
        let refused = |repo: &Path, accepted: Option<&str>| {
            let main = tip_of(repo, "main");
            let why = refused(merge(repo, "one", None, accepted, &[]));
            assert_eq!(tip_of(repo, "main"), main);
            assert!(why.contains("nothing was merged"), "{why}");
            why
        };
        let empty = |checkout: &Path, message: &str| {
            run(checkout, &["commit", "-q", "--allow-empty", "-m", message]);
            let new = head(checkout).expect("a commit");
            format!("{} {message}", short_commit(&new))
        };

        let (dir, repo) = repository(&["one", "two", "three"]);
        let accepted = tip_of(&repo, "one").expect("one");
        let (one, short) = (dir.path().join("one"), short_commit(&accepted));
        // A round from an older version does not say what was accepted.
        let why = refused(&repo, None);
        assert!(why.contains("were not accepted"), "{why}");

        let first = empty(&one, "first");
        let why = refused(&repo, Some(&accepted));
        let what =
            format!("one has a commit that is newer than the accepted commit {short}: {first};");
        assert!(why.starts_with(&what), "{why}");
        // Also behind a merge of the Base Branch, and all of them are named.
        run(&repo, &["merge", "-q", "--no-ff", "two"]);
        run(&one, &["merge", "-q", "main"]);
        let second = empty(&one, "second");
        let why = refused(&repo, Some(&accepted));
        let what = format!(
            "one has 2 commits that are newer than the accepted commit {short}: {first}, {second};"
        );
        assert!(why.starts_with(&what), "{why}");
        // Nobody has to bring in the Base Branch and to test before they hear of it.
        run(&repo, &["commit", "-q", "--allow-empty", "-m", "moved on"]);
        assert_eq!(refused(&repo, Some(&accepted)), why);

        for more in 3..=LISTED + 2 {
            empty(&one, &format!("{more}"));
        }
        let why = refused(&repo, Some(&accepted));
        assert!(why.contains(&format!(" {LISTED} and 2 more;")), "{why}");

        // A merge with anything else than the Base Branch.
        run(&one, &["reset", "-q", "--hard", &accepted]);
        run(&one, &["merge", "-q", "--no-edit", "three"]);
        let why = refused(&repo, Some(&accepted));
        let three = tip_of(&repo, "three").expect("three");
        let three = format!("{short}: {} three;", short_commit(&three));
        assert!(why.contains(&three), "{why}");

        // The accepted commit was replaced.
        run(&one, &["reset", "-q", "--hard", "main"]);
        let other = empty(&one, "other");
        let why = refused(&repo, Some(&accepted));
        let what = format!("one no longer contains the accepted commit {short}, but {other};");
        assert!(why.starts_with(&what), "{why}");
        assert!(!branch_is_merged(&repo, "one", "main").expect("ancestry"));
    }

    #[test]
    fn the_human_hears_what_to_do_about_new_work() {
        for (is_judged, says) in [(true, true), (false, false)] {
            let why = stays("one has more", NOTHING_MERGED, is_judged).to_string();
            assert_eq!(why.contains("Automatic Review"), says, "{why}");
            assert!(why.ends_with("then accept the item again"), "{why}");
        }
    }

    /// The branch or the checkout can get another commit after everything was looked at. Hooks of
    /// Git make one at exactly that moment.
    #[test]
    fn a_commit_that_comes_while_the_merge_is_made_is_not_merged() {
        use std::os::unix::fs::PermissionsExt;

        for at in ["post-checkout", "post-merge"] {
            let (dir, repo) = repository(&["one"]);
            let main = rev_parse(&repo, "main");
            let accepted = rev_parse(&repo, "one").expect("one");
            let (hook, late) = (repo.join(".git/hooks").join(at), dir.path().join("late"));
            std::fs::create_dir_all(repo.join(".git/hooks")).expect("mkdir");
            let text = format!(
                "#!/bin/sh\n[ -e '{late}' ] && exit\n: > '{late}'\n\
                 git commit -q --allow-empty -m late && git rev-parse HEAD > '{late}'\n",
                late = late.display()
            );
            std::fs::write(&hook, text).expect("write");
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(&hook, mode).expect("make it run");

            let why = refused(merge(&repo, "one", None, Some(&accepted), &[]));
            let late = std::fs::read_to_string(&late).expect("it has run");
            assert!(why.contains(late.trim()), "{at}: {why}");
            assert_eq!(rev_parse(&repo, "main"), main, "{at}");
        }
    }

    /// S-1, accepted by a human at the commit that `repo` is at, and its Finalizer at work.
    fn being_merged(store: &mut Store, repo: &Path) -> (Board, Item, ItemFinalize) {
        let board = store.get_or_create_board("demo", "Demo", Some(repo));
        let board = board.expect("board");
        let item = store.create_item(board.id, &new_item("work"), None);
        let item = item.expect("item");
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            let moved = store.move_item(board.id, &item.key, status);
            moved.expect("move");
        }
        let accepted = head(repo);
        let queued = store.queue_finalize(NewMerge {
            board_id: board.id,
            key: &item.key,
            base_ref: None,
            head_ref: None,
            worktree_path: None,
            source_checkout: None,
            accepted_commit: accepted.as_deref(),
            auto_review: None,
            chosen_agent: None,
        });
        let round = store.start_finalize(NewFinalize {
            queued: Some(queued.expect("accepted").id),
            board_id: board.id,
            key: &item.key,
            agent: "finalize-demo-s-1",
            pane_id: None,
            workspace_id: None,
            tab_id: None,
            token: "token",
            base_ref: None,
            head_ref: None,
            worktree_path: None,
            source_checkout: None,
            auto_review: None,
            ahead: None,
        });
        let item = store.get_item(board.id, &item.key).expect("query");
        (board, item.expect("item"), round.expect("started"))
    }

    /// The agent commits and reports after the last look, and before the item is Done.
    #[test]
    fn an_item_is_only_done_if_nobody_has_reported_since_the_last_look() {
        for is_new in [true, false] {
            let (_dir, repo) = repository(&[]);
            let mut store = Store::open_in_memory().expect("store");
            let (board, item, round) = being_merged(&mut store, &repo);
            let mut looks = 0;
            let look = |store: &mut Store| {
                let (reports, what) = left_over(store, &board, &round, true)?;
                looks += 1;
                if looks <= 2 {
                    if is_new && looks == 2 {
                        run(&repo, &["commit", "-q", "--allow-empty", "-m", "late"]);
                    }
                    let reported = store.report_completion(board.id, &item.key, "late", None);
                    reported.expect("report");
                }
                match what {
                    Some(what) => Err(anyhow!(what)),
                    None => Ok(reports),
                }
            };
            let outcome = done(&mut store, &item, &round, None, None, look);
            assert_eq!(looks, 3, "once more after each report");
            assert_eq!(outcome.is_err(), is_new, "{outcome:?}");
            let item = store.get_item(board.id, &item.key).expect("query");
            let status = item.expect("item").status;
            assert_eq!(status == Status::Done, !is_new);
        }
    }

    /// Its work is what is in the checkout, committed or not.
    #[test]
    fn without_a_branch_anything_in_the_checkout_may_be_new() {
        let (_dir, repo) = repository(&[]);
        let mut store = Store::open_in_memory().expect("store");
        let (board, _, round) = being_merged(&mut store, &repo);
        let is_new = |round: &ItemFinalize| {
            let new = not_accepted(&board, round).expect("git");
            new.is_some()
        };

        assert!(!is_new(&round));
        std::fs::write(repo.join("more"), "work\n").expect("write");
        assert!(is_new(&round), "not committed");
        run(&repo, &["add", "."]);
        run(&repo, &["commit", "-q", "-m", "more"]);
        assert!(is_new(&round), "committed");
        let accepted_commit = head(&repo);
        let later = ItemFinalize {
            accepted_commit,
            ..round.clone()
        };
        assert!(!is_new(&later));
        let accepted_commit = None;
        let unknown = ItemFinalize {
            accepted_commit,
            ..round
        };
        assert!(is_new(&unknown), "nobody knows what was accepted");
    }

    #[test]
    fn of_two_items_merged_at_once_one_has_to_test_again() {
        for checked_out in [true, false] {
            let (dir, repo) = repository(&["one", "two"]);
            if !checked_out {
                run(&repo, &["checkout", "-q", "-b", "elsewhere"]);
            }

            let results = std::thread::scope(|scope| {
                ["one", "two"]
                    .map(|branch| (branch, scope.spawn(|| finish(&repo, branch))))
                    .map(|(branch, thread)| (branch, thread.join().expect("no panic")))
            });

            let main = rev_parse(&repo, "main");
            let (mut first, mut second) = (None, None);
            for (branch, result) in results {
                match result {
                    Ok(merged) => first = Some((branch, merged.commit)),
                    Err(MergeError::Retry(_)) => second = Some(branch),
                    Err(MergeError::Refused(error)) => panic!("{branch}: {error:#}"),
                }
            }
            let (first, commit) = first.expect("one is merged");
            let second = second.expect("the other is not");
            assert_eq!(main.as_deref(), Some(commit.as_str()));
            assert!(!branch_is_merged(&repo, second, "main").expect("ancestry"));

            run(&dir.path().join(second), &["merge", "-q", "main"]);
            finish(&repo, second).expect("tested together");
            for branch in [first, second] {
                assert!(branch_is_merged(&repo, branch, "main").expect("ancestry"));
                assert_eq!(repo.join(branch).exists(), checked_out);
            }
            let status = git(&repo, &["status", "--porcelain"]).expect("status");
            assert_eq!(String::from_utf8_lossy(&status), "");
        }
    }

    /// Whoever moves the branch without taking turns, for example the user.
    #[test]
    fn a_base_that_moved_after_the_checks_is_not_overwritten() {
        for checked_out in [true, false] {
            let (_dir, repo) = repository(&["one", "two"]);
            let old = rev_parse(&repo, "main").expect("main");
            run(&repo, &["merge", "-q", "two"]);
            if !checked_out {
                run(&repo, &["checkout", "-q", "-b", "elsewhere"]);
            }
            let one = rev_parse(&repo, "one").expect("one");

            advance(&repo, "main", &old, &one).expect_err("main has moved");

            assert_eq!(rev_parse(&repo, "main"), rev_parse(&repo, "two"));
            assert!(!repo.join("one").exists());
        }
    }

    #[test]
    fn a_briefly_locked_index_does_not_fail_the_merge() {
        let (_dir, repo) = repository(&["one"]);
        let lock = repo.join(".git/index.lock");
        std::fs::write(&lock, "").expect("lock");

        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                std::fs::remove_file(&lock).expect("unlock");
            });
            finish(&repo, "one").expect("merged after the wait");
        });

        assert!(repo.join("one").exists());
    }

    /// S-2, which is Prepared Ahead on top of S-1.
    fn ahead() -> MergeAhead {
        MergeAhead {
            id: 7,
            item_id: 2,
            finalize_id: 2,
            after_id: 1,
            after: "S-1".to_string(),
            started_from: "abc123".to_string(),
            built_on: "def456".to_string(),
            checkout: "/tmp/it's-ahead-7".to_string(),
            state: AheadState::Starting,
            started_at: String::new(),
            briefed_at: None,
            agent: None,
            pane_id: None,
            workspace_id: None,
            tab_id: None,
            token: None,
            note: None,
            needs_rework: false,
            start_tab_id: None,
        }
    }

    /// The brief of S-1 on its own branch, or without one.
    fn brief(
        on_branch: bool,
        ahead: Option<&MergeAhead>,
        checked: Option<&str>,
        approved: Option<&AutoReview>,
        returns_unmerged: bool,
        language: &AgentLanguage,
    ) -> String {
        let worktree = on_branch.then(|| WorktreeEntry {
            path: "/work/s-1".to_string(),
            ..WorktreeEntry::default()
        });
        let target = target(on_branch, worktree);
        brief_for(
            &target,
            ahead,
            checked,
            approved,
            returns_unmerged,
            language,
            crate::config::DEFAULT_AGENT_TEST_MAX_MINS,
        )
    }

    fn target(on_branch: bool, worktree: Option<WorktreeEntry>) -> FinalizeTarget {
        FinalizeTarget {
            repo: "/work/repo".into(),
            source: "/work/repo".into(),
            worktree,
            branch: on_branch.then(|| "scrum/demo/s-1".to_string()),
            base_ref: on_branch.then(|| "main".to_string()),
        }
    }

    fn brief_for(
        target: &FinalizeTarget,
        ahead: Option<&MergeAhead>,
        checked: Option<&str>,
        approved: Option<&AutoReview>,
        returns_unmerged: bool,
        language: &AgentLanguage,
        agent_test_max_mins: u64,
    ) -> String {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None);
        let board = board.expect("board");
        let item = store.create_item(board.id, &new_item("work"), None);
        build_finalize_prompt(
            &board,
            &item.expect("item"),
            target,
            ahead,
            checked,
            "secret",
            approved,
            returns_unmerged,
            language,
            agent_test_max_mins,
        )
    }

    #[test]
    fn the_chinese_brief_calls_itself_the_finalizer_by_the_glossary_term() {
        let brief = brief(true, None, None, None, false, &AgentLanguage::Chinese);
        assert!(brief.contains("你是收尾 Agent（finalizer）"), "{brief}");
        assert!(!brief.contains("完成者"), "{brief}");
    }

    /// Rules that are in the brief twice sooner or later say two different things.
    #[test]
    fn the_brief_has_each_rule_once_however_the_item_is_merged() {
        for (language, rules, only_ahead, repeated) in [
            (
                AgentLanguage::English,
                [
                    "run finish unless they pass.",
                    "merges into the Base Branch, removes the Git worktree, moves the item to Done",
                    "Go on within a minute after it has ended.",
                    "Do not stop before you have run finish or fail, unless you have a question",
                    "no pending finalize or that the token does not match",
                    "do not merge anything.",
                    "Merge locally only. Do not push,",
                    "Never print or share the token;",
                ],
                [
                    "not prepared ahead any more, stop there",
                    "only records that this item is ready",
                ],
                "Once your tests have passed",
            ),
            (
                AgentLanguage::Chinese,
                [
                    "没有通过就不要运行 finish。",
                    "合并到基础分支、移除 Git worktree、把工作项移到 Done",
                    "它结束后，你要在一分钟内继续。",
                    "运行 finish 或 fail 之前不要停下，除非有问题要问人",
                    "没有待处理的合并（no pending finalize），或者 token 不符",
                    "也不要再合并。",
                    "只在本地合并。不要推送、",
                    "绝不要打印或分享 token；",
                ],
                [
                    "不再提前准备了（not prepared ahead any more），也到此为止",
                    "只记录这一项已经准备好",
                ],
                "测试通过后",
            ),
        ] {
            let ahead = ahead();
            for (ahead, checked) in [(None, None), (None, Some("abc123")), (Some(&ahead), None)] {
                let brief = brief(true, ahead, checked, None, false, &language);
                let count = |part: &str| brief.matches(part).count();
                for rule in rules {
                    assert_eq!(count(rule), 1, "{rule}: {brief}");
                }
                for rule in only_ahead {
                    assert_eq!(count(rule), usize::from(ahead.is_some()), "{rule}: {brief}");
                }
                assert_eq!(count(repeated), 0, "{brief}");
            }
        }
    }

    #[test]
    fn the_brief_says_once_what_to_do_if_the_code_has_to_change() {
        let approved = AutoReview {
            id: 1,
            item_id: 1,
            step: AutoReviewStep::Accepting,
            requested_at: String::new(),
            commit: Some("abc123".to_string()),
            review_id: None,
            reason: None,
            stop_cause: None,
            note: None,
            opened_at: None,
            workspace_id: None,
            tab_id: None,
            quota_retried: false,
        };
        for (language, only_merge, record) in [
            (
                AgentLanguage::English,
                "Commit nothing but the merge of the Base Branch",
                "If the tests only pass with a change to the code, record the failure.",
            ),
            (
                AgentLanguage::Chinese,
                "除了合入基础分支的合并提交，不要提交任何改动",
                "如果必须改代码测试才能通过，就记录失败。",
            ),
        ] {
            for (approved, returns_unmerged, wanted) in [
                (None, false, [true, true, false]),
                (None, true, [true, true, false]),
                (Some(&approved), false, [true, true, false]),
                (Some(&approved), true, [true, false, true]),
            ] {
                let brief = brief(true, None, None, approved, returns_unmerged, &language);
                let has =
                    [only_merge, record, "--needs-rework --note"].map(|part| brief.contains(part));
                assert_eq!(has, wanted, "{brief}");
            }
        }
    }

    #[test]
    fn the_brief_of_an_item_without_a_branch_does_not_say_that_finish_merges() {
        for (language, merges, closes) in [
            (
                AgentLanguage::English,
                "merges into",
                "moves the item to Done and closes the implementation",
            ),
            (
                AgentLanguage::Chinese,
                "合并到基础分支",
                "把工作项移到 Done，最后关闭实现",
            ),
        ] {
            let brief = brief(false, None, None, None, false, &language);
            assert!(!brief.contains(merges), "{brief}");
            assert_eq!(brief.matches(closes).count(), 1, "{brief}");
        }
    }

    /// Otherwise the finalizer would look for a checkout that does not exist, or test the main one.
    #[test]
    fn the_brief_of_an_item_that_is_merged_already_has_nothing_to_merge_or_test() {
        for (language, merged, finishes, others) in [
            (
                AgentLanguage::English,
                "`scrum/demo/s-1` is already merged into its Base Branch `main`",
                "moves the item to Done, deletes the item's merged branch, and closes",
                ["merges into", "Never run finish unless"],
            ),
            (
                AgentLanguage::Chinese,
                "`scrum/demo/s-1` 已经合并到基础分支 `main`",
                "把工作项移到 Done、删除已合并的工作项分支，最后关闭",
                ["finish 命令会合并", "- 合并后运行相关测试"],
            ),
        ] {
            let brief = brief_for(
                &target(true, None),
                None,
                None,
                None,
                false,
                &language,
                crate::config::DEFAULT_AGENT_TEST_MAX_MINS,
            );
            for part in [merged, finishes] {
                assert_eq!(brief.matches(part).count(), 1, "{part}: {brief}");
            }
            for part in others.iter().chain(&["git -C"]) {
                assert!(!brief.contains(part), "{part}: {brief}");
            }
        }
    }

    /// An agent that got only half of it could touch the branch of the item.
    #[test]
    fn a_finalizer_that_prepares_is_told_the_same_in_both_languages() {
        let ahead = ahead();
        let step = format!(
            "\ngit -C {} merge -m 'Merge S-1 into s-2' def456\n",
            shell_quote(&ahead.checkout)
        );
        for language in [AgentLanguage::English, AgentLanguage::Chinese] {
            let others = ["/work/s-2", "/work/repo"];
            let brief = how_to_prepare_ahead(&ahead, "s-2", "main", others, &language);
            assert!(brief.contains(&step), "{brief}");
            for part in ["`s-2`", "`main`", "/work/s-2", "/work/repo", "finish"] {
                assert!(brief.contains(part), "{part}: {brief}");
            }
        }
    }

    /// However they have got there: nobody has accepted them.
    #[test]
    fn commits_of_an_item_that_is_not_merged_are_refused() {
        let (dir, repo) = repository(&["one", "two"]);
        let tip = |branch: &str| rev_parse(&repo, branch).expect("a commit");
        let mut built_on = [BuiltOn {
            key: "S-1".to_string(),
            commit: tip("one"),
            started_from: tip("two"),
        }];
        run(&dir.path().join("two"), &["merge", "-q", "one"]);
        let before = tip("main");
        let accepted = tip("two");
        let why = refused(merge(&repo, "two", None, Some(&accepted), &built_on));
        assert!(why.contains("of S-1, which is not merged"), "{why}");
        assert_eq!(tip("main"), before);

        // It was started from there, and that is what was accepted.
        built_on[0].started_from = tip("two");
        merge(&repo, "two", None, Some(&accepted), &built_on).expect("merged");
    }

    #[test]
    fn commits_of_an_item_that_is_merged_by_now_are_none_of_its_own() {
        let (dir, repo) = repository(&["one", "two"]);
        let tip = |branch: &str| rev_parse(&repo, branch).expect("a commit");
        let built_on = [BuiltOn {
            key: "S-1".to_string(),
            commit: tip("one"),
            started_from: tip("two"),
        }];
        let accepted = tip("two");
        finish(&repo, "one").expect("merged");
        run(&dir.path().join("two"), &["merge", "-q", "main"]);
        merge(&repo, "two", None, Some(&accepted), &built_on).expect("merged");
        assert!(repo.join("one").exists() && repo.join("two").exists());
    }

    /// The merge commit of the item before it is new, but none of its files.
    #[test]
    fn what_was_tested_covers_a_merge_that_changes_no_file() {
        let (dir, repo) = repository(&["one", "two"]);
        let tip = |branch: &str| rev_parse(&repo, branch).expect("a commit");
        let first = tip("one");
        let two = dir.path().join("two");
        run(&two, &["merge", "-q", "one"]);
        let tested = tip("two");
        let covers = |built_on: Option<&str>| {
            super::covers(&repo, &tested, &tip("main"), built_on).expect("an answer")
        };
        assert!(covers(None), "the Base Branch has not moved");

        finish(&repo, "one").expect("merged");
        assert!(covers(Some(&first)));
        assert!(!covers(None) && !covers(Some(&tip("two~1"))), "not known");
        run(&repo, &["commit", "-q", "--allow-empty", "-m", "nothing"]);
        assert!(covers(Some(&first)));
        std::fs::write(repo.join("other"), "").expect("write");
        run(&repo, &["add", "."]);
        run(&repo, &["commit", "-q", "-m", "other"]);
        assert!(!covers(Some(&first)), "a file that was not there");
    }

    #[test]
    fn only_a_merged_branch_that_nobody_uses_is_deleted() {
        let (dir, repo) = repository(&["one"]);
        let checkout = dir.path().join("one");
        let tested = finish(&repo, "one").expect("merged").tip;

        let error = delete_branch(&repo, "one", &tested).expect_err("in use");
        assert!(error.to_string().contains("checked out in"), "{error}");

        run(&checkout, &["commit", "-q", "--allow-empty", "-m", "more"]);
        run(&checkout, &["checkout", "-q", "--detach"]);
        let more = rev_parse(&repo, "one");
        let error = delete_branch(&repo, "one", &tested).expect_err("a new commit");
        assert!(error.to_string().contains("has changed"), "{error}");
        assert_eq!(rev_parse(&repo, "one"), more);

        run(&repo, &["branch", "-q", "-f", "one", &tested]);
        run(&repo, &["config", "branch.one.remote", "origin"]);
        delete_branch(&repo, "one", &tested).expect("deleted");
        assert_eq!(rev_parse(&repo, "refs/heads/one"), None);
        git(&repo, &["config", "branch.one.remote"]).expect_err("its settings are gone");
    }

    /// A Base Branch with shell characters still reaches Git as one word in the brief.
    #[test]
    fn the_finalizer_brief_quotes_a_base_branch_with_shell_characters() {
        const SPECIAL: [&str; 4] = ["fix\"x", "a$b", "a;b", "it's"];
        let (dir, repo) = repository(&["item"]);
        let worktree = dir.path().join("item");
        for base in SPECIAL {
            run(&repo, &["branch", base, "main"]);
        }
        let target = |base: &str| FinalizeTarget {
            repo: repo.clone(),
            source: repo.clone(),
            worktree: Some(WorktreeEntry {
                path: worktree.to_string_lossy().into_owned(),
                ..WorktreeEntry::default()
            }),
            branch: Some("item".to_string()),
            base_ref: Some(base.to_string()),
        };
        for base in SPECIAL {
            for language in [AgentLanguage::English, AgentLanguage::Chinese] {
                for checked in [None, Some("abc1234")] {
                    let brief = brief_for(
                        &target(base),
                        None,
                        checked,
                        None,
                        false,
                        &language,
                        crate::config::DEFAULT_AGENT_TEST_MAX_MINS,
                    );
                    let commands: Vec<&str> = brief
                        .lines()
                        .map(str::trim)
                        .filter(|line| line.starts_with("git -C ") && line.contains(" merge "))
                        .collect();
                    assert_eq!(commands.len(), 1, "{brief}");
                    shell(&worktree, commands[0]);
                }
            }
        }
        for language in [AgentLanguage::English, AgentLanguage::Chinese] {
            let brief_text = brief(true, None, None, None, false, &language);
            let command = format!("git -C {} merge main", shell_quote("/work/s-1"));
            assert!(brief_text.contains(&command), "{command}: {brief_text}");
            assert!(!brief_text.contains("'main'"), "{brief_text}");
            let checked = brief(true, None, Some("abc1234"), None, false, &language);
            let command = format!(
                "git -C {} merge main && git -C {} rev-parse HEAD",
                shell_quote("/work/s-1"),
                shell_quote("/work/s-1")
            );
            assert!(checked.contains(&command), "{command}: {checked}");
        }
    }

    /// A Base Branch with shell characters still reaches Git as one word when finish retries.
    #[test]
    fn a_retry_names_the_merge_with_a_base_branch_that_has_shell_characters() {
        const SPECIAL: [&str; 4] = ["fix\"x", "a$b", "a;b", "it's"];
        let (dir, repo) = repository(&["item"]);
        let checkout = dir.path().join("item");
        let head = rev_parse(&repo, "item").expect("item");
        run(&repo, &["switch", "-q", "-c", "ahead"]);
        std::fs::write(repo.join("base.txt"), "base\n").expect("write");
        run(&repo, &["add", "."]);
        run(&repo, &["commit", "-q", "-m", "base"]);
        for base in SPECIAL {
            run(&repo, &["branch", "-f", base, "ahead"]);
        }
        run(&repo, &["branch", "-f", "main", "ahead"]);
        let mut commands = Vec::new();
        for base in SPECIAL {
            let error = merge_into_base(&Merging {
                repo: &repo,
                checkout: Some(&checkout),
                head: "item",
                base,
                ahead: None,
                accepted: Some(&head),
                is_judged: false,
                built_on: &[],
                merge_args: &[],
            })
            .expect_err("the Base Branch is ahead");
            let MergeError::Retry(error) = error else {
                panic!("{error:?}");
            };
            let text = error.to_string();
            let command = text
                .split('`')
                .skip(1)
                .step_by(2)
                .find(|part| part.starts_with("git merge "))
                .unwrap_or_else(|| panic!("no merge command in {text}"));
            commands.push(command.to_string());
        }
        for command in commands {
            shell(&checkout, &command);
            run(&checkout, &["reset", "-q", "--hard", &head]);
        }

        let error = merge_into_base(&Merging {
            repo: &repo,
            checkout: Some(&checkout),
            head: "item",
            base: "main",
            ahead: None,
            accepted: Some(&head),
            is_judged: false,
            built_on: &[],
            merge_args: &[],
        })
        .expect_err("main is behind");
        let MergeError::Retry(error) = error else {
            panic!("{error:?}");
        };
        let text = error.to_string();
        assert!(
            text.contains("`git merge main` and the tests again"),
            "{text}"
        );
    }
}
