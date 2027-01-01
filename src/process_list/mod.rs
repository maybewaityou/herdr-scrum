//! The processes of the user on this computer, and what the system tells about each.
//!
//! This only looks and sends signals. Who has started a process, and whether it may be ended, is
//! up to [`leftovers`](crate::service::leftovers).

use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use rustix::process::{Pid, Signal, getpid, kill_process};
use serde::{Deserialize, Serialize};

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod system;
#[cfg(not(target_os = "macos"))]
#[path = "linux.rs"]
mod system;

/// The process that the system starts first. It takes in those whose parent has ended.
const FIRST: u32 = 1;

/// One process, for as long as it runs. The number alone does not say which one that is: once
/// the process has ended, the system gives it to another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProcessId {
    pub pid: u32,
    /// When it began, in a unit of the system.
    pub began: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub id: ProcessId,
    pub began_at: Timestamp,
    pub parent: u32,
    /// The first process of its session, which may have ended.
    pub session: u32,
    pub has_terminal: bool,
    /// Whether it had one that is gone by now. Linux does not tell.
    pub had_terminal: bool,
    /// What the system calls it, which may be cut off.
    pub name: String,
}

impl Process {
    pub fn pid(&self) -> u32 {
        self.id.pid
    }

    pub fn leads_its_session(&self) -> bool {
        self.session == self.id.pid
    }
}

/// How a process was started.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Launch {
    pub program: PathBuf,
    pub arguments: Vec<String>,
    /// `None` if the system keeps it to itself, as macOS does for its own programs.
    pub environment: Option<Vec<String>>,
}

impl Launch {
    pub fn variable(&self, name: &str) -> Option<&str> {
        let mut all = self.environment.iter().flatten();
        all.find_map(|it| it.strip_prefix(name)?.strip_prefix('='))
    }

    /// What a human knows the program by.
    pub fn name(&self) -> Option<String> {
        // Some write what they are at in here.
        let called = self.arguments.first();
        let called = called.filter(|it| !it.contains(char::is_whitespace));
        let name = match called {
            Some(called) => Path::new(called.trim_start_matches('-')).file_name(),
            None => self.program.file_name(),
        };
        let name = name?.to_string_lossy();
        let printable = name.chars().filter(|char| !char.is_control());
        Some(printable.collect::<String>()).filter(|name| !name.is_empty())
    }
}

/// The processes of this user. One that has ended is not among them, even if nobody has asked
/// yet how it has.
pub fn list() -> Vec<Process> {
    system::pids().into_iter().filter_map(read).collect()
}

/// `None` if it has ended or belongs to another user.
pub fn read(pid: u32) -> Option<Process> {
    system::read(pid)
}

pub fn launch(pid: u32) -> Option<Launch> {
    system::launch(pid)
}

/// Where it works, also if that has been removed.
pub fn directory(pid: u32) -> Option<PathBuf> {
    system::directory(pid)
}

pub fn is_running(id: ProcessId) -> bool {
    read(id.pid).is_some_and(|process| process.id == id)
}

/// Send a signal, but only to the process that is meant. Returns whether that is still there.
pub fn signal(id: ProcessId, signal: Signal) -> bool {
    let pid = i32::try_from(id.pid).ok().and_then(Pid::from_raw);
    match pid {
        // Right before the signal: somebody else may have got its number.
        Some(pid) if id.pid > FIRST && is_running(id) => kill_process(pid, signal).is_ok(),
        _ => false,
    }
}

/// Whether its parent has ended, among `all` processes of the user.
///
/// On Linux, not only the first process takes in those that are left, but also that of the user,
/// or one of a container. Such a one has another session than what it has taken in: a process
/// gets that of its parent, unless it begins one of its own.
pub fn is_orphan(process: &Process, all: &[Process]) -> bool {
    // Root sees that one as well. It never had a parent, and all others come from it.
    if process.pid() <= FIRST {
        return false;
    }
    let parent = all.iter().find(|it| it.pid() == process.parent);
    process.parent <= FIRST
        || parent.is_none_or(|parent| {
            let is_new_session = process.leads_its_session();
            ["systemd", "init"].contains(&parent.name.as_str())
                || (!is_new_session && process.session != parent.session)
        })
}

/// A process, its parent, the parent of that, and so on.
pub fn with_ancestors(pid: u32, all: &[Process]) -> HashSet<u32> {
    let mut line = HashSet::new();
    let mut next = Some(pid);
    while let Some(pid) = next.filter(|pid| *pid > FIRST && line.insert(*pid)) {
        let process = all.iter().find(|it| it.pid() == pid);
        next = process.map(|process| process.parent);
    }
    line
}

/// These processes, all that they have started, and so on.
pub fn with_descendants(pids: HashSet<u32>, all: &[Process]) -> HashSet<u32> {
    let mut found = pids;
    loop {
        let before = found.len();
        let children = all.iter().filter(|it| found.contains(&it.parent));
        let children: Vec<u32> = children.map(Process::pid).collect();
        found.extend(children);
        if found.len() == before {
            return found;
        }
    }
}

pub fn own_pid() -> u32 {
    getpid().as_raw_nonzero().get().unsigned_abs()
}

/// The text up to each zero byte.
fn texts(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split(|byte| *byte == 0)
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn path(bytes: &[u8]) -> PathBuf {
    PathBuf::from(OsStr::from_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use std::process::{Child, Command, Stdio};
    use std::time::Duration;

    use jiff::SignedDuration;

    use super::*;

    /// A program of the system that uses no processor time, for the length of a test.
    struct Sleep(Child);

    impl Sleep {
        fn start(dir: &Path) -> Self {
            let mut command = Command::new("sleep");
            command.arg("60").current_dir(dir);
            command.env("HERDR_PANE_ID", "w1:p9").stdin(Stdio::null());
            Self(crate::process::spawn(&mut command).expect("sleep"))
        }

        /// The process once it is `sleep`, which it may not be right after it was started.
        fn process(&self) -> Process {
            let deadline = Timestamp::now() + SignedDuration::from_secs(10);
            loop {
                match read(self.0.id()) {
                    Some(process) if process.name == "sleep" => return process,
                    found => {
                        assert!(Timestamp::now() < deadline, "{found:?}");
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
            }
        }
    }

    impl Drop for Sleep {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn the_system_tells_who_has_started_a_process_when_and_where() {
        let dir = tempfile::tempdir().expect("dir");
        let real = dir.path().canonicalize().expect("real path");
        let before = Timestamp::now();
        let sleep = Sleep::start(dir.path());
        let process = sleep.process();
        assert_eq!(process.parent, own_pid());
        assert_eq!(process.session, read(own_pid()).expect("this one").session);
        assert_eq!(process.name, "sleep");
        let late = process.began_at.duration_since(before).abs();
        assert!(late < SignedDuration::from_secs(5), "{process:?}");
        assert!(list().contains(&process));
        assert!(with_ancestors(process.pid(), &list()).contains(&own_pid()));
        assert!(with_descendants([own_pid()].into(), &list()).contains(&process.pid()));

        // It may still be on its way to being that program.
        let deadline = Timestamp::now() + SignedDuration::from_secs(10);
        let launch = loop {
            let launch = launch(process.pid()).expect("how it was started");
            if launch.name().as_deref() == Some("sleep") {
                break launch;
            }
            assert!(Timestamp::now() < deadline, "{launch:?}");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(launch.arguments, ["sleep", "60"]);
        let told = launch.environment.is_some();
        assert_eq!(launch.variable("HERDR_PANE_ID"), told.then_some("w1:p9"));
        assert_eq!(
            told,
            !launch.program.starts_with("/bin") || cfg!(target_os = "linux")
        );
        assert_eq!(directory(process.pid()), Some(real.clone()));
        drop(dir);
        assert_eq!(directory(process.pid()), Some(real), "it was removed");
    }

    #[test]
    fn the_environment_of_this_process_can_be_read() {
        let own = launch(own_pid()).expect("this one");
        let path = std::env::var("PATH").expect("PATH");
        assert_eq!(own.variable("PATH"), Some(path.as_str()));
        assert_eq!(own.variable("PAT"), None);
    }

    #[test]
    fn a_signal_only_goes_to_the_process_that_is_meant() {
        let mut sleep = Sleep::start(Path::new("/"));
        let id = sleep.process().id;
        let earlier = ProcessId {
            began: id.began - 1,
            ..id
        };
        assert!(
            !signal(earlier, Signal::KILL),
            "that has had the number before"
        );
        assert!(is_running(id) && !is_running(earlier));
        assert!(signal(id, Signal::KILL));
        // Nobody has asked yet how it has ended, so the system still has its number.
        let deadline = Timestamp::now() + SignedDuration::from_secs(10);
        while is_running(id) {
            assert!(Timestamp::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!signal(id, Signal::KILL));
        assert!(!list().iter().any(|it| it.id == id));
        sleep.0.wait().expect("it has ended");
    }

    #[test]
    fn a_process_that_was_taken_in_has_another_session_than_its_parent() {
        let process = |pid, parent, session, name: &str| Process {
            id: ProcessId { pid, began: 0 },
            began_at: Timestamp::UNIX_EPOCH,
            parent,
            session,
            has_terminal: false,
            had_terminal: false,
            name: name.to_string(),
        };
        let all = [
            process(1, 0, 1, "init"),
            process(5, 1, 5, "systemd"),
            process(6, 9999, 6, "of another user"),
            process(10, 6, 10, "claude"),
            process(20, 10, 10, "in its session"),
            process(21, 10, 21, "in one of its own"),
            process(30, 1, 30, "server"),
            process(31, 5, 31, "server"),
            process(32, 10, 29, "yes"),
        ];
        let orphans = all.iter().filter(|it| is_orphan(it, &all));
        let orphans: Vec<u32> = orphans.map(Process::pid).collect();
        assert_eq!(orphans, [5, 6, 30, 31, 32]);
    }

    #[test]
    fn a_program_is_called_what_a_human_knows_it_by() {
        let name = |program: &str, called: &str| {
            let launch = Launch {
                program: program.into(),
                arguments: vec![called.to_string()],
                environment: None,
            };
            launch.name().expect("a name")
        };
        assert_eq!(name("/opt/claude/versions/2.1.358", "claude"), "claude");
        assert_eq!(name("/bin/zsh", "-zsh"), "zsh");
        assert_eq!(name("/usr/bin/yes", "/usr/bin/yes"), "yes");
        assert_eq!(
            name("/opt/bin/postgres", "postgres: writer process"),
            "postgres"
        );
        assert_eq!(name("/bin/x", "a\u{1b}b"), "ab");
    }
}
