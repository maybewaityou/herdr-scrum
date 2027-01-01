//! The lock files of the branch that is to follow, and how the next attempt finds those whose Git
//! was killed.
//!
//! Git removes them by itself when its parent is gone. If both were killed, or the computer went
//! off, they stay, and nobody can commit any more. So a [`LockRecord`] is on the disk before Git
//! makes the first one.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context;

use crate::service::held_branch::limit;

/// The first entry. Whoever changes what follows after it has to change the number.
const FORMAT: &[u8] = b"herdr-scrum follow-locks 1";

/// How often to look whether something is still there.
const POLL: Duration = Duration::from_millis(50);

/// Within this number of seconds, an attempt has got its locks or has given up: the limits of
/// [`crate::service::held_branch`] are shorter.
const LOCKED_WITHIN: i64 = 120;

/// A date as the disk has it: seconds, and nanoseconds.
pub(super) type Date = (i64, i64);

/// A file with which Git has locked the branch for an attempt. It is told from one that is there
/// later by where it is on the disk, its size and its two dates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LockFile {
    pub path: PathBuf,
    identity: String,
}

impl LockFile {
    /// `None` if there is none at `path`.
    pub fn at(path: PathBuf) -> Option<Self> {
        let identity = identity_of(&path)?;
        Some(Self { path, identity })
    }

    pub fn is_there(&self) -> bool {
        identity_of(&self.path).as_ref() == Some(&self.identity)
    }

    pub fn entry(&self) -> Vec<u8> {
        let path = self.path.as_os_str().as_bytes();
        [self.identity.as_bytes(), b" ", path].concat()
    }

    pub fn from_entry(entry: &[u8]) -> Option<Self> {
        let end = entry.iter().position(|byte| *byte == b' ')?;
        Some(Self {
            path: OsStr::from_bytes(&entry[end + 1..]).into(),
            identity: String::from_utf8(entry[..end].to_vec()).ok()?,
        })
    }
}

/// Without the number of the disk, which can be another one after the computer was off.
fn identity_of(path: &Path) -> Option<String> {
    let found = path.symlink_metadata().ok()?;
    let numbers = [
        found.mtime(),
        found.mtime_nsec(),
        found.ctime(),
        found.ctime_nsec(),
    ];
    let numbers = numbers.map(|number| number.to_string()).join(":");
    Some(format!("{}:{}:{numbers}", found.ino(), found.size()))
}

/// Remove those that are still there. The Git that has them ends by itself when its parent is
/// gone, and removes them. If they stay, it was killed as well, or the computer went off.
pub(super) fn unlock(locks: &[LockFile]) -> anyhow::Result<()> {
    let deadline = Instant::now() + limit();
    while locks.iter().any(LockFile::is_there) {
        if Instant::now() < deadline {
            thread::sleep(POLL);
            continue;
        }
        for lock in locks.iter().filter(|lock| lock.is_there()) {
            let removed = fs::remove_file(&lock.path);
            removed.with_context(|| format!("remove {}", lock.path.display()))?;
        }
    }
    Ok(())
}

/// Write a file so that it is there, with all of its `content`, also if the computer goes off once
/// this returns. `before` sees it before it gets its name.
pub(super) fn write_durably<T>(
    path: &Path,
    content: &[u8],
    before: impl FnOnce(File) -> io::Result<T>,
) -> anyhow::Result<T> {
    let new = path.with_extension("new");
    let write = || -> io::Result<T> {
        let mut file = File::create(&new)?;
        file.write_all(content)?;
        file.sync_all()?;
        before(file)
    };
    let written = write().inspect_err(|_| {
        // The disk may be full.
        let _ = fs::remove_file(&new);
    });
    let written = written.with_context(|| format!("write {}", new.display()))?;
    fs::rename(&new, path).with_context(|| format!("write {}", path.display()))?;
    // Some disks do not have that for a directory.
    let directory = path.parent().unwrap_or(path);
    let _ = File::open(directory).and_then(|directory| directory.sync_all());
    Ok(written)
}

/// Where Git locks a branch that it is to move.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct LockPaths {
    /// The lock of the branch, in which Git writes the new commit.
    pub branch: PathBuf,
    /// That of the `HEAD` which is on the branch, if there is a checkout. Git gets it after the
    /// one of the branch, and it stays empty.
    pub head: Option<PathBuf>,
    /// Those of a repository that keeps its branches in the other format, reftable.
    pub tables: Vec<PathBuf>,
}

impl LockPaths {
    /// The locks that are there now, whoever has them.
    pub fn locks(&self) -> Vec<LockFile> {
        let paths = [&self.branch].into_iter().chain(&self.head);
        let paths = paths.chain(&self.tables);
        paths.cloned().filter_map(LockFile::at).collect()
    }

    /// Those of them that Git has made to move the branch to the commit `new`, if it had begun
    /// with that at `since`. Other processes have such files as well, for moments. One that is to
    /// move the branch somewhere else has another commit in its lock.
    fn locks_for(&self, new: &str, since: Date) -> Vec<LockFile> {
        let is_from_then = |path: &PathBuf| {
            let found = path.symlink_metadata();
            let until = (since.0 + LOCKED_WITHIN, since.1);
            found.is_ok_and(|it| (since..=until).contains(&(it.ctime(), it.ctime_nsec())))
        };
        let has_commit = |path: &PathBuf| {
            let content = fs::read(path).unwrap_or_default();
            // Git was killed before it had written it.
            content.is_empty() || content.trim_ascii_end() == new.as_bytes()
        };
        let mut paths: Vec<&PathBuf> = self.tables.iter().filter(|it| is_from_then(it)).collect();
        if is_from_then(&self.branch) && has_commit(&self.branch) {
            paths.push(&self.branch);
            paths.extend(self.head.iter().filter(|it| is_from_then(it)));
        }
        paths
            .into_iter()
            .cloned()
            .filter_map(LockFile::at)
            .collect()
    }
}

/// A file that says where Git is about to lock the branch, and then which locks it has got.
/// There is one for a repository: nobody else is at it, see [`super::take_turn`].
///
/// It is removed when this is dropped, unless some of the locks are still there.
#[derive(Debug)]
pub(super) struct LockRecord {
    path: PathBuf,
    note: Note,
}

/// What a [`LockRecord`] says.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Note {
    /// The commit that the branch is to get.
    new: String,
    /// From before the locks were made.
    since: Date,
    paths: LockPaths,
    /// The locks that Git has confirmed. `None` if it was killed before that, or before it was
    /// written here.
    held: Option<Vec<LockFile>>,
}

fn record_in(common: &Path) -> PathBuf {
    common.join("scrum-follow-locks")
}

impl LockRecord {
    /// `common` is the directory that Git keeps for the repository. Once this returns, the next
    /// attempt knows about the locks also if the computer goes off.
    pub fn begin(common: &Path, paths: LockPaths, new: &str) -> anyhow::Result<Self> {
        let path = record_in(common);
        // The date of the locks is from the disk, and so this one has to be as well.
        let begun = path.with_extension("new");
        let since = File::create(&begun).and_then(|file| file.metadata());
        let since = since.with_context(|| format!("write {}", begun.display()))?;
        let note = Note {
            new: new.to_string(),
            since: (since.mtime(), since.mtime_nsec()),
            paths,
            held: None,
        };
        write_durably(&path, &note.content(), |_| Ok(()))?;
        Ok(Self { path, note })
    }

    /// Git has confirmed these. Without this, the next attempt can still tell them from others,
    /// but not as certainly, so it makes no difference if it cannot be written.
    ///
    /// If the one that moves the branch is not among them, these are not all: then the next
    /// attempt had better look for itself.
    pub fn note_held(&mut self, locks: &[LockFile]) {
        let LockPaths { branch, tables, .. } = &self.note.paths;
        if !locks
            .iter()
            .any(|it| it.path == *branch || tables.contains(&it.path))
        {
            return;
        }
        self.note.held = Some(locks.to_vec());
        let added = File::options().append(true).open(&self.path);
        let _ = added.and_then(|mut file| file.write_all(&held(locks)));
    }
}

impl Drop for LockRecord {
    fn drop(&mut self) {
        // Somebody had to kill Git. The next attempt cares for them.
        if !thread::panicking() && self.note.locks().is_empty() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Remove the locks of an attempt that was interrupted, or whose Git had to be killed. Those of
/// other processes stay, as far as anybody can tell: one that looks the same is waited for, and
/// Git has such a lock for a moment only.
pub(super) fn remove_left_locks(common: &Path) -> anyhow::Result<()> {
    let path = record_in(common);
    let Ok(content) = fs::read(&path) else {
        return Ok(());
    };
    // It is complete before there is any lock.
    if let Some(note) = Note::parse(&content) {
        unlock(&note.locks())?;
    }
    let _ = fs::remove_file(&path);
    Ok(())
}

const BRANCH: &[u8] = b"branch ";
const HEAD: &[u8] = b"head ";
const TABLES: &[u8] = b"tables ";
const END: &[u8] = b"end";

/// What is added to a [`Note`] once Git has the locks.
fn held(locks: &[LockFile]) -> Vec<u8> {
    let mut entries = vec![format!("held {}", locks.len()).into_bytes()];
    entries.extend(locks.iter().map(LockFile::entry));
    joined(&entries)
}

/// Every entry ends with a zero, which no path contains.
fn joined(entries: &[Vec<u8>]) -> Vec<u8> {
    let entries = entries.iter().flat_map(|entry| [&entry[..], b"\0"]);
    entries.collect::<Vec<_>>().concat()
}

impl Note {
    /// Those of its locks that are still there.
    fn locks(&self) -> Vec<LockFile> {
        match &self.held {
            Some(held) => held.iter().filter(|it| it.is_there()).cloned().collect(),
            None => self.paths.locks_for(&self.new, self.since),
        }
    }

    /// Without the locks that Git has.
    fn content(&self) -> Vec<u8> {
        let (seconds, nanoseconds) = self.since;
        let mut entries = vec![
            FORMAT.to_vec(),
            self.new.clone().into_bytes(),
            format!("{seconds} {nanoseconds}").into_bytes(),
        ];
        let LockPaths {
            branch,
            head,
            tables,
        } = &self.paths;
        let branch = [(BRANCH, branch)].into_iter();
        let head = head.iter().map(|path| (HEAD, path));
        let tables = tables.iter().map(|path| (TABLES, path));
        for (kind, path) in branch.chain(head).chain(tables) {
            entries.push([kind, path.as_os_str().as_bytes()].concat());
        }
        entries.push(END.to_vec());
        joined(&entries)
    }

    /// `None` if it is not complete, or from another version.
    fn parse(content: &[u8]) -> Option<Self> {
        let mut entries = content
            .split_inclusive(|byte| *byte == 0)
            .map_while(|entry| entry.strip_suffix(b"\0"));
        if entries.next()? != FORMAT {
            return None;
        }
        let mut text = || str::from_utf8(entries.next()?).ok();
        let new = text()?.to_string();
        let (seconds, nanoseconds) = text()?.split_once(' ')?;
        let since = (seconds.parse().ok()?, nanoseconds.parse().ok()?);
        let mut paths = LockPaths::default();
        loop {
            let entry = entries.next()?;
            let path = |kind| Some(PathBuf::from(OsStr::from_bytes(entry.strip_prefix(kind)?)));
            if entry == END {
                break;
            } else if let Some(branch) = path(BRANCH) {
                paths.branch = branch;
            } else if let Some(head) = path(HEAD) {
                paths.head = Some(head);
            } else {
                paths.tables.push(path(TABLES)?);
            }
        }
        let mut held = || {
            let count = str::from_utf8(entries.next()?).ok()?;
            let count: usize = count.strip_prefix("held ")?.parse().ok()?;
            let locks = (0..count).map(|_| LockFile::from_entry(entries.next()?));
            locks.collect()
        };
        Some(Self {
            held: held(),
            new,
            since,
            paths,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::service::held_branch::tests::use_git;

    const NEW: &str = "1111111111111111111111111111111111111111";

    /// A directory as Git keeps it for a repository, and where its locks are.
    fn repository() -> (tempfile::TempDir, LockPaths) {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("refs/heads")).expect("mkdir");
        let paths = LockPaths {
            branch: dir.path().join("refs/heads/main.lock"),
            head: Some(dir.path().join("HEAD.lock")),
            tables: vec![dir.path().join("tables.list.lock")],
        };
        (dir, paths)
    }

    fn lock(path: &Path, content: &str) {
        // Not at the place of the one that was there, so that it cannot get its number.
        let new = path.with_extension("other");
        fs::write(&new, content).expect("write");
        fs::rename(new, path).expect("rename");
    }

    fn lock_all(paths: &LockPaths, content: &str) {
        lock(&paths.branch, content);
        lock(paths.head.as_ref().expect("a path"), "");
        lock(&paths.tables[0], "");
    }

    /// What is there after the next attempt, which waits for a moment only.
    fn left_after(dir: &Path, paths: &LockPaths) -> Vec<String> {
        let _git = use_git(dir, "#!/bin/sh\n", Duration::from_millis(60));
        remove_left_locks(dir).expect("remove them");
        assert!(!record_in(dir).exists());
        let locks = paths.locks().into_iter();
        let names = locks.map(|it| it.path.file_name().expect("a name").to_os_string());
        names.map(|it| it.into_string().expect("utf8")).collect()
    }

    /// As if the process was killed.
    fn leave(record: LockRecord) {
        std::mem::forget(record);
    }

    #[test]
    fn locks_that_were_never_confirmed_are_removed_too() {
        // Git is killed at any moment while it gets them.
        for written in ["", &format!("{NEW}\n")] {
            let (dir, paths) = repository();
            let record = LockRecord::begin(dir.path(), paths.clone(), NEW).expect("begin");
            lock_all(&paths, written);
            leave(record);
            assert_eq!(left_after(dir.path(), &paths), [] as [&str; 0]);
        }
    }

    #[test]
    fn a_lock_of_somebody_else_stays() {
        // From before, and while Git waits for them.
        for is_before in [true, false] {
            let (dir, paths) = repository();
            let other = NEW.replace('1', "2");
            if is_before {
                lock_all(&paths, NEW);
                // The next date of the disk.
                thread::sleep(Duration::from_millis(20));
            }
            let record = LockRecord::begin(dir.path(), paths.clone(), NEW).expect("begin");
            if !is_before {
                lock(&paths.branch, &other);
                lock(paths.head.as_ref().expect("a path"), "");
            }
            leave(record);
            let mut expected = vec!["main.lock", "HEAD.lock"];
            expected.extend(is_before.then_some("tables.list.lock"));
            assert_eq!(left_after(dir.path(), &paths), expected, "{is_before}");
        }

        // Later, when those of the attempt are gone.
        let (dir, paths) = repository();
        let mut record = LockRecord::begin(dir.path(), paths.clone(), NEW).expect("begin");
        lock_all(&paths, NEW);
        record.note_held(&paths.locks());
        lock(&paths.branch, NEW);
        leave(record);
        assert_eq!(left_after(dir.path(), &paths), ["main.lock"]);

        // Much later, and nobody knows which ones the attempt had.
        let (dir, paths) = repository();
        let mut record = LockRecord::begin(dir.path(), paths.clone(), NEW).expect("begin");
        record.note.since.0 -= 2 * LOCKED_WITHIN;
        fs::write(&record.path, record.note.content()).expect("write");
        lock_all(&paths, NEW);
        leave(record);
        assert_eq!(left_after(dir.path(), &paths).len(), 3);
    }

    /// Nothing is left of an attempt that has ended by itself, but what a Git that had to be killed
    /// has left is not forgotten.
    #[test]
    fn the_record_stays_as_long_as_there_are_locks() {
        for confirmed in [false, true] {
            let (dir, paths) = repository();
            let begin = || LockRecord::begin(dir.path(), paths.clone(), NEW).expect("begin");
            let mut record = begin();
            assert!(record_in(dir.path()).exists());
            // Git was slower than what it has said.
            record.note_held(&[]);
            lock_all(&paths, NEW);
            if confirmed {
                record.note_held(&paths.locks());
            }
            drop(record);
            assert!(record_in(dir.path()).exists());
            assert_eq!(left_after(dir.path(), &paths), [] as [&str; 0]);

            drop(begin());
            assert!(!record_in(dir.path()).exists());
        }
    }

    #[test]
    fn a_record_says_the_same_when_it_is_read() {
        let (dir, paths) = repository();
        let mut record = LockRecord::begin(dir.path(), paths.clone(), NEW).expect("begin");
        let begun = fs::read(&record.path).expect("read");
        assert_eq!(Note::parse(&begun), Some(record.note.clone()));
        for length in 0..begun.len() {
            assert_eq!(Note::parse(&begun[..length]), None, "{length}");
        }
        lock_all(&paths, NEW);
        record.note_held(&paths.locks());
        let complete = fs::read(&record.path).expect("read");
        assert_eq!(Note::parse(&complete), Some(record.note.clone()));
        // The computer went off while this was written.
        for length in begun.len()..complete.len() {
            let note = Note::parse(&complete[..length]).expect("a note");
            assert_eq!(note.held, None, "{length}");
        }
        fs::write(&record.path, "herdr-scrum follow-locks 2\0").expect("write");
        leave(record);
        assert_eq!(left_after(dir.path(), &paths).len(), 3);
    }
}
