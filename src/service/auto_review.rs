//! Automatic Review: the Definition of Done checks of an item start as soon as
//! it was moved to Review.
//!
//! A check round passes through several processes. Whoever moves the item asks
//! for the round and tries to open a tab for it; an agent's sandbox may not let
//! it reach Herdr, and then the next sync does that ([`advance`]). In the tab,
//! `item check` runs the checks ([`check_item`]), so that the user can watch
//! them and neither a move nor a sync has to wait for them.

use std::fmt;
use std::fs::{self, File, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow};
use jiff::Timestamp;

use super::dod::{Checks, check_dir, clean_commit};
use super::finalize::{own_command, shell_quote};
use super::notify::{notification_title, notify};
use super::start::{close_start_target, create_side_tab, item_label};
use crate::config::{self, Config};
use crate::domain::{Board, CheckRound, CheckState, DodCheckResult, Item, Status, short_commit};
use crate::herdr::Herdr;
use crate::store::Store;

/// How long the shell of a new tab may take until it runs the checks. Without a
/// limit, a tab that somebody closed at once would leave its item "checking".
const START_GRACE_SECS: i64 = 120;

/// What happened to the check round of an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckStep {
    Started {
        key: String,
        tab: String,
    },
    /// Nothing had to run.
    AlreadyPassed {
        key: String,
        commit: Option<String>,
    },
    /// No tab could be opened. The next sync tries again.
    Waiting {
        key: String,
        reason: String,
    },
    /// The round ended without a result.
    Interrupted {
        key: String,
        note: String,
    },
}

impl CheckStep {
    pub fn is_problem(&self) -> bool {
        matches!(
            self,
            CheckStep::Waiting { .. } | CheckStep::Interrupted { .. }
        )
    }
}

impl fmt::Display for CheckStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CheckStep::Started { key, tab } => {
                write!(f, "{key}: running the DoD checks in tab {tab}")
            }
            CheckStep::AlreadyPassed { key, commit } => {
                write!(f, "{key}: the DoD checks have already passed")?;
                match commit {
                    Some(commit) => write!(f, " on commit {}", short_commit(commit)),
                    None => Ok(()),
                }
            }
            CheckStep::Waiting { key, reason } => {
                write!(f, "{key}: the next sync starts the DoD checks ({reason})")
            }
            CheckStep::Interrupted { key, note } => {
                write!(
                    f,
                    "{key}: the DoD checks have no result: {note}; \
                     `item check {key}` runs them again"
                )
            }
        }
    }
}

/// What a sync or a move did for the check rounds of a board. Neither of them
/// fails because of a round.
#[derive(Debug, Default)]
pub struct CheckProgress {
    pub steps: Vec<CheckStep>,
    pub warnings: Vec<String>,
}

impl CheckProgress {
    fn add(&mut self, key: &str, step: anyhow::Result<Option<CheckStep>>) {
        match step {
            Ok(step) => self.steps.extend(step),
            Err(error) => self.warnings.push(format!("{key}: DoD checks: {error:#}")),
        }
    }
}

/// Whether an explicit move to Review starts the checks on this board.
pub fn runs_checks(config: &Config, board: &Board) -> bool {
    config.review_for(&board.slug).automatic() && config.dod_for(&board.slug).gate_active()
}

/// Ask for the checks of an item that was just moved to Review explicitly.
///
/// This only writes to the database, so that it cannot get lost: the process may
/// belong to an agent that stops at any moment.
pub(super) fn request(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
) -> anyhow::Result<()> {
    if !runs_checks(config, board) {
        return Ok(());
    }
    let commit = clean_commit(&checkout(board, config, item)?);
    store.request_check(board.id, &item.key, commit.as_deref())?;
    Ok(())
}

/// Start the checks of the items in `keys` that were asked for.
pub(super) fn start_requested(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    keys: &[String],
) -> anyhow::Result<CheckProgress> {
    let mut progress = CheckProgress::default();
    for (key, round) in store.open_checks(board.id)? {
        if keys.contains(&key) && is_unopened(&round) {
            progress.add(&key, launch(store, herdr, board, config, &key, &round));
        }
    }
    Ok(progress)
}

/// Every sync calls this: start the checks that nobody could start so far, and
/// give up those whose process is gone.
pub fn advance(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
) -> anyhow::Result<CheckProgress> {
    let mut progress = CheckProgress::default();
    for (key, round) in store.open_checks(board.id)? {
        let step = match round.state {
            _ if is_unopened(&round) => {
                if !runs_checks(config, board) {
                    continue;
                }
                launch(store, herdr, board, config, &key, &round)
            }
            CheckState::Running if !Alive::is_held(store, round.id) => {
                interrupt(store, &key, &round, CheckRound::STOPPED)
            }
            CheckState::Pending if is_overdue(&round) => {
                interrupt(store, &key, &round, CheckRound::NEVER_RAN)
            }
            _ => continue,
        };
        if let Ok(Some(step @ CheckStep::Interrupted { .. })) = &step {
            let warning = announce(config, board, &step.to_string());
            progress.warnings.extend(warning);
        }
        progress.add(&key, step);
    }
    Ok(progress)
}

/// Notify the user, if they want that. Returns why it did not work.
fn announce(config: &Config, board: &Board, body: &str) -> Option<String> {
    if !config.notifications.enabled {
        return None;
    }
    let title = notification_title(Some(&board.slug));
    let error = notify(&config.notifications, &title, body).err()?;
    Some(format!("notification: {error}"))
}

fn is_unopened(round: &CheckRound) -> bool {
    round.state == CheckState::Pending && round.opened_at.is_none()
}

fn is_overdue(round: &CheckRound) -> bool {
    let opened = round.opened_at.as_deref().map(str::parse::<Timestamp>);
    match opened {
        Some(Ok(opened)) => Timestamp::now().duration_since(opened).as_secs() >= START_GRACE_SECS,
        _ => true,
    }
}

/// `None` when another process has done something with the round meanwhile.
fn interrupt(
    store: &mut Store,
    key: &str,
    round: &CheckRound,
    note: &str,
) -> anyhow::Result<Option<CheckStep>> {
    if !store.interrupt_check(round, note)? {
        return Ok(None);
    }
    forget_runner(store, round.id);
    Ok(Some(CheckStep::Interrupted {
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
) -> anyhow::Result<Option<CheckStep>> {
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
            Ok(Some(CheckStep::Waiting {
                key: key.to_string(),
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
) -> anyhow::Result<Option<CheckStep>> {
    let key = &item.key;
    let dir = match checkout(board, config, item) {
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
        return Ok(Some(CheckStep::AlreadyPassed {
            key: key.clone(),
            commit,
        }));
    }

    let label = format!("{} · checks", item_label(item));
    let target = create_side_tab(store, herdr, board, item, &dir, &label)?;
    store.set_check_tab(round.id, &target.workspace_id, target.tab_id.as_deref())?;
    let command = tab_command(&board.slug, key, round.id);
    if let Err(error) = herdr.pane_run(&target.pane_id, &command) {
        close_start_target(herdr, &target);
        return Err(error).context("run the checks in their tab");
    }
    Ok(Some(CheckStep::Started {
        key: key.clone(),
        tab: target.tab_id.unwrap_or(target.pane_id),
    }))
}

/// What the shell of the tab is told to run.
///
/// Herdr types it. If a startup file of the shell asks something at that moment,
/// it takes the first character, and a command without that one could be any
/// other: hence the space.
fn tab_command(slug: &str, key: &str, round: i64) -> String {
    let mut command = " ".to_string();
    // The shell does not have the environment of this process, and would look
    // for the board in the default place.
    let dirs = config::moved_plugin_dirs();
    if !dirs.is_empty() {
        command.push_str("env ");
    }
    for (name, dir) in dirs {
        command.push_str(&format!("{name}={} ", shell_quote(&dir.to_string_lossy())));
    }
    let slug = if slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        slug.to_string()
    } else {
        shell_quote(slug)
    };
    command.push_str(&format!(
        "{} --board {slug} item check {key} --round {round}",
        own_command()
    ));
    command
}

/// How a call of [`check_item`] ended.
#[derive(Debug)]
pub enum CheckRun {
    Finished {
        results: Vec<DodCheckResult>,
        /// The failure was to be announced, and could not be.
        warning: Option<String>,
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
    let Some(_alive) = begin(store, &round)? else {
        if automatic.is_none() {
            return Err(anyhow!("the checks of {key} are already running"));
        }
        return Ok(CheckRun::NotNeeded);
    };

    let results = match check_in_turn(store, board, config, &item, &round, out) {
        Ok(Some(results)) => results,
        Ok(None) => return Ok(CheckRun::NotNeeded),
        Err(error) => {
            let running = CheckRound {
                state: CheckState::Running,
                ..round
            };
            let step = interrupt(store, key, &running, &format!("{error:#}"))?;
            if let Some(step) = step.filter(|_| automatic.is_some()) {
                announce(config, board, &step.to_string());
            }
            return Err(error);
        }
    };
    let failed: Vec<&str> = results
        .iter()
        .filter(|result| !result.passed)
        .map(|result| result.text.as_str())
        .collect();
    // Whoever typed the command sees how it ended.
    let warning = if automatic.is_some() && !failed.is_empty() {
        let body = format!("{key}: DoD checks failed: {}", failed.join(", "));
        announce(config, board, &body)
    } else {
        None
    };
    Ok(CheckRun::Finished { results, warning })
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
    checkout(board, config, item)?;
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

/// For the Done gate: where the checks of an item run right now (such as
/// ` in tab w1:t2`), `None` when they do not.
pub(super) fn running_place(store: &Store, round: &CheckRound) -> Option<String> {
    let runs = round.state == CheckState::Running && Alive::is_held(store, round.id);
    runs.then(|| match &round.tab_id {
        Some(tab) => format!(" in tab {tab}"),
        None => String::new(),
    })
}

fn checkout(board: &Board, config: &Config, item: &Item) -> anyhow::Result<PathBuf> {
    check_dir(board, item, config.workspace_mode_for(&board.slug))
        .ok_or_else(|| anyhow!("the board has no repository checkout"))
}

/// `None` when another process has begun the round, or it is over.
fn begin(store: &Store, round: &CheckRound) -> anyhow::Result<Option<Alive>> {
    // In this order: a running round without the lock looks abandoned.
    let alive = Alive::hold(store, round.id).context("lock the check round")?;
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
    let dir = checkout(board, config, item)?;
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

fn take_turn(dir: &Path, out: &mut dyn Write) -> io::Result<File> {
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

/// Shows that the process running a round exists: the system releases the lock
/// with the process, however that ends.
struct Alive {
    /// An in-memory database has no other process that would look.
    lock: Option<(PathBuf, File)>,
}

impl Alive {
    fn path(store: &Store, round: i64) -> Option<PathBuf> {
        Some(store.path()?.with_extension(format!("check-{round}.lock")))
    }

    /// `None` when another process runs the round.
    fn hold(store: &Store, round: i64) -> io::Result<Option<Self>> {
        let Some(path) = Self::path(store, round) else {
            return Ok(Some(Self { lock: None }));
        };
        let file = File::create(&path)?;
        match file.try_lock() {
            Ok(()) => {
                let lock = Some((path, file));
                Ok(Some(Self { lock }))
            }
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    fn is_held(store: &Store, round: i64) -> bool {
        let Some(path) = Self::path(store, round) else {
            return true;
        };
        match File::open(path) {
            Ok(file) => file.try_lock().is_err(),
            Err(error) => error.kind() != io::ErrorKind::NotFound,
        }
    }
}

/// Remove what a killed process leaves behind of a round it ran.
pub(super) fn forget_runner(store: &Store, round: i64) {
    if let Some(path) = Alive::path(store, round) {
        let _ = fs::remove_file(path);
    }
}

impl Drop for Alive {
    fn drop(&mut self) {
        if let Some((path, _)) = &self.lock {
            let _ = fs::remove_file(path);
        }
    }
}
