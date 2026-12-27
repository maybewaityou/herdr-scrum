//! Check rounds: the Definition of Done checks of an item in Review.
//!
//! A round passes through several processes. Whoever moves the item asks for the
//! round and tries to open a tab for it; an agent's sandbox may not let it reach
//! Herdr, and then the next sync does that ([`advance`]). In the tab, `item
//! check` runs the checks ([`check_item`]).

use std::fs::{File, TryLockError};
use std::io::{self, Write};
use std::path::Path;

use anyhow::{Context, anyhow};

use super::tab::{self, Alive};
use super::{Notice, Progress, checkout_dir, is_on};
use crate::config::Config;
use crate::domain::{Board, CheckRound, CheckState, DodCheckResult, Item, Status, short_commit};
use crate::herdr::Herdr;
use crate::service::dod::Checks;
use crate::service::start::{create_side_tab, item_label};
use crate::store::Store;

/// Name of the lock that shows that a round is being run.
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
    for (key, round) in store.open_checks(board.id)? {
        if keys.contains(&key) && is_unopened(&round) {
            let notice = launch(store, herdr, board, config, &key, &round);
            progress.add(&key, notice);
        }
    }
    Ok(())
}

/// Start the checks that nobody could start so far, and give up those whose
/// process is gone.
pub(super) fn advance(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    progress: &mut Progress,
) -> anyhow::Result<()> {
    for (key, round) in store.open_checks(board.id)? {
        let notice = match round.state {
            _ if is_unopened(&round) => {
                if !is_on(config, board) {
                    continue;
                }
                launch(store, herdr, board, config, &key, &round)
            }
            CheckState::Running if !is_running(store, round.id) => {
                interrupt(store, &key, &round, CheckRound::STOPPED)
            }
            CheckState::Pending if tab::is_overdue(round.opened_at.as_deref()) => {
                interrupt(store, &key, &round, CheckRound::NEVER_RAN)
            }
            _ => continue,
        };
        progress.add(&key, notice);
    }
    Ok(())
}

fn is_unopened(round: &CheckRound) -> bool {
    round.state == CheckState::Pending && round.opened_at.is_none()
}

/// `None` when another process has done something with the round meanwhile, or
/// when Automatic Review waits for its result and will say that there is none.
fn interrupt(
    store: &mut Store,
    key: &str,
    round: &CheckRound,
    note: &str,
) -> anyhow::Result<Option<Notice>> {
    if !store.interrupt_check(round, note)? {
        return Ok(None);
    }
    forget_runner(store, round.id);
    if super::waits_for_checks(store, round.item_id)? {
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
) -> anyhow::Result<Option<Notice>> {
    let Some(item) = store.get_item(board.id, key)? else {
        return Ok(None);
    };
    if !store.claim_check(round.id)? {
        return Ok(None);
    }
    let opened = open(store, herdr, board, config, &item, round);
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
) -> anyhow::Result<Option<Notice>> {
    let key = &item.key;
    let dir = match checkout_dir(board, config, item) {
        Ok(dir) => dir,
        // Waiting does not bring it back.
        Err(error) => return interrupt(store, key, round, &format!("{error:#}")),
    };
    let checks = Checks::plan(store, config.dod_for(&board.slug), item, dir.clone())?;
    if checks.all_passed() {
        let commit = checks.commit.clone();
        let Some(_alive) = begin(store, round)? else {
            return Ok(None);
        };
        run(store, round, checks, &mut io::sink())?;
        return Ok(Some(Notice::AlreadyPassed {
            key: key.clone(),
            commit,
        }));
    }

    let label = format!("{} · checks", item_label(item));
    let target = create_side_tab(store, herdr, board, item, &dir, &label)?;
    store.set_check_tab(round.id, &target.workspace_id, target.tab_id.as_deref())?;
    tab::run(
        herdr,
        board,
        &target,
        &format!("item check {key} --round {}", round.id),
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
        /// Keep this until the process ends. The tab of a finished round is
        /// closed otherwise, together with whatever still goes on in it.
        alive: Alive,
    },
    /// The result of the round is not wanted any more, or somebody else gets it.
    NotNeeded,
}

/// Run the checks of an item in Review in this process.
///
/// `automatic` is the round that a tab was opened for. Without it, a human asks
/// for the checks, whatever the settings of Automatic Review say.
pub fn check_item(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    automatic: Option<i64>,
    out: &mut dyn Write,
) -> anyhow::Result<CheckRun> {
    let item = store
        .get_item(board.id, key)?
        .ok_or_else(|| anyhow!("item not found: {key}"))?;
    let round = match automatic {
        Some(id) => store.current_check(item.id)?.filter(|it| it.id == id),
        None => Some(request_by_hand(store, board, config, &item)?),
    };
    let Some(round) = round else {
        return Ok(CheckRun::NotNeeded);
    };
    let Some(alive) = begin(store, &round)? else {
        if automatic.is_none() {
            return Err(anyhow!("the checks of {key} are already running"));
        }
        return Ok(CheckRun::NotNeeded);
    };

    match check_in_turn(store, board, config, &item, &round, out) {
        Ok(Some(results)) => Ok(CheckRun::Finished { results, alive }),
        Ok(None) => Ok(CheckRun::NotNeeded),
        Err(error) => {
            let running = CheckRound {
                state: CheckState::Running,
                ..round
            };
            interrupt(store, key, &running, &format!("{error:#}"))?;
            Err(error)
        }
    }
}

fn request_by_hand(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
) -> anyhow::Result<CheckRound> {
    let key = &item.key;
    if item.status != Status::Review {
        return Err(anyhow!(
            "{key} is {}; only Review items can be checked",
            item.status.label()
        ));
    }
    let dod = config.dod_for(&board.slug);
    if dod.items.iter().all(|entry| entry.check().is_none()) {
        return Err(anyhow!(
            "no entry of the Definition of Done of board {} has a `check`",
            board.slug
        ));
    }
    checkout_dir(board, config, item)?;
    if let Some(round) = store.current_check(item.id)?
        && round.state == CheckState::Running
    {
        if let Some(place) = running_place(store, &round) {
            return Err(anyhow!("the checks of {key} are already running{place}"));
        }
        interrupt(store, key, &round, CheckRound::STOPPED)?;
    }
    Ok(store.request_check(board.id, key, None)?)
}

/// Whether the process that runs a round, or does what follows from it, exists.
pub(in crate::service) fn is_running(store: &Store, round: i64) -> bool {
    Alive::is_held(store, &lock_name(round))
}

/// For the Done gate: where the checks of an item run right now (such as
/// ` in tab w1:t2`), `None` when they do not.
pub(in crate::service) fn running_place(store: &Store, round: &CheckRound) -> Option<String> {
    let runs = round.state == CheckState::Running && is_running(store, round.id);
    runs.then(|| match &round.tab_id {
        Some(tab) => format!(" in tab {tab}"),
        None => String::new(),
    })
}

/// `None` when another process has begun the round, or it is over.
fn begin(store: &Store, round: &CheckRound) -> anyhow::Result<Option<Alive>> {
    // In this order: a running round without the lock looks abandoned.
    let alive = Alive::hold(store, &lock_name(round.id)).context("lock the check round")?;
    if alive.is_none() || !store.begin_check(round.id)? {
        return Ok(None);
    }
    Ok(alive)
}

/// Run the checks as soon as no other run uses the same checkout: items that
/// share one would otherwise build and test on top of each other.
fn check_in_turn(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
    round: &CheckRound,
    out: &mut dyn Write,
) -> anyhow::Result<Option<Vec<DodCheckResult>>> {
    let dir = checkout_dir(board, config, item)?;
    let _turn = take_turn(&dir, out).with_context(|| format!("lock {}", dir.display()))?;
    let dod = config.dod_for(&board.slug);
    let checks = Checks::plan(store, dod, item, dir)?;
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
        None => writeln!(
            out,
            "Definition of Done checks in {}, on more than a commit: \
             the results only count once",
            checks.dir.display()
        ),
    };
    run(store, round, checks, out)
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
    round: &CheckRound,
    checks: Checks,
    out: &mut dyn Write,
) -> anyhow::Result<Option<Vec<DodCheckResult>>> {
    store.set_check_commit(round.id, checks.commit.as_deref())?;
    // A failed query is no reason to throw the work away.
    let mut wanted = || store.check_is_running(round.id).unwrap_or(true);
    let Some(results) = checks.run(out, &mut wanted) else {
        return Ok(None);
    };
    let recorded = store.finish_check(round, &results)?;
    Ok(recorded.then_some(results))
}

/// Remove what a killed process leaves behind of a round it ran.
pub(in crate::service) fn forget_runner(store: &Store, round: i64) {
    Alive::forget(store, &lock_name(round));
}
