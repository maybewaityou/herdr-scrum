//! The Background Timer: launchd or systemd runs `watch run` every minute, which
//! syncs all boards and runs the Facilitator.
//!
//! Each run is a process of its own. One that stayed would go on with the old
//! build after an update of the plugin, because nothing restarts it.
//!
//! What is installed names a link in the state directory, not the build. An
//! update lands in a new directory and `scripts/refresh-cli-link.sh` moves the
//! link there, so the timer never has to be installed again.
//!
//! On a computer that is connected to a Hub, the [Live Connection](super::live_connection)
//! is installed along with it. That process does stay, so it looks at the link itself
//! ([`LinkedBuild`]) and ends when that leads to another build; the scheduler then starts
//! the new one.

mod launchd;
mod systemd;

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use crate::config;
use crate::domain::Board;
use crate::process;
use crate::service::file_lock::FileLock;
use crate::service::hub;
use crate::service::live_connection::{self, LiveStatus};
use crate::store::Store;

/// A timer that is silent for this long does not work.
const MAX_SILENCE: SignedDuration = SignedDuration::from_mins(5);

/// What helps against most problems.
const AGAIN: &str = "run `herdr-scrum watch install` again";

/// launchd appends to one file forever.
const MAX_LOG_BYTES: u64 = 1024 * 1024;

/// What is installed. Each has a unit of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Task {
    /// The Background Timer, a short run every minute.
    Timer,
    /// The Live Connection, which always runs.
    Connection,
}

impl Task {
    const ALL: [Self; 2] = [Self::Timer, Self::Connection];

    /// The arguments of the program.
    fn args(self) -> [&'static str; 2] {
        match self {
            Self::Timer => ["watch", "run"],
            Self::Connection => ["hub", "run"],
        }
    }
}

/// How long the scheduler waits before it starts the Live Connection again. It ends without
/// a mistake as well, after an update.
const RESTART_SECS: u32 = 10;

/// What the scheduler runs, and with which environment: it has next to none of
/// its own, in particular not the user's PATH.
struct Job {
    task: Task,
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

    /// The files that describe a task. It is installed if the first exists.
    fn files(self, task: Task, name: &str) -> Vec<PathBuf> {
        match (self, task) {
            (Self::Launchd, _) => vec![launchd::path(name)],
            (Self::Systemd, Task::Timer) => {
                vec![systemd::path(name, "timer"), systemd::path(name, "service")]
            }
            (Self::Systemd, Task::Connection) => vec![systemd::path(name, "service")],
        }
    }

    fn contents(self, name: &str, job: &Job) -> Vec<String> {
        match (self, job.task) {
            (Self::Launchd, _) => vec![launchd::plist(name, job)],
            (Self::Systemd, Task::Timer) => vec![systemd::timer(), systemd::service(job)],
            (Self::Systemd, Task::Connection) => vec![systemd::service(job)],
        }
    }

    fn load(self, task: Task, name: &str) -> anyhow::Result<()> {
        match self {
            Self::Launchd => launchd::load(name),
            Self::Systemd => systemd::load(task, name),
        }
    }

    /// Stop a task and the run it may be in the middle of.
    fn unload(self, task: Task, name: &str) -> anyhow::Result<()> {
        match self {
            Self::Launchd => launchd::unload(name),
            Self::Systemd => systemd::unload(task, name),
        }
    }

    /// Take notice of files that were removed.
    fn forget(self) -> anyhow::Result<()> {
        match self {
            Self::Launchd => Ok(()),
            Self::Systemd => systemd::reload(),
        }
    }

    fn is_loaded(self, task: Task, name: &str) -> bool {
        match self {
            Self::Launchd => launchd::is_loaded(name),
            Self::Systemd => systemd::is_loaded(task, name),
        }
    }
}

/// The Background Timer of the state directory in use, with the Live Connection if this
/// computer is connected to a Hub. Another state directory, as tests and development builds
/// have, gets both of its own.
pub struct BackgroundTimer {
    scheduler: Scheduler,
    /// What tells the units of this state directory from those of others.
    suffix: String,
    database: PathBuf,
    /// Has the link, the result of the last run and the logs.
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
    /// `None` if this computer is not connected to a Hub, which needs none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_connection: Option<ConnectionStatus>,
}

/// The unit of the Live Connection.
#[derive(Debug, Serialize)]
pub struct ConnectionStatus {
    pub installed: bool,
    /// Why it does not do its work, if it is installed.
    pub problem: Option<String>,
    /// Whether the process runs, whoever has started it.
    pub running: bool,
    pub unit: PathBuf,
    pub log: String,
    /// How the process gets on with the Hub, for which `hub status` is there.
    #[serde(skip)]
    pub live: LiveStatus,
}

impl ConnectionStatus {
    pub fn works(&self) -> bool {
        self.installed && self.problem.is_none()
    }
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

const LAST_RUN: &str = "last-run.json";

fn read_last_run(dir: &Path) -> Option<LastRun> {
    let text = fs::read_to_string(dir.join(LAST_RUN)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Whether the Background Timer that looks after this database does its work, as far as its
/// last run tells. That takes no time, so that an open board can ask with each refresh.
pub fn has_run_lately(store: &Store) -> bool {
    let run = store
        .path()
        .and_then(|path| read_last_run(&path.with_file_name("watch")));
    run.and_then(|run| run.age())
        .is_some_and(|age| age <= MAX_SILENCE)
}

impl BackgroundTimer {
    pub fn new() -> Self {
        let state = config::plugin_state_dir();
        let state = std::path::absolute(&state).unwrap_or(state);
        let suffix = if config::state_dir_is_default() {
            String::new()
        } else {
            format!(".{:016x}", fnv1a(state.as_os_str().as_encoded_bytes()))
        };
        Self {
            scheduler: Scheduler::of_this_system(),
            suffix,
            database: state.join("scrum.db"),
            dir: state.join("watch"),
        }
    }

    fn name(&self, task: Task) -> String {
        let task = match task {
            Task::Timer => "watch",
            Task::Connection => "hub",
        };
        format!("{}.{task}{}", config::PLUGIN_ID, self.suffix)
    }

    /// Install the timer for this build, or again for another one. The Live Connection
    /// comes along if this computer is connected to a Hub, and goes if it is not.
    pub fn install(&self) -> anyhow::Result<()> {
        let build = std::env::current_exe()
            .and_then(|exe| exe.canonicalize())
            .context("find this build")?;
        for task in Task::ALL {
            self.unload(task)?;
        }
        self.remove_unit(Task::Connection)?;
        let installed = self.install_all(&build);
        if installed.is_err() {
            // The next login would otherwise start what has failed here.
            for task in Task::ALL {
                let _ = self.unload(task);
            }
            let _ = self.remove();
        }
        installed
    }

    fn install_all(&self, build: &Path) -> anyhow::Result<()> {
        self.write(build)?;
        self.load(Task::Timer)?;
        if hub::is_connected(&self.database) {
            self.add_connection()?;
        }
        Ok(())
    }

    fn add_connection(&self) -> anyhow::Result<()> {
        self.write_unit(Task::Connection)?;
        self.load(Task::Connection)
    }

    /// Install only the Live Connection, or again if it does not work, for a computer that was
    /// connected to a Hub after the timer was installed. It runs the same build as the timer.
    ///
    /// `false` if the scheduler has no timer to run. Whether there is to be one is up to the
    /// human.
    pub fn install_connection(&self) -> anyhow::Result<bool> {
        if !self.is_installed(Task::Timer) || self.problem_with(Task::Timer).is_some() {
            return Ok(false);
        }
        self.unload(Task::Connection)?;
        let installed = self.add_connection();
        if installed.is_err() {
            // As in `install`. The timer goes on.
            let _ = self.unload(Task::Connection);
            let _ = self.remove_unit(Task::Connection);
            let _ = self.scheduler.forget();
        }
        installed.map(|()| true)
    }

    fn load(&self, task: Task) -> anyhow::Result<()> {
        self.scheduler.load(task, &self.name(task))
    }

    fn unload(&self, task: Task) -> anyhow::Result<()> {
        self.scheduler.unload(task, &self.name(task))
    }

    /// `false` if there was nothing to remove.
    pub fn uninstall(&self) -> anyhow::Result<bool> {
        if !Task::ALL.iter().any(|task| self.is_installed(*task)) && !self.dir.exists() {
            return Ok(false);
        }
        for task in Task::ALL {
            self.unload(task)?;
        }
        self.remove()?;
        Ok(true)
    }

    /// Remove only the Live Connection, for a computer that is not connected to a Hub any
    /// more. `false` if there was none.
    pub fn uninstall_connection(&self) -> anyhow::Result<bool> {
        if !self.is_installed(Task::Connection) {
            return Ok(false);
        }
        self.unload(Task::Connection)?;
        self.remove_unit(Task::Connection)?;
        self.scheduler.forget()?;
        Ok(true)
    }

    fn write(&self, build: &Path) -> anyhow::Result<()> {
        fs::create_dir_all(&self.dir).with_context(|| format!("create {}", self.dir.display()))?;
        let link = self.link();
        remove_if_there(&link)?;
        symlink(build, &link).with_context(|| format!("create {}", link.display()))?;

        self.write_unit(Task::Timer)
    }

    fn write_unit(&self, task: Task) -> anyhow::Result<()> {
        let job = Job {
            task,
            program: self.link(),
            env: environment(),
            log: self.log(task),
        };
        let name = self.name(task);
        let files = self.scheduler.files(task, &name);
        for (file, content) in files.iter().zip(self.scheduler.contents(&name, &job)) {
            if let Some(dir) = file.parent() {
                fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
            }
            fs::write(file, content).with_context(|| format!("write {}", file.display()))?;
        }
        Ok(())
    }

    fn remove(&self) -> anyhow::Result<()> {
        for task in Task::ALL {
            self.remove_unit(task)?;
        }
        match fs::remove_dir_all(&self.dir) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(error).with_context(|| format!("remove {}", self.dir.display()));
            }
            _ => {}
        }
        self.scheduler.forget()
    }

    fn remove_unit(&self, task: Task) -> anyhow::Result<()> {
        let files = self.scheduler.files(task, &self.name(task));
        files.iter().try_for_each(|file| remove_if_there(file))
    }

    fn is_installed(&self, task: Task) -> bool {
        self.unit(task).exists()
    }

    pub fn status(&self) -> TimerStatus {
        let installed = self.is_installed(Task::Timer);
        let last_run = self.last_run();
        TimerStatus {
            scheduler: self.scheduler.label(),
            installed,
            problem: installed.then(|| self.problem(last_run.as_ref())).flatten(),
            last_run,
            program: fs::read_link(self.link()).ok(),
            unit: self.unit(Task::Timer),
            log: self.where_the_log_is(Task::Timer),
            live_connection: self.connection_status(),
        }
    }

    /// `None` if there is none and there need not be one.
    pub fn connection_status(&self) -> Option<ConnectionStatus> {
        let installed = self.is_installed(Task::Connection);
        if !installed && !hub::is_connected(&self.database) {
            return None;
        }
        let running = live_connection::runs(&self.database);
        let problem = installed.then(|| {
            // It may have been installed long after the timer.
            let ages = [self.link(), self.unit(Task::Connection)];
            let silence = ages.iter().filter_map(|file| age(file)).min();
            let silence = silence.filter(|_| !running);
            self.problem_with(Task::Connection).or_else(|| {
                silence.filter(|silence| *silence > MAX_SILENCE)?;
                Some(format!("it does not run; its log says why, or {AGAIN}"))
            })
        });
        Some(ConnectionStatus {
            installed,
            problem: problem.flatten(),
            running,
            unit: self.unit(Task::Connection),
            log: self.where_the_log_is(Task::Connection),
            live: live_connection::status_at(&self.database),
        })
    }

    fn where_the_log_is(&self, task: Task) -> String {
        match self.scheduler {
            Scheduler::Launchd => self.log(task).display().to_string(),
            Scheduler::Systemd => format!("journalctl --user -u {}", self.name(task)),
        }
    }

    /// What keeps the scheduler from running a task.
    fn problem_with(&self, task: Task) -> Option<String> {
        let link = self.link();
        if !link.exists() {
            let build = fs::read_link(&link).unwrap_or(link);
            return Some(format!(
                "the build it runs is gone ({}); {AGAIN}",
                build.display()
            ));
        }
        if !self.scheduler.is_loaded(task, &self.name(task)) {
            let scheduler = self.scheduler.label();
            return Some(format!("{scheduler} has not loaded it; {AGAIN}"));
        }
        None
    }

    fn problem(&self, last_run: Option<&LastRun>) -> Option<String> {
        if let Some(problem) = self.problem_with(Task::Timer) {
            return Some(problem);
        }
        let ran = last_run.and_then(LastRun::age);
        // The link is as old as the installation or the last update.
        let silence = age(&self.link()).into_iter().chain(ran).min();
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
        read_last_run(&self.dir)
    }

    /// Remember a run for `status`, unless the timer is not installed (any more).
    pub fn record(&self, run: &LastRun) -> anyhow::Result<()> {
        if !self.dir.exists() {
            return Ok(());
        }
        let path = self.dir.join(LAST_RUN);
        // A reader never finds half a file.
        let new = path.with_extension("new");
        fs::write(&new, serde_json::to_string(run)?)?;
        fs::rename(&new, &path)?;
        Ok(())
    }

    /// Start a new log file when an old one is full. This run still writes to
    /// the old one, which it has inherited.
    pub fn rotate_logs(&self) {
        let log = self.log(Task::Timer);
        if size(&log) > MAX_LOG_BYTES {
            let _ = fs::rename(&log, log.with_extension("old.log"));
        }
        // The Live Connection would go on with the old one for as long as it runs. It
        // appends, so it can have the same file, only empty.
        let log = self.log(Task::Connection);
        if size(&log) > MAX_LOG_BYTES && fs::copy(&log, log.with_extension("old.log")).is_ok() {
            let _ = File::options().write(true).truncate(true).open(&log);
        }
    }

    /// 0 if the output goes elsewhere.
    pub fn log_size(&self) -> u64 {
        size(&self.log(Task::Timer))
    }

    /// The build that the scheduler has started this process with. `None` if somebody else
    /// has started it, who will not start another one.
    pub fn linked_build(&self) -> Option<LinkedBuild> {
        let link = self.link();
        let started_by = std::env::args_os().next()?;
        if link != Path::new(&started_by) {
            return None;
        }
        let build = std::env::current_exe().and_then(|exe| FileId::of(&exe));
        Some(LinkedBuild {
            link,
            build: build.ok()?,
        })
    }

    fn unit(&self, task: Task) -> PathBuf {
        let files = self.scheduler.files(task, &self.name(task));
        files.into_iter().next().unwrap_or_default()
    }

    /// `scripts/refresh-cli-link.sh` knows this path as well.
    fn link(&self) -> PathBuf {
        self.dir.join("herdr-scrum")
    }

    fn log(&self, task: Task) -> PathBuf {
        self.dir.join(match task {
            Task::Timer => "output.log",
            Task::Connection => "hub.log",
        })
    }
}

/// How long ago a file or a link was written.
fn age(file: &Path) -> Option<SignedDuration> {
    let changed = fs::symlink_metadata(file).ok()?.modified().ok()?;
    let changed = Timestamp::try_from(changed).ok()?;
    Some(Timestamp::now().duration_since(changed))
}

fn size(file: &Path) -> u64 {
    fs::metadata(file).map_or(0, |file| file.len())
}

/// A build that was started by the link in the state directory.
#[derive(Debug)]
pub struct LinkedBuild {
    link: PathBuf,
    build: FileId,
}

impl LinkedBuild {
    /// Whether the link leads to another build by now, or to a new one in the same place.
    /// Not if it is gone: then nobody would go on.
    pub fn is_replaced(&self) -> bool {
        FileId::of(&self.link).is_ok_and(|now| now != self.build)
    }
}

/// What tells a file from another one that has taken its place.
#[derive(Debug, PartialEq, Eq)]
struct FileId {
    device: u64,
    inode: u64,
    changed: (i64, i64),
}

impl FileId {
    /// Follows a link.
    fn of(path: &Path) -> io::Result<Self> {
        let file = fs::metadata(path)?;
        Ok(Self {
            device: file.dev(),
            inode: file.ino(),
            changed: (file.mtime(), file.mtime_nsec()),
        })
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
    use std::io::Write;
    use std::thread;

    use super::*;

    fn timer(dir: &Path) -> BackgroundTimer {
        BackgroundTimer {
            scheduler: Scheduler::of_this_system(),
            suffix: ".test".to_string(),
            database: dir.join("scrum.db"),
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
    fn a_timer_works_if_its_last_run_is_recent() {
        let temp = tempfile::tempdir().expect("tempdir");
        let timer = timer(temp.path());
        let store = Store::open(&timer.database).expect("store");
        assert!(!has_run_lately(&store), "it is not installed");

        fs::create_dir(&timer.dir).expect("dir");
        let mut run = LastRun::now(RunResult::Ok, None);
        timer.record(&run).expect("record");
        assert!(has_run_lately(&store));

        let silent = MAX_SILENCE + SignedDuration::from_secs(1);
        run.at = (Timestamp::now() - silent).to_string();
        timer.record(&run).expect("record");
        assert!(!has_run_lately(&store));
    }

    #[test]
    fn a_full_log_is_replaced() {
        let temp = tempfile::tempdir().expect("tempdir");
        let timer = timer(temp.path());
        timer.rotate_logs();
        fs::create_dir(&timer.dir).expect("dir");
        let logs = Task::ALL.map(|task| timer.log(task));
        for log in &logs {
            fs::write(log, "short").expect("log");
        }
        timer.rotate_logs();
        assert_eq!(logs.each_ref().map(|log| size(log)), [5, 5]);

        // As the Live Connection has it open all the time.
        let mut open = File::options().append(true).open(&logs[1]).expect("open");
        let full = "x".repeat(MAX_LOG_BYTES as usize + 1);
        for log in &logs {
            fs::write(log, &full).expect("log");
        }
        timer.rotate_logs();
        assert_eq!(timer.log_size(), 0);
        for old in ["output.old.log", "hub.old.log"] {
            assert_eq!(size(&timer.dir.join(old)), MAX_LOG_BYTES + 1, "{old}");
        }
        open.write_all(b"more").expect("write");
        assert_eq!(fs::read(&logs[1]).expect("read"), b"more");
    }

    #[test]
    fn a_build_is_replaced_once_the_link_leads_to_another_file() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = |name: &str| temp.path().join(name);
        let point_to = |build: &str| {
            let _ = fs::remove_file(path("link"));
            symlink(path(build), path("link")).expect("link");
        };
        for build in ["old", "new"] {
            fs::write(path(build), build).expect("write");
        }
        point_to("old");
        let running = LinkedBuild {
            build: FileId::of(&path("old")).expect("the build"),
            link: path("link"),
        };
        assert!(!running.is_replaced());
        point_to("new");
        assert!(running.is_replaced());
        point_to("old");
        assert!(!running.is_replaced());
        // As `cargo build` does in a linked checkout.
        fs::rename(path("new"), path("old")).expect("build again");
        assert!(running.is_replaced());
        fs::remove_file(path("link")).expect("uninstall");
        assert!(!running.is_replaced());

        assert!(timer(temp.path()).linked_build().is_none(), "by the tests");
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
