//! Running a command of herdr-scrum in a Herdr tab.
//!
//! What takes long goes into a tab: nobody has to wait for it, the user can
//! watch it, and the sandbox of the agent that caused it does not apply there.

use std::fs::{self, File, TryLockError};
use std::io;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context;
use jiff::Timestamp;

use crate::config;
use crate::domain::Board;
use crate::herdr::Herdr;
use crate::service::finalize::{own_command, shell_quote};
use crate::service::start::{StartTarget, close_start_target};
use crate::store::Store;

/// How long the shell of a new tab may take until it runs its command. Without a
/// limit, a tab that somebody closed at once would leave its item waiting.
const START_GRACE_SECS: i64 = 120;

/// How long a process that has done its step may take until it is gone.
const HAND_OVER: Duration = Duration::from_secs(10);

/// Have the shell of a new tab run herdr-scrum with `args`.
pub(in crate::service) fn run(
    herdr: &Herdr,
    board: &Board,
    target: &StartTarget,
    args: &str,
) -> anyhow::Result<()> {
    if let Err(error) = herdr.pane_run(&target.pane_id, &command(&board.slug, args)) {
        close_start_target(herdr, target);
        return Err(error).context("run the command in its tab");
    }
    Ok(())
}

/// What the shell of the tab is told to run.
///
/// Herdr types it. If a startup file of the shell asks something at that moment,
/// it takes the first character, and a command without that one could be any
/// other: hence the space.
fn command(slug: &str, args: &str) -> String {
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
    command.push_str(&format!("{} --board {slug} {args}", own_command()));
    command
}

/// Whether a tab opened at that time should have run its command by now.
pub(in crate::service) fn is_overdue(opened_at: Option<&str>) -> bool {
    match opened_at.map(str::parse::<Timestamp>) {
        Some(Ok(opened)) => Timestamp::now().duration_since(opened).as_secs() >= START_GRACE_SECS,
        _ => true,
    }
}

/// Shows that the process doing `name` exists: the system releases the lock with
/// the process, however that ends.
#[derive(Debug)]
pub struct Alive {
    /// An in-memory database has no other process that would look.
    lock: Option<(PathBuf, File)>,
}

impl Alive {
    fn path(store: &Store, name: &str) -> Option<PathBuf> {
        Some(store.path()?.with_extension(format!("{name}.lock")))
    }

    /// `None` when another process does it.
    pub(in crate::service) fn hold(store: &Store, name: &str) -> io::Result<Option<Self>> {
        let Some(path) = Self::path(store, name) else {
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

    /// The same, but let a process that is about to end do so.
    pub(in crate::service) fn hold_in_turn(store: &Store, name: &str) -> io::Result<Option<Self>> {
        let deadline = Instant::now() + HAND_OVER;
        loop {
            let alive = Self::hold(store, name)?;
            if alive.is_some() || Instant::now() >= deadline {
                return Ok(alive);
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    pub(in crate::service) fn is_held(store: &Store, name: &str) -> bool {
        let Some(path) = Self::path(store, name) else {
            return true;
        };
        match File::open(path) {
            Ok(file) => file.try_lock().is_err(),
            Err(error) => error.kind() != io::ErrorKind::NotFound,
        }
    }

    /// Whether a process that did `name` was killed.
    pub(in crate::service) fn was_killed(store: &Store, name: &str) -> bool {
        // The file is removed when a process ends by itself.
        Self::path(store, name).is_some_and(|path| path.exists()) && !Self::is_held(store, name)
    }

    /// Remove what a killed process leaves behind.
    pub(in crate::service) fn forget(store: &Store, name: &str) {
        if let Some(path) = Self::path(store, name) {
            let _ = fs::remove_file(path);
        }
    }
}

impl Drop for Alive {
    fn drop(&mut self) {
        if let Some((path, _)) = &self.lock {
            let _ = fs::remove_file(path);
        }
    }
}
