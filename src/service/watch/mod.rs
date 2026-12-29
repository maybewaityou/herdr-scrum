//! The Background Timer: launchd or systemd runs `watch run` every minute, which
//! syncs all boards and runs the Facilitator.
//!
//! Each run is a process of its own. One that stayed would go on with the old
//! build after an update of the plugin, because nothing restarts it.
//!
//! What is installed names a link in the state directory, not the build. An
//! update lands in a new directory and `scripts/refresh-cli-link.sh` moves the
//! link there, so the timer never has to be installed again.

mod launchd;
mod systemd;

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use crate::config;
use crate::domain::Board;
use crate::process;
use crate::service::file_lock::FileLock;
use crate::store::Store;

/// A timer that is silent for this long does not work.
const MAX_SILENCE: SignedDuration = SignedDuration::from_mins(5);

/// launchd appends to one file forever.
const MAX_LOG_BYTES: u64 = 1024 * 1024;

/// What the scheduler runs, and with which environment: it has next to none of
/// its own, in particular not the user's PATH.
struct Job {
    program: PathBuf,
    env: Vec<(&'static str, String)>,
    /// Where launchd writes the output. systemd has its journal.
    log: PathBuf,
}

#[derive(Debug, Clone, Copy)]
enum Scheduler {
    Launchd,
    Systemd,
}

impl Scheduler {
    fn of_this_system() -> Self {
        if cfg!(target_os = "macos") {
            Self::Launchd
        } else {
            Self::Systemd
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Launchd => "launchd",
            Self::Systemd => "systemd",
        }
    }

    /// The files that describe the timer. It is installed if the first exists.
    fn files(self, name: &str) -> Vec<PathBuf> {
        match self {
            Self::Launchd => vec![launchd::path(name)],
            Self::Systemd => vec![systemd::path(name, "timer"), systemd::path(name, "service")],
        }
    }

    fn contents(self, name: &str, job: &Job) -> Vec<String> {
        match self {
            Self::Launchd => vec![launchd::plist(name, job)],
            Self::Systemd => vec![systemd::timer(), systemd::service(job)],
        }
    }

    fn load(self, name: &str) -> anyhow::Result<()> {
        match self {
            Self::Launchd => launchd::load(name),
            Self::Systemd => systemd::load(name),
        }
    }

    /// Stop the timer and the run it may be in the middle of.
    fn unload(self, name: &str) -> anyhow::Result<()> {
        match self {
            Self::Launchd => launchd::unload(name),
            Self::Systemd => systemd::unload(name),
        }
    }

    /// Take notice of files that were removed.
    fn forget(self) -> anyhow::Result<()> {
        match self {
            Self::Launchd => Ok(()),
            Self::Systemd => systemd::reload(),
        }
    }

    fn is_loaded(self, name: &str) -> bool {
        match self {
            Self::Launchd => launchd::is_loaded(name),
            Self::Systemd => systemd::is_loaded(name),
        }
    }
}

/// The Background Timer of the state directory in use. Another one, as tests and
/// development builds have, gets a timer of its own.
pub struct BackgroundTimer {
    scheduler: Scheduler,
    name: String,
    /// Has the link, the result of the last run and the log.
    dir: PathBuf,
}

#[derive(Debug, Serialize)]
pub struct TimerStatus {
    pub scheduler: &'static str,
    pub installed: bool,
    /// Why it does not do its work, if it is installed.
    pub problem: Option<String>,
    pub last_run: Option<LastRun>,
    /// The build that it runs.
    pub program: Option<PathBuf>,
    pub unit: PathBuf,
    /// How to see what it printed.
    pub log: String,
}

impl TimerStatus {
    pub fn works(&self) -> bool {
        self.installed && self.problem.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastRun {
    pub at: String,
    pub result: RunResult,
    #[serde(default)]
    pub error: Option<String>,
    /// Why the Hub could not be asked. The boards were synced all the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunResult {
    Ok,
    /// Without Herdr no agent works, so there is nothing to do.
    HerdrNotRunning,
    Failed,
}

impl LastRun {
    pub fn now(result: RunResult, error: Option<String>) -> Self {
        Self {
            at: Timestamp::now().to_string(),
            result,
            error,
            hub_error: None,
        }
    }

    /// How long ago it was.
    pub fn age(&self) -> Option<SignedDuration> {
        let at = self.at.parse::<Timestamp>().ok()?;
        Some(Timestamp::now().duration_since(at))
    }
}

impl BackgroundTimer {
    pub fn new() -> Self {
        let state = config::plugin_state_dir();
        let state = std::path::absolute(&state).unwrap_or(state);
        let mut name = format!("{}.watch", config::PLUGIN_ID);
        if !config::state_dir_is_default() {
            name = format!(
                "{name}.{:016x}",
                fnv1a(state.as_os_str().as_encoded_bytes())
            );
        }
        Self {
            scheduler: Scheduler::of_this_system(),
            name,
            dir: state.join("watch"),
        }
    }

    /// Install the timer for this build, or again for another one.
    pub fn install(&self) -> anyhow::Result<()> {
        let build = std::env::current_exe()
            .and_then(|exe| exe.canonicalize())
            .context("find this build")?;
        self.scheduler.unload(&self.name)?;
        let installed = self
            .write(&build)
            .and_then(|()| self.scheduler.load(&self.name));
        if installed.is_err() {
            // The next login would otherwise start what has failed here.
            let _ = self.remove();
        }
        installed
    }

    /// `false` if there was nothing to remove.
    pub fn uninstall(&self) -> anyhow::Result<bool> {
        if !self.is_installed() && !self.dir.exists() {
            return Ok(false);
        }
        self.scheduler.unload(&self.name)?;
        self.remove()?;
        Ok(true)
    }

    fn write(&self, build: &Path) -> anyhow::Result<()> {
        fs::create_dir_all(&self.dir).with_context(|| format!("create {}", self.dir.display()))?;
        let link = self.link();
        remove_if_there(&link)?;
        symlink(build, &link).with_context(|| format!("create {}", link.display()))?;

        let job = Job {
            program: link,
            env: environment(),
            log: self.log(),
        };
        let files = self.scheduler.files(&self.name);
        for (file, content) in files.iter().zip(self.scheduler.contents(&self.name, &job)) {
            if let Some(dir) = file.parent() {
                fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
            }
            fs::write(file, content).with_context(|| format!("write {}", file.display()))?;
        }
        Ok(())
    }

    fn remove(&self) -> anyhow::Result<()> {
        for file in self.scheduler.files(&self.name) {
            remove_if_there(&file)?;
        }
        match fs::remove_dir_all(&self.dir) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(error).with_context(|| format!("remove {}", self.dir.display()));
            }
            _ => {}
        }
        self.scheduler.forget()
    }

    fn is_installed(&self) -> bool {
        self.unit().exists()
    }

    pub fn status(&self) -> TimerStatus {
        let installed = self.is_installed();
        let last_run = self.last_run();
        TimerStatus {
            scheduler: self.scheduler.label(),
            installed,
            problem: installed.then(|| self.problem(last_run.as_ref())).flatten(),
            last_run,
            program: fs::read_link(self.link()).ok(),
            unit: self.unit(),
            log: match self.scheduler {
                Scheduler::Launchd => self.log().display().to_string(),
                Scheduler::Systemd => format!("journalctl --user -u {}", self.name),
            },
        }
    }

    fn problem(&self, last_run: Option<&LastRun>) -> Option<String> {
        const AGAIN: &str = "run `herdr-scrum watch install` again";
        let link = self.link();
        if !link.exists() {
            let build = fs::read_link(&link).unwrap_or(link);
            return Some(format!(
                "the build it runs is gone ({}); {AGAIN}",
                build.display()
            ));
        }
        if !self.scheduler.is_loaded(&self.name) {
            let scheduler = self.scheduler.label();
            return Some(format!("{scheduler} has not loaded it; {AGAIN}"));
        }
        // The link is as old as the installation or the last update.
        let linked = fs::symlink_metadata(&link)
            .and_then(|link| link.modified())
            .ok()
            .and_then(|at| Timestamp::try_from(at).ok())
            .map(|at| Timestamp::now().duration_since(at));
        let ran = last_run.and_then(LastRun::age);
        let silence = linked.into_iter().chain(ran).min();
        if let Some(silence) = silence.filter(|silence| *silence > MAX_SILENCE) {
            return Some(format!(
                "it has not finished a run for {}m; {AGAIN}",
                silence.as_mins()
            ));
        }
        let error = last_run?.error.as_deref()?;
        Some(format!("its last run failed: {error}"))
    }

    pub fn last_run(&self) -> Option<LastRun> {
        let text = fs::read_to_string(self.last_run_path()).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// Remember a run for `status`, unless the timer is not installed (any more).
    pub fn record(&self, run: &LastRun) -> anyhow::Result<()> {
        if !self.dir.exists() {
            return Ok(());
        }
        let path = self.last_run_path();
        // A reader never finds half a file.
        let new = path.with_extension("new");
        fs::write(&new, serde_json::to_string(run)?)?;
        fs::rename(&new, &path)?;
        Ok(())
    }

    /// Start a new log file when the old one is full. This run still writes to
    /// the old one, which it has inherited.
    pub fn rotate_log(&self) {
        let log = self.log();
        if self.log_size() > MAX_LOG_BYTES {
            let _ = fs::rename(&log, log.with_extension("old.log"));
        }
    }

    /// 0 if the output goes elsewhere.
    pub fn log_size(&self) -> u64 {
        fs::metadata(self.log()).map_or(0, |log| log.len())
    }

    fn unit(&self) -> PathBuf {
        self.scheduler.files(&self.name).swap_remove(0)
    }

    /// `scripts/refresh-cli-link.sh` knows this path as well.
    fn link(&self) -> PathBuf {
        self.dir.join("herdr-scrum")
    }

    fn last_run_path(&self) -> PathBuf {
        self.dir.join("last-run.json")
    }

    fn log(&self) -> PathBuf {
        self.dir.join("output.log")
    }
}

fn remove_if_there(path: &Path) -> anyhow::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(error).with_context(|| format!("remove {}", path.display()))
        }
        _ => Ok(()),
    }
}

/// What a run needs from the environment of the installation.
fn environment() -> Vec<(&'static str, String)> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = Vec::new();
    for dir in std::env::split_paths(&path) {
        if dir.is_absolute() && dir.is_dir() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }

    let mut env = vec![
        // For `herdr`, `git` and the notifier.
        (
            "PATH",
            std::env::join_paths(&dirs)
                .unwrap_or(path)
                .to_string_lossy()
                .into_owned(),
        ),
        // Which Herdr session to ask. Without it, a sync would also take the
        // agents of other sessions for gone.
        (
            "HERDR_SOCKET_PATH",
            config::socket_path().to_string_lossy().into_owned(),
        ),
    ];
    // Herdr sets it for plugins. The plain name survives an update of Herdr
    // better, so the path is only for a binary that has no other way to be found.
    let herdr = config::herdr_bin_path();
    let named = dirs
        .iter()
        .map(|dir| dir.join("herdr"))
        .find(|file| file.is_file())
        .and_then(|file| file.canonicalize().ok());
    if herdr.contains('/') && Path::new(&herdr).canonicalize().ok() != named {
        env.push(("HERDR_BIN_PATH", herdr));
    }
    for (name, dir) in config::moved_plugin_dirs() {
        env.push((name, dir.to_string_lossy().into_owned()));
    }
    env
}

/// Unlike the hasher of the standard library, this stays the same in every
/// build: the name has to be found again.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Run a command of the scheduler.
fn call(program: &str, args: &[&str]) -> anyhow::Result<()> {
    let output = process::output(Command::new(program).args(args))
        .with_context(|| format!("run {program}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("`{program} {}` failed: {}", args.join(" "), stderr.trim());
    }
    Ok(())
}

/// Shows that a `sync --watch` runs: the system releases the lock with the
/// process, however that ends. `None` for the board means all boards.
pub fn hold_watcher(store: &Store, board: Option<&Board>) -> io::Result<Option<FileLock>> {
    let Some(path) = watcher_path(store, board) else {
        return Ok(None);
    };
    // Several can run at the same time.
    FileLock::shared(File::create(path)?).map(Some)
}

/// Whether a `sync --watch` that covers `board` runs.
pub fn has_watcher(store: &Store, board: &Board) -> bool {
    [None, Some(board)].into_iter().any(|board| {
        watcher_path(store, board)
            .and_then(|path| File::open(path).ok())
            .is_some_and(|file| FileLock::try_exclusive(file).is_err())
    })
}

fn watcher_path(store: &Store, board: Option<&Board>) -> Option<PathBuf> {
    let extension = match board {
        Some(board) => format!("watch-{}.lock", board.id),
        None => "watch.lock".to_string(),
    };
    Some(store.path()?.with_extension(extension))
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    fn timer(dir: &Path) -> BackgroundTimer {
        BackgroundTimer {
            scheduler: Scheduler::of_this_system(),
            name: "test".to_string(),
            dir: dir.join("watch"),
        }
    }

    #[test]
    fn the_name_of_a_timer_never_changes() {
        // The published test vectors of FNV-1a.
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn a_run_is_only_recorded_for_an_installed_timer() {
        let temp = tempfile::tempdir().expect("tempdir");
        let timer = timer(temp.path());
        let run = LastRun::now(RunResult::Failed, Some("no space left".to_string()));
        timer.record(&run).expect("not installed");
        assert_eq!(timer.last_run(), None);

        fs::create_dir(&timer.dir).expect("dir");
        timer.record(&run).expect("record");
        assert_eq!(timer.last_run(), Some(run));
    }

    #[test]
    fn a_full_log_is_replaced() {
        let temp = tempfile::tempdir().expect("tempdir");
        let timer = timer(temp.path());
        timer.rotate_log();
        fs::create_dir(&timer.dir).expect("dir");
        fs::write(timer.log(), "short").expect("log");
        timer.rotate_log();
        assert_eq!(timer.log_size(), 5);

        let full = "x".repeat(MAX_LOG_BYTES as usize + 1);
        fs::write(timer.log(), full).expect("log");
        timer.rotate_log();
        assert_eq!(timer.log_size(), 0);
        assert!(timer.dir.join("output.old.log").exists());
    }

    /// A database with two boards.
    fn two_boards() -> (tempfile::TempDir, Store, [Board; 2]) {
        let temp = tempfile::tempdir().expect("tempdir");
        let mut store = Store::open(&temp.path().join("scrum.db")).expect("store");
        let one = store.get_or_create_board("one", "One", None).expect("one");
        let two = store.get_or_create_board("two", "Two", None).expect("two");
        (temp, store, [one, two])
    }

    /// Watchers come and go, and each is noticed for as long as it is there.
    fn watch_in_turn(store: &Store, boards: &[Board; 2]) {
        let covered = || boards.each_ref().map(|board| has_watcher(store, board));
        assert_eq!(covered(), [false, false]);

        let watcher = hold_watcher(store, Some(&boards[0])).expect("hold");
        let another = hold_watcher(store, Some(&boards[0])).expect("hold twice");
        assert_eq!(covered(), [true, false]);
        drop((watcher, another));
        assert_eq!(covered(), [false, false]);

        let _watcher = hold_watcher(store, None).expect("hold");
        assert_eq!(covered(), [true, true]);
    }

    #[test]
    fn a_watcher_is_noticed_for_the_boards_it_covers() {
        let (_temp, store, boards) = two_boards();
        watch_in_turn(&store, &boards);
    }

    #[test]
    fn a_process_that_is_being_started_does_not_pass_for_a_watcher() {
        let (_temp, store, boards) = two_boards();
        thread::scope(|scope| {
            let starting = scope.spawn(|| {
                for _ in 0..100 {
                    process::status(&mut Command::new("true")).expect("run true");
                }
            });
            while !starting.is_finished() {
                watch_in_turn(&store, &boards);
            }
        });
    }
}
