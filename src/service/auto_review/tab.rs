//! Running a command of herdr-scrum in a Herdr tab.
//!
//! What takes long goes into a tab: nobody has to wait for it, the user can
//! watch it, and the sandbox of the agent that caused it does not apply there.

use std::fs::{self, File, TryLockError};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context;
use jiff::Timestamp;
use tempfile::NamedTempFile;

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
    args: &[&str],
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
fn command(slug: &str, args: &[&str]) -> String {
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
    let args: Vec<String> = args.iter().map(|arg| argument(arg)).collect();
    command.push_str(&format!(
        "{} --board {} {}",
        own_command(),
        argument(slug),
        args.join(" ")
    ));
    command
}

/// An argument of the command as the shell has to see it: quoted where it would
/// split it or give it another meaning, such as an item key that an older
/// database still has.
fn argument(text: &str) -> String {
    if !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        text.to_string()
    } else {
        shell_quote(text)
    }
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

/// What came of an attempt to lock a file.
#[derive(Debug)]
enum Tried {
    Held(Alive),
    Taken,
    /// The file at the path is not the one that was looked for: the process that had it before
    /// has removed it since, or another one has just made it. So a lock on it would keep nobody
    /// away, and it is time to look again.
    Gone,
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
        loop {
            let tried = match File::options().write(true).open(&path) {
                Ok(file) => Self::lock(&path, file)?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => Self::create(&path)?,
                Err(error) => return Err(error),
            };
            match tried {
                Tried::Held(alive) => return Ok(Some(alive)),
                Tried::Taken => return Ok(None),
                Tried::Gone => {}
            }
        }
    }

    /// Make the file, which is locked before anybody can find it: to others, one without a lock
    /// is from a process that was killed.
    fn create(path: &Path) -> io::Result<Tried> {
        let dir = path.parent().unwrap_or(Path::new("."));
        let new = NamedTempFile::with_prefix_in("lock-", dir)?;
        new.as_file().lock()?;
        match new.persist_noclobber(path) {
            Ok(file) => {
                let lock = Some((path.to_path_buf(), file));
                Ok(Tried::Held(Self { lock }))
            }
            // Another process was faster.
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(Tried::Gone),
            Err(error) => Err(error.error),
        }
    }

    fn lock(path: &Path, file: File) -> io::Result<Tried> {
        match file.try_lock() {
            Ok(()) if !is_at(&file, path)? => Ok(Tried::Gone),
            Ok(()) => {
                let lock = Some((path.to_path_buf(), file));
                Ok(Tried::Held(Self { lock }))
            }
            Err(TryLockError::WouldBlock) => Ok(Tried::Taken),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    /// The locked file, for another process that may go on when this one is killed. As long as
    /// it has the file open, the lock stays.
    pub(in crate::service) fn file(&self) -> io::Result<Option<File>> {
        let file = self.lock.as_ref().map(|(_, file)| file.try_clone());
        file.transpose()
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
        let Some(path) = Self::path(store, name) else {
            return false;
        };
        // A process that ends by itself removes the file, maybe since it was opened here.
        File::open(&path)
            .is_ok_and(|file| file.try_lock().is_ok() && is_at(&file, &path).unwrap_or_default())
    }

    /// Remove what a killed process leaves behind.
    pub(in crate::service) fn forget(store: &Store, name: &str) {
        if let Some(path) = Self::path(store, name) {
            let _ = fs::remove_file(path);
        }
    }
}

/// Whether `path` still leads to `file`.
fn is_at(file: &File, path: &Path) -> io::Result<bool> {
    let ours = file.metadata()?;
    match fs::metadata(path) {
        Ok(there) => Ok((there.dev(), there.ino()) == (ours.dev(), ours.ino())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

impl Drop for Alive {
    fn drop(&mut self) {
        if let Some((path, _)) = &self.lock {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn an_old_item_key_is_quoted_in_the_command() {
        let check = command("demo", &["item", "check", "S-1; touch x", "--round", "3"]);
        assert!(
            check.ends_with(" --board demo item check 'S-1; touch x' --round 3"),
            "{check}"
        );
        let review = command("bad slug", &["item", "review", "continue", "S-2'x"]);
        assert!(
            review.ends_with(" --board 'bad slug' item review continue 'S-2'\\''x'"),
            "{review}"
        );
        assert_eq!(argument("S-1"), "S-1");
        assert_eq!(argument(""), "''");
    }

    /// Whoever ends removes the file, and others may have just opened it.
    #[test]
    fn the_lock_of_a_file_that_was_removed_meanwhile_does_not_count() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("lock");
        let open = || File::create(&path).expect("create");
        let opened = open();
        fs::remove_file(&path).expect("remove");
        let tried = Alive::lock(&path, opened.try_clone().expect("clone"));
        assert!(matches!(tried, Ok(Tried::Gone)), "{tried:?}");
        let held = Alive::lock(&path, open());
        assert!(matches!(held, Ok(Tried::Held(_))), "{held:?}");
        let tried = Alive::lock(&path, opened);
        assert!(matches!(tried, Ok(Tried::Gone)), "{tried:?}");
        let tried = Alive::lock(&path, open());
        assert!(matches!(tried, Ok(Tried::Taken)), "{tried:?}");
    }

    /// Another process that has the file open goes on with what the killed one has begun.
    #[test]
    fn the_lock_stays_with_whoever_still_has_the_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Store::open(&dir.path().join("scrum.db")).expect("store");
        let mut killed = Alive::hold(&store, "work").expect("lock").expect("free");
        let other = killed.file().expect("clone").expect("a file");
        // A killed process does not remove it.
        drop(killed.lock.take());
        assert!(Alive::is_held(&store, "work"));
        assert!(Alive::hold(&store, "work").expect("lock").is_none());
        drop(other);
        // A process that another test starts just now has the file for a moment as well.
        let next = Alive::hold_in_turn(&store, "work").expect("lock");
        assert!(next.is_some());
    }

    /// Others look for killed processes at any moment, also while one begins or ends.
    #[test]
    fn whoever_begins_or_ends_is_not_taken_for_one_that_was_killed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Store::open(&dir.path().join("scrum.db")).expect("store");
        let is_over = AtomicBool::new(false);
        let killed = thread::scope(|scope| {
            let looks = scope.spawn(|| {
                let store = Store::open(&dir.path().join("scrum.db")).expect("store");
                let mut killed = 0;
                while !is_over.load(Ordering::Relaxed) {
                    killed += u32::from(Alive::was_killed(&store, "work"));
                }
                killed
            });
            for _ in 0..2000 {
                drop(Alive::hold(&store, "work").expect("lock"));
            }
            is_over.store(true, Ordering::Relaxed);
            looks.join().expect("no panic")
        });
        assert_eq!(killed, 0);
    }
}
