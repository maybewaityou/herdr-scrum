//! Preparing the next item of the Merge Queue ahead (ADR 0003).
//!
//! While an item is merged and tested, the next one is merged and tested on top of it. Once the
//! first one is in the Base Branch, that is what the second one had to be tested with anyway,
//! and only its merge is left.
//!
//! It may also not get there. So all of this happens in a checkout of its own, on no branch:
//! the branch and the checkout of the item stay as they were accepted, and never have a commit
//! of the item before it. Nothing has to be taken back when what was prepared does not count.
//! Its Finalizer is told to stop, by closing its tab, and the checkout is removed.
//!
//! The item stays in the Merge Queue meanwhile. What becomes of the Finalizer over there only
//! counts once it is the turn of the item, see [`take_over`].

use std::fs;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow};
use jiff::Timestamp;

use super::auto_review::tab::{self, Alive};
use super::auto_review::{self, Notice};
use super::boot::Boot;
use super::dod::{changes, is_clean};
use super::finalize::{
    FinalizeFinish, FinalizeOptions, FinalizeTarget, MergeError, Plan, complete, covers, git,
    guard_reviewed, has_become, merge_round, rev_parse, target_to_merge, worktree_registered,
};
use super::leftovers::Leftovers;
use super::merge_queue::{self, go_on_from_tab};
use super::prepare::prepare;
use super::queue::is_gone;
use super::refusal::Refusal;
use super::sessions::has_ended;
use super::start::{close_start_target, create_side_tab, item_label};
use super::worktree::{CREATION_LIMIT, hold_worktrees};
use super::{board_pane, finalize};
use crate::config::Config;
use crate::domain::event_note::{
    AHEAD_AGENT_GONE, AHEAD_CHECKOUT_GONE, AHEAD_INTERRUPTED, AHEAD_MOVED_ON, AHEAD_NOT_MERGED,
    AHEAD_NOT_QUEUED, AHEAD_NOT_THE_SAME, AHEAD_TOO_SLOW,
};
use crate::domain::{
    AheadState, Assignment, Board, Item, ItemFinalize, MergeAhead, Message, short_commit,
};
use crate::herdr::Herdr;
use crate::process;
use crate::store::{
    AheadAgent, NewFinalize, NewMergeAhead, REVIEW_SETTLE_GRACE_SECS, Store, StoreError,
};

/// How long a sync waits for somebody who changes a branch or a worktree. The board on the screen
/// stands still for that long, and the next sync looks again.
const SYNC_LIMIT: Duration = Duration::from_millis(200);

/// The same for a Finalizer that has come to a result, and for the tab whose turn it is.
const RESULT_LIMIT: Duration = Duration::from_secs(20);

/// How long an item whose turn it is waits for a Finalizer that is just being started for it.
/// Starting another one takes about as long.
const START_LIMIT: Duration = Duration::from_secs(120);

/// Name of the lock that shows that some process starts to prepare an item.
fn lock_name(ahead: i64) -> String {
    format!("ahead-{ahead}")
}

fn repo_of(board: &Board) -> Option<&Path> {
    let repo = board.repo_root.as_deref().map(Path::new);
    repo.filter(|repo| repo.is_dir())
}

fn branch(name: &str) -> String {
    format!("refs/heads/{name}")
}

/// Look after everything that was prepared on a board: find out what does not count any more,
/// and tidy up behind what is over.
pub(super) fn settle(store: &mut Store, herdr: &Herdr, board: &Board) -> anyhow::Result<()> {
    let Some(repo) = repo_of(board) else {
        return Ok(());
    };
    for ahead in store.aheads_to_look_after(board.id)? {
        if !is_ours(store, herdr, &ahead)? {
            continue;
        }
        let ahead = if ahead.state.is_open() {
            // Whoever has its turn decides, and may be merging it right now.
            let round = store.finalize_by_id(ahead.finalize_id)?;
            if round.is_some_and(|round| {
                round.is_starting() && merge_queue::is_starting(store, round.id)
            }) {
                continue;
            }
            let Some(why) = void_because(store, herdr, repo, &ahead, SYNC_LIMIT)? else {
                close_start_tab(store, herdr, &ahead)?;
                continue;
            };
            store.void_ahead(ahead.id, &why)?;
            store.merge_ahead(ahead.id)?.unwrap_or(ahead)
        } else {
            ahead
        };
        // The process that starts it notices, and does this by itself.
        if !Alive::is_held(store, &lock_name(ahead.id)) {
            tidy_up(store, herdr, repo, &ahead)?;
        }
    }
    Ok(())
}

/// Whether its tabs are in this Herdr session, or in one that has ended.
fn is_ours(store: &Store, herdr: &Herdr, ahead: &MergeAhead) -> anyhow::Result<bool> {
    let other = store.other_session_of_ahead(ahead.id)?;
    Ok(other.is_none_or(|socket| has_ended(herdr, &socket)))
}

/// Why what was prepared cannot count any more, if so.
fn void_because(
    store: &Store,
    herdr: &Herdr,
    repo: &Path,
    ahead: &MergeAhead,
    limit: Duration,
) -> anyhow::Result<Option<String>> {
    let lock = lock_name(ahead.id);
    if ahead.state == AheadState::Starting && is_gone(store, &lock, Some(&ahead.started_at)) {
        Alive::forget(store, &lock);
        // It may have ended just now, and well.
        let now = store.merge_ahead(ahead.id)?;
        if now.is_none_or(|it| it.state == AheadState::Starting) {
            return Ok(Some(AHEAD_INTERRUPTED.to_string()));
        }
    }
    if ahead.state == AheadState::Preparing && !is_at_work(store, herdr, ahead)? {
        return Ok(Some(AHEAD_AGENT_GONE.to_string()));
    }
    // Whoever merges moves a branch first, and only then says so in the database.
    let Ok(_alone) = hold_worktrees(repo, limit) else {
        return Ok(None);
    };
    let round = store.finalize_by_id(ahead.finalize_id)?;
    let Some((head, base)) = round.as_ref().and_then(branches_of_queued) else {
        return Ok(Some(AHEAD_NOT_QUEUED.to_string()));
    };
    if rev_parse(repo, &branch(head)).as_ref() != Some(&ahead.started_from) {
        return Ok(Some(moved_on(head)));
    }
    let is_there = Path::new(&ahead.checkout).is_dir();
    if !is_there && ahead.state != AheadState::Starting {
        return Ok(Some(AHEAD_CHECKOUT_GONE.to_string()));
    }
    let Some(tip) = rev_parse(repo, &branch(base)) else {
        return Ok(Some(moved_on(base)));
    };
    if has_become(repo, &tip, &ahead.built_on)? {
        return Ok(None);
    }
    let before = store.finalize_by_id(ahead.after_id)?;
    let Some(before) = before.filter(ItemFinalize::is_pending) else {
        return Ok(Some(not_what_was_tested(repo, base, &tip, ahead)?));
    };
    // Its Finalizer has stopped or waits for the human: it gave up its place without merging
    // the item. When the Base Branch does not have what it tested, that is the reason.
    let gave_up = store.finalizer_gave_up(before.id)?;
    let is_merged = || finalize::branch_is_merged(repo, &ahead.built_on, &tip);
    if tested_commit(store, repo, &before)?.as_ref() != Some(&ahead.built_on) {
        let why = if gave_up && !is_merged()? {
            not_merged(ahead)
        } else {
            moved_on(&ahead.after)
        };
        return Ok(Some(why));
    }
    let own_ahead = store.used_ahead(before.id)?;
    let built_on = own_ahead.as_ref().map(|it| it.built_on.as_str());
    if covers(repo, &ahead.built_on, &tip, built_on)? {
        return Ok(None);
    }
    // Only when the Base Branch really got other commits does it say that; otherwise the
    // item before was not merged.
    let why = if gave_up && !is_merged()? {
        not_merged(ahead)
    } else {
        moved_on(base)
    };
    Ok(Some(why))
}

/// The branch of an item that waits to be merged, and its Base Branch.
fn branches_of_queued(round: &ItemFinalize) -> Option<(&str, &str)> {
    let is_queued = round.is_queued();
    let branches = round.head_ref.as_deref().zip(round.base_ref.as_deref());
    branches.filter(|_| is_queued)
}

fn moved_on(name: &str) -> String {
    Message::new(AHEAD_MOVED_ON, [name.to_string()]).to_string()
}

fn not_merged(ahead: &MergeAhead) -> String {
    Message::new(AHEAD_NOT_MERGED, [ahead.after.clone()]).to_string()
}

/// Why the Base Branch, which is at `tip`, did not become what the item was tested on top of.
fn not_what_was_tested(
    repo: &Path,
    base: &str,
    tip: &str,
    ahead: &MergeAhead,
) -> anyhow::Result<String> {
    let is_merged = finalize::branch_is_merged(repo, &ahead.built_on, tip)?;
    let (template, value) = match is_merged {
        true => (AHEAD_NOT_THE_SAME, base),
        false => (AHEAD_NOT_MERGED, ahead.after.as_str()),
    };
    Ok(Message::new(template, [value.to_string()]).to_string())
}

/// Whether Herdr still knows its Finalizer. Without an answer it does, and also for a moment
/// after its start.
fn is_at_work(store: &Store, herdr: &Herdr, ahead: &MergeAhead) -> anyhow::Result<bool> {
    if store.other_session_of_ahead(ahead.id)?.is_some() {
        return Ok(false);
    }
    let briefed_at = ahead.briefed_at.as_deref().map(str::parse::<Timestamp>);
    if let Some(Ok(briefed_at)) = briefed_at
        && Timestamp::now().duration_since(briefed_at).as_secs() < REVIEW_SETTLE_GRACE_SECS
    {
        return Ok(true);
    }
    let Ok(list) = herdr.agents() else {
        return Ok(true);
    };
    Ok(list
        .agents
        .iter()
        .any(|agent| agent.name == ahead.agent || agent.pane_id == ahead.pane_id))
}

/// The commit that a Finalizer tests: what its item will bring to the Base Branch.
fn tested_commit(
    store: &Store,
    repo: &Path,
    merging: &ItemFinalize,
) -> anyhow::Result<Option<String>> {
    if let Some(ahead) = store.used_ahead(merging.id)? {
        return Ok(rev_parse(Path::new(&ahead.checkout), "HEAD"));
    }
    let head = merging.head_ref.as_deref();
    Ok(head.and_then(|head| rev_parse(repo, &branch(head))))
}

/// Close the tabs and remove the checkout of what does not count, and the checkout of what has
/// counted once its merge is over. What does not work out now is up to the next sync.
fn tidy_up(
    store: &mut Store,
    herdr: &Herdr,
    repo: &Path,
    ahead: &MergeAhead,
) -> anyhow::Result<()> {
    let has_start_tab = !close_start_tab(store, herdr, ahead)?;
    if ahead.state == AheadState::Used {
        // Its tab is that of the round now, and is closed with it.
        let round = store.finalize_by_id(ahead.finalize_id)?;
        if round.is_some_and(|round| round.is_pending()) {
            return Ok(());
        }
    }
    if store.other_session_of_ahead(ahead.id)?.is_none() {
        let leftovers = Leftovers::of_ahead(store, herdr, repo, ahead);
        if ahead.state != AheadState::Used
            && let Some(tab) = &ahead.tab_id
            && !is_closed(herdr, tab)
        {
            return Ok(());
        }
        leftovers.end();
    }
    // Whoever creates a worktree may take long.
    let Ok(alone) = hold_worktrees(repo, SYNC_LIMIT) else {
        return Ok(());
    };
    remove_checkout(repo, Path::new(&ahead.checkout))?;
    drop(alone);
    if !has_start_tab {
        store.ahead_is_removed(ahead.id)?;
    }
    Ok(())
}

/// Close the tab that has started it, once its process is gone. `false` while that needs it.
fn close_start_tab(store: &Store, herdr: &Herdr, ahead: &MergeAhead) -> anyhow::Result<bool> {
    let Some(tab) = &ahead.start_tab_id else {
        return Ok(true);
    };
    if ahead.state == AheadState::Starting || Alive::is_held(store, &lock_name(ahead.id)) {
        return Ok(false);
    }
    let is_gone = store.other_session_of_ahead(ahead.id)?.is_some() || is_closed(herdr, tab);
    if is_gone {
        store.set_ahead_start_tab(ahead.id, None)?;
    }
    Ok(is_gone)
}

/// Close a tab. `false` if it may still be there.
fn is_closed(herdr: &Herdr, tab: &str) -> bool {
    match board_pane::close_tab(herdr, tab) {
        Ok(()) => true,
        Err(error) => error.to_string().to_ascii_lowercase().contains("not found"),
    }
}

/// What the directory of a checkout is called until its files are deleted.
const REMOVED: &str = "removed";

/// Take a checkout away. Its files go in the background: a build leaves gigabytes behind, and
/// the board on the screen would stand still.
fn remove_checkout(repo: &Path, checkout: &Path) -> anyhow::Result<()> {
    // Git knows it by its real path, which nobody can tell any more once it is gone.
    let real = checkout
        .parent()
        .and_then(|parent| parent.canonicalize().ok());
    let real = real.zip(checkout.file_name());
    let real = real.map(|(parent, name)| parent.join(name));
    let checkout = real.as_deref().unwrap_or(checkout);
    if checkout.is_dir() {
        let mut removed = checkout.as_os_str().to_owned();
        removed.push(format!(".{REMOVED}"));
        fs::rename(checkout, &removed)
            .with_context(|| format!("move {} out of the way", checkout.display()))?;
    }
    let path = checkout.to_string_lossy();
    if worktree_registered(repo, &path)? {
        git(repo, &["worktree", "remove", "--force", &path])?;
    }
    let left = left_to_delete(checkout);
    if left.is_empty() {
        return Ok(());
    }
    let mut delete = Command::new("rm");
    delete.args(["-rf", "--"]).args(left);
    delete.stdin(Stdio::null());
    delete.stdout(Stdio::null()).stderr(Stdio::null());
    // It goes on when the tab or the command that this runs in ends.
    delete.process_group(0);
    if let Ok(mut child) = process::spawn(&mut delete) {
        thread::spawn(move || child.wait());
    }
    Ok(())
}

/// The files of `checkout`, and of others next to it that somebody could not delete to the end.
fn left_to_delete(checkout: &Path) -> Vec<PathBuf> {
    let is_left = |path: &PathBuf| {
        let name = path.file_name().map(|name| name.to_string_lossy());
        let name = name.unwrap_or_default();
        let ahead = name
            .strip_suffix(REMOVED)
            .and_then(|name| name.strip_suffix('.'))
            .and_then(|name| name.rsplit_once("-ahead-"));
        ahead.is_some_and(|(_, id)| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
    };
    let siblings = checkout
        .parent()
        .and_then(|parent| fs::read_dir(parent).ok());
    let siblings = siblings.into_iter().flatten().flatten();
    siblings.map(|entry| entry.path()).filter(is_left).collect()
}

/// Have the next item of the Merge Queue prepared while another one is being tested, if the
/// settings want that and nothing speaks against it. `None` if there is nothing to do.
pub(super) fn prepare_next(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
) -> anyhow::Result<Option<Notice>> {
    let settings = config.finalize_for(&board.slug);
    let Some(repo) = repo_of(board).filter(|_| settings.prepare_ahead) else {
        return Ok(None);
    };
    let Some((after, before)) = store.merge_under_test(board.id)? else {
        return Ok(None);
    };
    let queue = store.merge_queue(board.id)?;
    let Some((key, round)) = queue.iter().find(|(_, round)| !round.is_starting()) else {
        return Ok(None);
    };
    if store.open_ahead(round.id)?.is_some() {
        return Ok(None);
    }
    let Some((head, base)) = branches_of_queued(round) else {
        return Ok(None);
    };
    let has_agent = settings.agent.is_some() || round.chosen_agent.is_some();
    if !has_agent || before.base_ref.as_deref() != Some(base) {
        return Ok(None);
    }
    if let Some(socket) = store.other_session_of_item(round.item_id)?
        && !has_ended(herdr, &socket)
    {
        return Ok(None);
    }
    let Some(item) = store.get_item(board.id, key)? else {
        return Ok(None);
    };
    let Some(checkout) = round.worktree_path.as_deref().map(Path::new) else {
        return Ok(None);
    };

    let commits = {
        let Ok(_alone) = hold_worktrees(repo, SYNC_LIMIT) else {
            return Ok(None);
        };
        commits_to_prepare(store, repo, round.id, &before, (head, base), checkout)?
    };
    let Some((started_from, built_on)) = commits else {
        return Ok(None);
    };
    if let Some(review) = auto_review::accepted_by(store, &item)?
        && !auto_review::is_mergeable(store, board, config, &item, &review)?
    {
        return Ok(None);
    }

    let id = store.begin_ahead(NewMergeAhead {
        finalize_id: round.id,
        after_id: before.id,
        started_from: &started_from,
        built_on: &built_on,
        checkout: &format!("{}-ahead", checkout.display()),
    })?;
    let Some(id) = id else {
        return Ok(None);
    };
    let key = item.key.clone();
    Ok(Some(
        match open_tab(store, herdr, board, config, &item, id, checkout) {
            Ok(tab) => Notice::Preparing { key, after, tab },
            Err(error) => {
                store.forget_ahead(id)?;
                let (what, reason) = ("prepares it ahead", format!("{error:#}"));
                Notice::Waiting { key, what, reason }
            }
        },
    ))
}

/// Where the item is, and the commit of the item before it, which is still being merged. `None`
/// if it was prepared on top of that before, or if that would come to nothing.
fn commits_to_prepare(
    store: &Store,
    repo: &Path,
    round: i64,
    before: &ItemFinalize,
    (head, base): (&str, &str),
    checkout: &Path,
) -> anyhow::Result<Option<(String, String)>> {
    let Some(built_on) = tested_commit(store, repo, before)? else {
        return Ok(None);
    };
    if store.was_prepared_on(round, &built_on)? {
        return Ok(None);
    }
    let (started_from, tip) = (
        rev_parse(repo, &branch(head)),
        rev_parse(repo, &branch(base)),
    );
    let (Some(started_from), Some(tip)) = (started_from, tip) else {
        return Ok(None);
    };
    // Its Finalizer has yet to bring in what is new, and then this commit is not the last one.
    let own_ahead = store.used_ahead(before.id)?;
    let own_built_on = own_ahead.as_ref().map(|it| it.built_on.as_str());
    if !covers(repo, &built_on, &tip, own_built_on)? {
        return Ok(None);
    }
    // Otherwise there is something that its Finalizer has to look at when it is its turn.
    let is_ready = checkout.is_dir()
        && rev_parse(checkout, "HEAD").as_ref() == Some(&started_from)
        && is_clean(checkout)?;
    Ok(is_ready.then_some((started_from, built_on)))
}

fn open_tab(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    item: &Item,
    id: i64,
    dir: &Path,
) -> anyhow::Result<String> {
    let label = format!("{} · start preparing", item_label(item));
    let mode = config.workspace_mode_for(&board.slug);
    let target = create_side_tab(store, herdr, board, item, mode, dir, &label)?;
    store.set_ahead_start_tab(id, target.tab_id.as_deref())?;
    let command = format!("item finalize prepare {} --id {id}", item.key);
    tab::run(herdr, board, &target, &command)?;
    Ok(target.tab_id.unwrap_or(target.pane_id))
}

/// Start the Finalizer that prepares an item ahead: `item finalize prepare`, which a tab was
/// opened for. If that fails, the item is merged in the ordinary way when its turn comes.
pub fn run(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    id: i64,
    out: &mut dyn Write,
) -> anyhow::Result<()> {
    // To the end: once it is released, the next sync closes this tab.
    let Some(_alive) = Alive::hold_in_turn(store, &lock_name(id))? else {
        return Err(anyhow!("another process already prepares {key}"));
    };
    let herdr = Herdr::new();
    if let Err(error) = start(store, &herdr, board, config, key, id, out) {
        let why = format!("{error:#}");
        let _ = writeln!(out, "{key} is not prepared ahead: {why}");
        store.void_ahead(id, &why)?;
        if let (Some(ahead), Some(repo)) = (store.merge_ahead(id)?, repo_of(board)) {
            // Otherwise the next sync does it.
            let _ = tidy_up(store, &herdr, repo, &ahead);
        }
    }
    go_on_from_tab(store, board, config, out);
    Ok(())
}

fn start(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    key: &str,
    id: i64,
    out: &mut dyn Write,
) -> anyhow::Result<()> {
    let not_wanted = || anyhow!("nobody waits for that any more");
    let ahead = store
        .merge_ahead(id)?
        .filter(|it| it.state == AheadState::Starting && it.agent.is_none())
        .ok_or_else(not_wanted)?;
    let item = store
        .get_item(board.id, key)?
        .filter(|item| item.id == ahead.item_id)
        .ok_or_else(not_wanted)?;
    let round = store
        .finalize_by_id(ahead.finalize_id)?
        .filter(ItemFinalize::is_queued)
        .ok_or_else(not_wanted)?;
    let repo = repo_of(board).ok_or_else(|| anyhow!("the board has no repository checkout"))?;
    let review = auto_review::accepted_by(store, &item)?;
    let options = FinalizeOptions::from_config(config, board, round.chosen_agent.clone())
        .ok_or_else(|| anyhow!("finalize is disabled: [finalize] agent is not set any more"))?;
    let options = FinalizeOptions {
        auto_review: review.as_ref().map(|review| review.id),
        ..options
    };
    let settings = config.finalize_for(&board.slug);
    let target = target_to_merge(herdr, board, &item, &settings, &options)?
        .filter(|target| is_target_of(target, &round))
        .ok_or_else(|| anyhow!("its branch or its Base Branch is not what it was"))?;

    let _ = writeln!(
        out,
        "\npreparing {key} ahead, on top of {} at {}…",
        ahead.after,
        short_commit(&ahead.built_on)
    );
    let checkout = Path::new(&ahead.checkout);
    {
        let _alone = hold_worktrees(repo, CREATION_LIMIT)?;
        let from = &ahead.started_from;
        let add = ["worktree", "add", "--quiet", "--detach"];
        git(repo, &[&add[..], &[&ahead.checkout, from]].concat())?;
    }
    let setup = config.setup_for(&board.slug);
    let prepared = prepare(repo, checkout, &setup, &mut |step| {
        let _ = writeln!(out, "{step}");
    })?;
    if let Some(warning) = &prepared.warning {
        let _ = writeln!(out, "warning: {warning}");
    }

    let plan = Plan::new(store, herdr, board, &item, &target, &options, Some(&ahead))?;
    let (mode, label) = (options.workspace_mode, &plan.tab_label);
    let spawn = create_side_tab(store, herdr, board, &item, mode, checkout, label)?;
    let agent = AheadAgent {
        agent: &plan.agent,
        pane_id: &spawn.pane_id,
        workspace_id: &spawn.workspace_id,
        tab_id: spawn.tab_id.as_deref(),
        token: &plan.token,
    };
    // From here on, whoever finds that it does not count closes the tab.
    if !store.set_ahead_agent(id, &agent).unwrap_or(false) {
        close_start_target(herdr, &spawn);
        return Err(not_wanted());
    }
    let boot = Boot {
        herdr,
        board,
        item: &item,
        assignment: Assignment::Finalize,
        kind: &options.agent_kind,
        args: &options.agent_args,
        name: &plan.agent,
        target: &spawn,
    };
    boot.start()?;
    // Booting takes a while.
    let is_wanted = |ahead: Option<MergeAhead>| ahead.is_some_and(|it| it.state.is_open());
    if !is_wanted(store.merge_ahead(id)?) {
        return Err(not_wanted());
    }
    boot.brief(&plan.prompt)?;
    if !store.ahead_is_briefed(id)? {
        return Err(not_wanted());
    }
    let _ = writeln!(out, "{} prepares {key}", plan.agent);
    Ok(())
}

/// Whether an item is still to be merged from and to the branches that it was queued with.
fn is_target_of(target: &FinalizeTarget, round: &ItemFinalize) -> bool {
    target.branch.is_some() && target.branch == round.head_ref && target.base_ref == round.base_ref
}

/// Take down that the Finalizer with the `token` is done with preparing an item: the tests have
/// passed. `None` if it is the turn of the item already, so that this is the end of its merge.
pub fn report_ready(
    store: &mut Store,
    board: &Board,
    item: &Item,
    token: &str,
    note: Option<&str>,
) -> anyhow::Result<Option<MergeAhead>> {
    let Some(ahead) = still_counts(store, board, item, token)? else {
        return Ok(None);
    };
    let place = Path::new(&ahead.checkout);
    let tested = rev_parse(place, "HEAD").ok_or_else(|| anyhow!("{} is gone", place.display()))?;
    for (commit, whose) in [
        (&ahead.built_on, &ahead.after),
        (&ahead.started_from, &item.key),
    ] {
        if !finalize::branch_is_merged(place, commit, &tested)? {
            return Err(anyhow!(
                "{} does not have commit {} of {whose}, so this is not what is to be tested; \
                 nothing was recorded. Merge it there and run the tests again, then retry finish",
                place.display(),
                short_commit(commit)
            ));
        }
    }
    let changes = changes(place)?;
    if !changes.is_empty() {
        return Err(anyhow!(
            "{} contains modified or untracked files, which would not be merged; nothing was \
             recorded. Remove what your tests have left, then retry finish:\n{}",
            place.display(),
            changes.trim_end()
        ));
    }
    if let Some(review) = auto_review::accepted_by(store, item)?
        && let Some(reviewed) = &review.commit
    {
        let seen = guard_reviewed(place, &item.key, &tested, reviewed, &ahead.built_on);
        if let Err(error) = seen {
            let why = format!("{error:#}");
            store.ahead_has_failed(ahead.id, Some(&why), false)?;
            return Err(error);
        }
    }
    // Otherwise its turn has just come.
    Ok(store.ahead_is_ready(ahead.id, note)?.then_some(ahead))
}

/// The same for one that could not be merged on top of the item before it. That is only the
/// failure of this item if the one before it is merged.
pub fn report_failed(
    store: &mut Store,
    board: &Board,
    item: &Item,
    token: &str,
    note: Option<&str>,
    needs_rework: bool,
) -> anyhow::Result<Option<MergeAhead>> {
    let Some(ahead) = still_counts(store, board, item, token)? else {
        return Ok(None);
    };
    if needs_rework && note.is_none_or(|note| note.trim().is_empty()) {
        return Err(anyhow!(
            "a Rework needs a reason; say in the note what has to change"
        ));
    }
    let failed = store.ahead_has_failed(ahead.id, note, needs_rework)?;
    Ok(failed.then_some(ahead))
}

/// What the Finalizer with the `token` prepares. `None` if it is not one that prepares, or not
/// any more, and an error if that does not count any more or it has come to a result before.
fn still_counts(
    store: &mut Store,
    board: &Board,
    item: &Item,
    token: &str,
) -> anyhow::Result<Option<MergeAhead>> {
    let key = &item.key;
    let void = |why: &str| {
        anyhow!(
            "{key} is not prepared ahead any more: {why}. Nothing was changed, and there is \
             nothing left to do: stop here"
        )
    };
    let Some(ahead) = store.ahead_with_token(item.id, token)? else {
        let why = store.ahead_is_void_because(item.id, token)?;
        return why.map_or(Ok(None), |why| Err(void(&why)));
    };
    if matches!(ahead.state, AheadState::Ready | AheadState::Failed) {
        return Err(anyhow!(
            "you have reported your result for {key} already; there is nothing left to do"
        ));
    }
    let Some(repo) = repo_of(board) else {
        return Ok(Some(ahead));
    };
    // It is there: it runs this.
    let at_work = MergeAhead {
        state: AheadState::Ready,
        ..ahead.clone()
    };
    if let Some(why) = void_because(store, &Herdr::new(), repo, &at_work, RESULT_LIMIT)? {
        // The next sync finds the same, and closes the tab.
        return match store.void_ahead(ahead.id, &why)? {
            true => Err(void(&why)),
            // Its turn has just come, and the merge itself looks again.
            false => still_counts(store, board, item, token),
        };
    }
    Ok(Some(ahead))
}

/// What came of an item whose turn it is and that was Prepared Ahead.
pub(super) enum Taken {
    /// Its Finalizer goes on, and merges it once the tests have passed.
    GoesOn(ItemFinalize),
    /// It was ready, and is merged.
    Merged(Box<FinalizeFinish>),
    /// It could not be merged, and that counts now.
    Failed(ItemFinalize),
}

/// Go on with what was Prepared Ahead for an item whose turn it is. `None` if there is nothing
/// that counts, and a Finalizer has to be started as for any other item. The caller has claimed
/// the `round`, and `options` name the Automatic Review that has accepted the item, if one has.
#[allow(clippy::too_many_arguments)]
pub(super) fn take_over(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    item: &Item,
    round: &ItemFinalize,
    options: &FinalizeOptions,
    out: &mut dyn Write,
) -> anyhow::Result<Option<Taken>> {
    let Some(repo) = repo_of(board) else {
        return Ok(None);
    };
    let settings = config.finalize_for(&board.slug);
    while let Some(ahead) = wait_for(store, herdr, repo, round, out)? {
        // What is wrong with it is for the ordinary start to say.
        let target = target_to_merge(herdr, board, item, &settings, options);
        let Some(target) = target.ok().flatten().filter(|it| is_target_of(it, round)) else {
            give_up(store, herdr, repo, &ahead, AHEAD_NOT_QUEUED, out)?;
            return Ok(None);
        };
        // What the item would be merged with now, also if its Worktree was made again.
        let round = ItemFinalize {
            worktree_path: target.worktree_path(),
            source_checkout: Some(target.source.to_string_lossy().into_owned()),
            ..round.clone()
        };
        let merged = if ahead.state == AheadState::Ready {
            let review = auto_review::accepted_by(store, item)?;
            let reviewed = review.as_ref().and_then(|review| review.commit.as_deref());
            let args = &settings.merge_args;
            match merge_round(store, board, &round, Some(&ahead), reviewed, args) {
                Err(MergeError::Retry(error)) => {
                    // Nobody is there who could.
                    give_up(store, herdr, repo, &ahead, &format!("{error:#}"), out)?;
                    return Ok(None);
                }
                merged => Some(merged),
            }
        } else {
            None
        };

        let pending = match adopt(store, board, item, &round, options, &ahead) {
            Ok(pending) => pending,
            // Its Finalizer has come to a result in this moment.
            Err(StoreError::PreparedOtherwise(_)) => continue,
            Err(StoreError::LeftMergeQueue(key)) => {
                return Err(Refusal::MergeCancelled { key }.into());
            }
            Err(error) => return Err(error.into()),
        };
        if let Some(review) = options.auto_review {
            // The Finalizer goes on from here.
            store.end_auto_review(review)?;
        }
        let (token, note) = (pending.token.clone(), ahead.note.as_deref());
        return Ok(Some(match merged {
            Some(Ok(merged)) => {
                let finished = complete(store, board, item, &pending, merged, note)?;
                Taken::Merged(Box::new(finished))
            }
            Some(Err(MergeError::Refused(error) | MergeError::Retry(error))) => {
                let why = format!("{error:#}");
                Taken::Failed(store.fail_finalize(board.id, &item.key, &token, Some(&why))?)
            }
            None if ahead.state == AheadState::Failed => {
                let needs_rework = ahead.needs_rework;
                let failed = auto_review::fail_merge(
                    store,
                    herdr,
                    board,
                    config,
                    item,
                    &token,
                    note,
                    needs_rework,
                )?;
                for notice in &failed.progress.notices {
                    let _ = writeln!(out, "{notice}");
                }
                Taken::Failed(failed.finalize)
            }
            None => Taken::GoesOn(pending),
        }));
    }
    Ok(None)
}

/// What was prepared for an item whose turn it is, if it counts: the Base Branch is what it was
/// tested with. Waits for a Finalizer that is just being started.
fn wait_for(
    store: &mut Store,
    herdr: &Herdr,
    repo: &Path,
    round: &ItemFinalize,
    out: &mut dyn Write,
) -> anyhow::Result<Option<MergeAhead>> {
    let started = Instant::now();
    let mut has_said_so = false;
    while let Some(ahead) = store.open_ahead(round.id)? {
        // If nobody can tell whether it counts, it does not.
        let looked = void_because(store, herdr, repo, &ahead, RESULT_LIMIT).and_then(|why| {
            let merged = || not_merged_yet(repo, round, &ahead);
            why.map_or_else(merged, |why| Ok(Some(why)))
        });
        let mut why = looked.unwrap_or_else(|error| Some(format!("{error:#}")));
        if why.is_none() && ahead.state != AheadState::Starting {
            return Ok(Some(ahead));
        }
        if why.is_none() && started.elapsed() >= START_LIMIT {
            why = Some(AHEAD_TOO_SLOW.to_string());
        }
        if let Some(why) = why {
            give_up(store, herdr, repo, &ahead, &why, out)?;
            return Ok(None);
        }
        if !has_said_so {
            let _ = writeln!(out, "waiting for the Finalizer that prepares it…");
            has_said_so = true;
        }
        thread::sleep(Duration::from_millis(200));
    }
    Ok(None)
}

/// Why the Base Branch is not what the item was tested with, if so. Before its turn there was
/// still time for that.
fn not_merged_yet(
    repo: &Path,
    round: &ItemFinalize,
    ahead: &MergeAhead,
) -> anyhow::Result<Option<String>> {
    let base = round.base_ref.as_deref().unwrap_or_default();
    match rev_parse(repo, &branch(base)) {
        Some(tip) if has_become(repo, &tip, &ahead.built_on)? => Ok(None),
        Some(tip) => not_what_was_tested(repo, base, &tip, ahead).map(Some),
        None => Ok(Some(moved_on(base))),
    }
}

/// Do without what was prepared: the item is merged in the ordinary way.
fn give_up(
    store: &mut Store,
    herdr: &Herdr,
    repo: &Path,
    ahead: &MergeAhead,
    why: &str,
    out: &mut dyn Write,
) -> anyhow::Result<()> {
    let _ = writeln!(out, "what was prepared ahead does not count: {why}");
    store.void_ahead(ahead.id, why)?;
    if !Alive::is_held(store, &lock_name(ahead.id)) {
        let ahead = store.merge_ahead(ahead.id)?;
        if let Some(ahead) = ahead.filter(|it| it.state == AheadState::Void) {
            // Otherwise the next sync does it.
            let _ = tidy_up(store, herdr, repo, &ahead);
        }
    }
    Ok(())
}

/// Make the Finalizer that has prepared an item the one that merges it.
fn adopt(
    store: &mut Store,
    board: &Board,
    item: &Item,
    round: &ItemFinalize,
    options: &FinalizeOptions,
    ahead: &MergeAhead,
) -> Result<ItemFinalize, StoreError> {
    // In another session, its ids would be those of somebody else.
    let is_here = store.other_session_of_ahead(ahead.id)?.is_none();
    let here = |id: &'_ Option<String>| id.clone().filter(|_| is_here);
    let (pane, workspace, tab) = (
        here(&ahead.pane_id),
        here(&ahead.workspace_id),
        here(&ahead.tab_id),
    );
    store.start_finalize(NewFinalize {
        queued: Some(round.id),
        board_id: board.id,
        key: &item.key,
        agent: ahead.agent.as_deref().unwrap_or_default(),
        pane_id: pane.as_deref(),
        workspace_id: workspace.as_deref(),
        tab_id: tab.as_deref(),
        token: ahead.token.as_deref().unwrap_or_default(),
        base_ref: round.base_ref.as_deref(),
        head_ref: round.head_ref.as_deref(),
        worktree_path: round.worktree_path.as_deref(),
        source_checkout: round.source_checkout.as_deref(),
        auto_review: options.auto_review,
        ahead: Some(ahead),
    })
}
