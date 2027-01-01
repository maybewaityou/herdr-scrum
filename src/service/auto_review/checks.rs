//! Check rounds: the Definition of Done checks of an item.
//!
//! A round passes through several processes. Whoever moves the item to Review asks for
//! the round and tries to open a tab for it; an agent's sandbox may not let it reach
//! Herdr, and then the next sync does that ([`advance`]). In the tab, `item
//! check` runs the checks ([`check_item`]).
//!
//! The Developer Agent runs `item check` itself before it reports. What has passed then
//! does not run again, and a run that still goes on when the item comes to Review is the
//! one that Automatic Review waits for.
//!
//! The process that is to run the checks may have to wait for its turn, see [`check_queue`]. The
//! round is still pending meanwhile, and its lock tells it from one that nobody has begun with.

use std::fs::{File, TryLockError};
use std::io::{self, Write};
use std::path::Path;

use anyhow::{Context, anyhow};

use super::tab::{self, Alive};
use super::{Notice, Progress, checkout_dir, checkout_dir_ready, is_on};
use crate::config::Config;
use crate::domain::{
    Board, CheckRound, CheckState, DodCheckResult, Item, Message, Status, short_commit,
};
use crate::herdr::Herdr;
use crate::service::after_checks;
use crate::service::badges::{refresh_item_badges, refresh_workspace_summary};
use crate::service::check_queue::{self, Runner, Turn};
use crate::service::dod::{CheckNotRun, CheckResults, Checks, OnFailure, changes, check_dir, head};
use crate::service::sessions::OtherSessions;
use crate::service::start::{create_side_tab, item_label};
use crate::service::steps_back;
use crate::service::worktree::mode_of_the_work_in;
use crate::store::Store;

/// Name of the lock that shows that a round is being run, or waits for its turn.
fn lock_name(round: i64) -> String {
    format!("check-{round}")
}

/// Start the checks of the items in `keys` that were asked for.
pub(super) fn start_requested(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    keys: &[String],
    progress: &mut Progress,
) -> anyhow::Result<()> {
    let sessions = OtherSessions::new(herdr);
    for (key, round, session) in store.open_checks(board.id)? {
        if keys.contains(&key) && is_unopened(&round) && sessions.is_ours(session.as_deref()) {
            let notice = launch(store, herdr, board, config, &key, &round, progress);
            progress.add(&key, notice);
        }
    }
    Ok(())
}

/// Start the checks that nobody could start so far, and give up those whose
/// process is gone. Those of another Herdr session are left to that one, unless it has
/// ended.
pub(super) fn advance(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    progress: &mut Progress,
) -> anyhow::Result<()> {
    let sessions = OtherSessions::new(herdr);
    for (key, round, session) in store.open_checks(board.id)? {
        if is_unopened(&round) && !is_on(config, board) || !sessions.is_ours(session.as_deref()) {
            continue;
        }
        let notice = match gone(store, &round) {
            _ if is_unopened(&round) => launch(store, herdr, board, config, &key, &round, progress),
            None => continue,
            // Without a tab, the agent has run them itself. It reported meanwhile, and
            // the run was stopped with it.
            Some(CheckRound::STOPPED)
                if round.tab_id.is_none()
                    && is_on(config, board)
                    && super::waits_for_checks(store, round.item_id)? =>
            {
                let Some(round) = store.request_stopped_check(&round)? else {
                    continue;
                };
                launch(store, herdr, board, config, &key, &round, progress)
            }
            Some(why) => interrupt(store, board, &key, &round, why, config),
        };
        progress.add(&key, notice);
    }
    Ok(())
}

/// End the rounds whose process is gone, of items that are still worked on. In the database they
/// go on, and an agent that has ended its turn would seem to wait for them forever.
///
/// Those of items in Review are left to [`advance`]: more follows from them there.
pub(in crate::service) fn end_abandoned(
    store: &mut Store,
    board: &Board,
    config: &Config,
) -> anyhow::Result<()> {
    for (key, round, _) in store.open_checks(board.id)? {
        let Some(why) = gone(store, &round) else {
            continue;
        };
        let item = store.get_item(board.id, &key)?;
        if item.is_some_and(|item| item.status != Status::Review) {
            interrupt(store, board, &key, &round, why, config)?;
        }
    }
    Ok(())
}

fn is_unopened(round: &CheckRound) -> bool {
    round.state == CheckState::Pending && round.opened_at.is_none()
}

/// Why an open round will have no result, if the process that has taken it on is gone.
fn gone(store: &Store, round: &CheckRound) -> Option<&'static str> {
    match round.state {
        CheckState::Running => (!is_running(store, round.id)).then_some(CheckRound::STOPPED),
        CheckState::Pending if !round.is_under_way() => None,
        // While it waited for its turn.
        CheckState::Pending if Alive::was_killed(store, &lock_name(round.id)) => {
            Some(CheckRound::STOPPED)
        }
        CheckState::Pending => (tab::is_overdue(round.opened_at.as_deref())
            && !is_waiting(store, round))
        .then_some(CheckRound::NEVER_RAN),
        CheckState::Passed | CheckState::Failed | CheckState::Cancelled => None,
    }
}

/// End a round whose process was stopped, now that somebody asks for another one. It
/// would look as if its result was still to come.
pub(super) fn give_up_stopped(
    store: &mut Store,
    board: &Board,
    item: &Item,
    config: &Config,
) -> anyhow::Result<()> {
    if let Some(round) = store.current_check(item.id)?
        && gone(store, &round) == Some(CheckRound::STOPPED)
    {
        interrupt(store, board, &item.key, &round, CheckRound::STOPPED, config)?;
    }
    Ok(())
}

/// `None` when another process has done something with the round meanwhile, when
/// Automatic Review waits for its result and will say that there is none, or when the
/// item is not in Review: its agent is still at work and can run them again.
fn interrupt(
    store: &mut Store,
    board: &Board,
    key: &str,
    round: &CheckRound,
    note: &str,
    config: &Config,
) -> anyhow::Result<Option<Notice>> {
    if !store.interrupt_check(round, note)? {
        return Ok(None);
    }
    forget_runner(store, round.id);
    steps_back::wake(store, round.item_id);
    // Best effort: a later sync or the background timer looks again as well.
    let _ = after_checks::checks_ended(store, board, config, round.item_id);
    let item = store.get_item(board.id, key)?;
    if item.is_none_or(|item| item.status != Status::Review)
        || super::waits_for_checks(store, round.item_id)?
    {
        return Ok(None);
    }
    Ok(Some(Notice::Interrupted {
        key: key.to_string(),
        note: note.to_string(),
    }))
}

/// `None` when another process launches the round.
fn launch(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    key: &str,
    round: &CheckRound,
    progress: &mut Progress,
) -> anyhow::Result<Option<Notice>> {
    let Some(item) = store.get_item(board.id, key)? else {
        return Ok(None);
    };
    if !store.claim_check(round.id)? {
        return Ok(None);
    }
    let opened = open(
        store,
        herdr,
        board,
        config,
        &item,
        round,
        &mut progress.warnings,
    );
    match opened {
        Ok(step) => Ok(step),
        Err(error) => {
            store.release_check(round.id)?;
            Ok(Some(Notice::Waiting {
                key: key.to_string(),
                what: "starts the DoD checks",
                reason: format!("{error:#}"),
            }))
        }
    }
}

fn open(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    item: &Item,
    round: &CheckRound,
    warnings: &mut Vec<Message>,
) -> anyhow::Result<Option<Notice>> {
    let key = &item.key;
    let (dir, recreated) = match checkout_dir_ready(store, board, config, item) {
        Ok(found) => found,
        // Waiting does not bring it back.
        Err(error) => return interrupt(store, board, key, round, &format!("{error:#}"), config),
    };
    if let Some(warning) = recreated {
        warnings.push(warning);
    }
    let checks = Checks::plan(store, config.dod_for(&board.slug), item, dir.clone())?;
    if checks.all_passed() {
        let commit = checks.commit.clone();
        let Some(_alive) = begin(store, round)? else {
            return Ok(None);
        };
        run(
            store,
            board,
            config,
            round,
            checks,
            &mut io::sink(),
            OnFailure::Continue,
        )?;
        return Ok(Some(Notice::AlreadyPassed {
            key: key.clone(),
            commit,
        }));
    }

    let label = format!("{} · checks", item_label(item));
    let mode = mode_of_the_work_in(store, board, config, item);
    let target = create_side_tab(store, herdr, board, item, mode, &dir, &label)?;
    store.set_check_tab(round.id, &target.workspace_id, target.tab_id.as_deref())?;
    let round_id = round.id.to_string();
    tab::run(
        herdr,
        board,
        &target,
        &["item", "check", key, "--round", &round_id],
    )?;
    Ok(Some(Notice::Checking {
        key: key.clone(),
        tab: target.tab_id.unwrap_or(target.pane_id),
    }))
}

/// How a call of [`check_item`] ended.
#[derive(Debug)]
pub enum CheckRun {
    Finished {
        results: Vec<DodCheckResult>,
        /// Checks that did not run because an earlier one failed.
        not_run: Vec<CheckNotRun>,
        /// Why nobody can rely on the results once the item is reported, if so. In Review
        /// this is not told: whoever asks there wants to know now.
        void: Option<String>,
        /// The worktree was created again because its directory had been deleted.
        warning: Option<Message>,
        /// Keep this until the process ends. The tab of a finished round is
        /// closed otherwise, together with whatever still goes on in it.
        alive: Alive,
    },
    /// The result of the `automatic` round is not wanted any more, or somebody else gets
    /// it. Whoever asks for the checks themselves gets an error instead: they would take
    /// it for a pass.
    NotNeeded,
    /// `config.toml` cannot be read: the round was given back and waits for the next sync.
    Paused,
}

/// Who asks for the checks, and how a failure is treated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckRequest {
    /// The round of the board that opened a tab. It runs every check, so that the item goes
    /// back to its agent with all reasons.
    Round(i64),
    /// A human or the item's agent, from their pane. It stops at the first failure unless
    /// `all` is set.
    ByHand { all: bool },
}

/// Run the checks of an item that is In Progress or in Review in this process.
///
/// `request` says whether a round of the board asked for them, whatever the settings of
/// Automatic Review say, or a human or the item's agent from `caller_pane`.
pub fn check_item(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    request: CheckRequest,
    caller_pane: Option<&str>,
    out: &mut dyn Write,
) -> anyhow::Result<CheckRun> {
    let item = store
        .get_item(board.id, key)?
        .ok_or_else(|| anyhow!("item not found: {key}"))?;
    let (automatic, on_failure) = match request {
        CheckRequest::Round(id) => (Some(id), OnFailure::Continue),
        CheckRequest::ByHand { all: true } => (None, OnFailure::Continue),
        CheckRequest::ByHand { all: false } => (None, OnFailure::Stop),
    };
    if let Some(id) = automatic
        && config.settings_unreadable
    {
        let Some(round) = store
            .current_check(item.id)?
            .filter(|round| round.id == id && round.state == CheckState::Pending)
        else {
            return Ok(CheckRun::NotNeeded);
        };
        store.unclaim_check(round.id)?;
        let _ = writeln!(
            out,
            "{key} waits for its DoD checks: config.toml cannot be read; the next sync runs \
             them once the file is corrected"
        );
        return Ok(CheckRun::Paused);
    }
    let round = match automatic {
        Some(id) => store.current_check(item.id)?.filter(|it| it.id == id),
        None => Some(request_by_hand(store, board, config, &item, caller_pane)?),
    };
    let Some(round) = round else {
        return Ok(CheckRun::NotNeeded);
    };
    let Some(alive) = hold(store, &round)? else {
        if automatic.is_none() {
            return Err(anyhow!("the checks of {key} are already running"));
        }
        return Ok(CheckRun::NotNeeded);
    };

    let mut round = round;
    match check_in_turn(store, board, config, &item, &mut round, on_failure, out) {
        Ok((Some(outcome), warning)) => Ok(CheckRun::Finished {
            void: why_void(store, board, config, &item, &outcome.results),
            results: outcome.results,
            not_run: outcome.not_run,
            warning,
            alive,
        }),
        Ok((None, _)) if automatic.is_some() => Ok(CheckRun::NotNeeded),
        Ok((None, _)) => Err(anyhow!(
            "the checks of {key} have no result: {}",
            why_no_result(store, board, key)?
        )),
        Err(error) => {
            interrupt(store, board, key, &round, &format!("{error:#}"), config)?;
            Err(error)
        }
    }
}

fn request_by_hand(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
    caller_pane: Option<&str>,
) -> anyhow::Result<CheckRound> {
    let key = &item.key;
    store.guard_checkable(item, caller_pane)?;
    let dod = config.dod_for(&board.slug);
    if dod.items.iter().all(|entry| entry.check().is_none()) {
        return Err(anyhow!(
            "no entry of the Definition of Done of board {} has a `check`",
            board.slug
        ));
    }
    check_dir(
        store,
        board,
        item,
        mode_of_the_work_in(store, board, config, item),
    )?
    .ok_or_else(|| anyhow!("the board has no repository checkout"))?;
    if let Some(round) = store.current_check(item.id)?
        && let Some(place) = running_place(store, &round)
    {
        let what = match round.state {
            CheckState::Pending => "waiting for their turn",
            _ => "running",
        };
        return Err(anyhow!("the checks of {key} are already {what}{place}"));
    }
    give_up_stopped(store, board, item, config)?;
    let round = store.request_check_by_hand(board.id, key, caller_pane)?;
    // The item may have been Waiting for Approval. The next sync finds nothing to change,
    // so it would leave the badges as they are.
    if let Some(after) = store.get_item(board.id, key)?
        && after.status != item.status
    {
        let herdr = Herdr::new();
        let mode = mode_of_the_work_in(store, board, config, &after);
        refresh_item_badges(&herdr, store, &after, mode);
        refresh_workspace_summary(&herdr, store, board, config.workspace_mode_for(&board.slug));
    }
    Ok(round)
}

/// Why nobody waits any more for the result of a run that somebody asked for themselves,
/// and what they can do about it.
fn why_no_result(store: &Store, board: &Board, key: &str) -> anyhow::Result<String> {
    let item = store
        .get_item(board.id, key)?
        .ok_or_else(|| anyhow!("item not found: {key}"))?;
    let status = item.column().label();
    Ok(match item.status {
        Status::Review if store.current_check(item.id)?.is_some() => format!(
            "it was reported meanwhile on another commit or with uncommitted changes, and \
             that gets a run of its own; `item show {key}` shows its result"
        ),
        Status::InProgress | Status::Review => {
            format!("it was moved or reported again meanwhile; run `item check {key}` again")
        }
        Status::Backlog | Status::Ready | Status::Blocked => {
            format!("it is {status} now; run `item check {key}` again once it is back In Progress")
        }
        Status::Done | Status::Cancelled => {
            format!("it is {status} now, so nobody needs them any more")
        }
    })
}

/// See [`CheckRun::Finished`].
fn why_void(
    store: &Store,
    board: &Board,
    config: &Config,
    item: &Item,
    results: &[DodCheckResult],
) -> Option<String> {
    if item.status == Status::Review {
        return None;
    }
    let dir = checkout_dir(store, board, config, item).ok()?;
    // Without a commit there is none that they could count for.
    let commit = head(&dir)?;
    if !changes(&dir).ok()?.is_empty() {
        return Some(uncommitted(&item.key));
    }
    let is_checked = |result: &DodCheckResult| result.commit.as_ref() == Some(&commit);
    (!results.iter().all(is_checked)).then(|| {
        let key = &item.key;
        format!(
            "the checkout has changed while the checks ran, so their results do not count once \
             {key} is reported: run `item check {key}` again"
        )
    })
}

/// What to do about results that are about more than a commit.
fn uncommitted(key: &str) -> String {
    format!(
        "the checkout has uncommitted changes, so these results do not count once {key} is \
         reported: commit, then run `item check {key}` again"
    )
}

/// Whether the process that runs a round, waits for its turn, or does what follows from the
/// round, exists.
pub(in crate::service) fn is_running(store: &Store, round: i64) -> bool {
    Alive::is_held(store, &lock_name(round))
}

/// Whether a process waits for its turn to run a round.
fn is_waiting(store: &Store, round: &CheckRound) -> bool {
    // Nobody waits in a database in memory, for which every lock seems to be held.
    round.state == CheckState::Pending && store.path().is_some() && is_running(store, round.id)
}

/// Where the checks of an item run right now (such as ` in tab w1:t2`), or wait for their turn
/// to; `None` when they do not.
pub(in crate::service) fn running_place(store: &Store, round: &CheckRound) -> Option<String> {
    let runs = round.state == CheckState::Running && is_running(store, round.id);
    (runs || is_waiting(store, round)).then(|| match &round.tab_id {
        Some(tab) => format!(" in tab {tab}"),
        None => String::new(),
    })
}

/// `None` when another process has the round.
fn hold(store: &Store, round: &CheckRound) -> anyhow::Result<Option<Alive>> {
    Alive::hold(store, &lock_name(round.id)).context("lock the check round")
}

/// `None` when another process has begun the round, or it is over.
fn begin(store: &Store, round: &CheckRound) -> anyhow::Result<Option<Alive>> {
    // In this order: a running round without the lock looks abandoned.
    let alive = hold(store, round)?;
    if alive.is_none() || !store.begin_check(round.id)? {
        return Ok(None);
    }
    Ok(alive)
}

/// Run the checks as soon as it is their turn on this computer and no other run uses the same
/// checkout: items that share one would otherwise build and test on top of each other.
///
/// `None` when nobody waits for the result any more. `round` is running from its turn on.
fn check_in_turn(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
    round: &mut CheckRound,
    on_failure: OnFailure,
    out: &mut dyn Write,
) -> anyhow::Result<(Option<CheckResults>, Option<Message>)> {
    let dod = config.dod_for(&board.slug);
    let (dir, mut warning) = checkout_dir_ready(store, board, config, item)?;
    let mut checks = Checks::plan(store, dod, item, dir)?;
    let runs_any = !checks.all_passed();
    let turn = if runs_any {
        let mut is_wanted = || store.check_is_pending(round.id).unwrap_or(true);
        let runner = Runner::Round(round.id);
        let checkout = checks.dir.as_path();
        check_queue::take_turn(
            store,
            config,
            runner,
            Some(checkout),
            &mut is_wanted,
            &mut |ahead| {
                say_ahead(ahead, out);
                steps_back::wake(store, item.id);
            },
        )?
    } else {
        Some(Turn::default())
    };
    let Some(_turn) = turn else {
        return Ok((None, warning));
    };
    if !store.begin_check(round.id)? {
        return Ok((None, warning));
    }
    round.state = CheckState::Running;
    steps_back::wake(store, item.id);
    let _checkout = if runs_any {
        // It may be gone, or hold something else by now.
        let (dir, recreated) = checkout_dir_ready(store, board, config, item)?;
        warning = warning.or(recreated);
        let turn = take_turn(&dir, out).with_context(|| format!("lock {}", dir.display()))?;
        checks = Checks::plan(store, dod, item, dir)?;
        Some(turn)
    } else {
        None
    };
    if checks.is_empty() {
        return Err(anyhow!("the Definition of Done has no checks any more"));
    }
    let _ = writeln!(out, "{} {}", item.key, item.title);
    let _ = match &checks.commit {
        Some(commit) => writeln!(
            out,
            "Definition of Done checks on commit {} in {}",
            short_commit(commit),
            checks.dir.display()
        ),
        // Minutes before they are through.
        None if item.status != Status::Review && head(&checks.dir).is_some() => writeln!(
            out,
            "Definition of Done checks in {}\n{}",
            checks.dir.display(),
            uncommitted(&item.key)
        ),
        None => writeln!(
            out,
            "Definition of Done checks in {}, on more than a commit: \
             the results only count once",
            checks.dir.display()
        ),
    };
    let outcome = run(store, board, config, round, checks, out, on_failure)?;
    if let Some(outcome) = &outcome
        && !outcome.not_run.is_empty()
    {
        say_not_run(&item.key, outcome, out);
    }
    Ok((outcome, warning))
}

/// Say which checks did not run after a failure, and how to run all of them.
fn say_not_run(key: &str, outcome: &CheckResults, out: &mut dyn Write) {
    let Some(by) = outcome.stopped_by.as_deref() else {
        return;
    };
    let _ = writeln!(out, "\nnot run because `{by}` failed:");
    for check in &outcome.not_run {
        let _ = writeln!(out, "  - {}", check.text);
    }
    let _ = writeln!(out, "run `item check {key} --all` to run all checks");
}

/// Tell whoever watches that `ahead` other runs come first.
pub(super) fn say_ahead(ahead: u32, out: &mut dyn Write) {
    let _ = writeln!(
        out,
        "waiting for other checks on this computer: {ahead} ahead"
    );
    let _ = out.flush();
}

/// Wait until no other checks run in `dir`, and keep others waiting while the
/// returned file is open.
pub(super) fn take_turn(dir: &Path, out: &mut dyn Write) -> io::Result<File> {
    let file = File::open(dir)?;
    match file.try_lock() {
        Ok(()) => return Ok(file),
        Err(TryLockError::WouldBlock) => {}
        Err(TryLockError::Error(error)) => return Err(error),
    }
    let _ = writeln!(out, "waiting for other checks in {}", dir.display());
    file.lock()?;
    Ok(file)
}

/// `None` when nobody waits for the result any more.
fn run(
    store: &mut Store,
    board: &Board,
    config: &Config,
    round: &CheckRound,
    checks: Checks,
    out: &mut dyn Write,
    on_failure: OnFailure,
) -> anyhow::Result<Option<CheckResults>> {
    store.set_check_commit(round.id, checks.commit.as_deref())?;
    // A failed query is no reason to throw the work away.
    let mut wanted = || store.check_is_running(round.id).unwrap_or(true);
    let Some(outcome) = checks.run(out, &mut wanted, on_failure) else {
        return Ok(None);
    };
    let recorded = store.finish_check(round, &outcome.results, outcome.not_run.len())?;
    steps_back::wake(store, round.item_id);
    if recorded {
        // Best effort: a later sync or the background timer looks again as well.
        let _ = after_checks::checks_ended(store, board, config, round.item_id);
    }
    Ok(recorded.then_some(outcome))
}

/// Remove what a killed process leaves behind of a round it ran.
pub(in crate::service) fn forget_runner(store: &Store, round: i64) {
    Alive::forget(store, &lock_name(round));
}
