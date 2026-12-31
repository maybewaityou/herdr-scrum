//! What an attempt to follow leaves behind when its process is killed or the computer goes off,
//! and how the next one tidies it up.
//!
//! Before Git writes the first file in a checkout, a [`Record`] of what is about to happen is on
//! the disk, and it is gone again once all is done or put back. So whoever finds one knows that
//! nobody got to the end, and which files are concerned. Nothing else could tell them from
//! changes of the human.

use std::collections::HashSet;
use std::fs::{self, File, TryLockError};
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use jiff::Timestamp;
use rustix::process::Pid;

use super::{
    Reason, Step, Worktree, git_directory, once_free, settings_for, still_differing, worktrees,
};
use crate::process;
use crate::service::bundle::{finished, git, has, is_commit_id, sha256};
use crate::service::file_lock::FileLock;
use crate::service::finalize::{branch_is_merged, rev_parse};
use crate::service::held_branch::limit;
use crate::service::held_index::HeldIndex;
use crate::service::old_files::{OldFiles, Seen};

/// The first entry. Whoever changes what follows after it has to change the number.
const FORMAT: &[u8] = b"herdr-scrum follow 1";

/// How often to look whether something is still there.
const POLL: Duration = Duration::from_millis(50);

/// The file in the directory that Git keeps for a checkout.
pub(super) fn record_in(git_dir: &Path) -> PathBuf {
    git_dir.join("scrum-follow")
}

/// A file that says what an attempt is doing in one checkout. It is locked as long as this
/// process or the Git that writes the files is there.
#[derive(Debug)]
pub(super) struct Record {
    path: PathBuf,
    lock: FileLock,
}

impl Record {
    /// Once this returns, it is there also if the computer goes off. `locks` are those that Git
    /// has on the branch now.
    pub fn begin(
        git_dir: &Path,
        step: &Step,
        files: &OldFiles<'_>,
        locks: &[LockFile],
    ) -> anyhow::Result<Self> {
        let path = record_in(git_dir);
        let mut entries = vec![
            FORMAT.to_vec(),
            // So that no two of them are the same, see `HeldIndex::take`.
            format!("by {} at {}", std::process::id(), Timestamp::now()).into_bytes(),
            step.reference.clone().into_bytes(),
            step.old.clone().into_bytes(),
            step.new.clone().into_bytes(),
            locks.len().to_string().into_bytes(),
        ];
        entries.extend(locks.iter().map(LockFile::entry));
        entries.extend(files.entries());
        let mut content = entries.join(&0);
        content.push(0);
        let sum = format!("{END}{}\0", sha256(&content));
        content.extend(sum.into_bytes());

        let new = path.with_extension("new");
        let write = || -> io::Result<File> {
            let mut file = File::create(&new)?;
            file.write_all(&content)?;
            file.sync_all()?;
            Ok(file)
        };
        let file = write().inspect_err(|_| {
            // The disk may be full.
            let _ = fs::remove_file(&new);
        });
        let file = file.with_context(|| format!("write {}", new.display()))?;
        let lock = FileLock::try_exclusive(file).map_err(io::Error::from);
        let lock = lock.with_context(|| format!("lock {}", new.display()))?;
        fs::rename(&new, &path).with_context(|| format!("write {}", path.display()))?;
        // Some disks do not have that for a directory.
        let _ = File::open(git_dir).and_then(|directory| directory.sync_all());
        Ok(Self { path, lock })
    }

    /// The one that an earlier attempt has left. If the Git of that is still writing, this ends
    /// it: nobody is there any more to do what comes after that, and it may be stuck.
    fn left_in(git_dir: &Path) -> anyhow::Result<Option<Self>> {
        let path = record_in(git_dir);
        let context = || format!("lock {}", path.display());
        let lock_within = |limit| {
            let locked = File::open(&path)
                .map_err(TryLockError::Error)
                .and_then(|file| FileLock::exclusive_within(file, limit));
            match locked {
                Ok(lock) => Ok(Some(lock)),
                Err(TryLockError::WouldBlock) => Ok(None),
                Err(TryLockError::Error(error)) => Err(error),
            }
        };
        let mut lock = match lock_within(Duration::ZERO) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            lock => lock.with_context(context)?,
        };
        // As long as the record is locked, that Git is there, and no other process has its number.
        let writer = Attempt::read(&path).and_then(|attempt| attempt.writer);
        let ends: &[fn(Pid)] = match writer {
            Some(_) => &[process::end_group, process::kill_group],
            // It was started a moment before its parent was killed.
            None => &[|_| ()],
        };
        for end in ends {
            if lock.is_none() {
                writer.into_iter().for_each(end);
                lock = lock_within(limit()).with_context(context)?;
            }
        }
        let Some(lock) = lock else {
            bail!(
                "Git is still writing the files of an earlier attempt that was interrupted, see {}",
                path.display()
            );
        };
        Ok(Some(Self { path, lock }))
    }

    /// What tells the locks of this attempt from others.
    pub fn mark(&self) -> &Path {
        &self.path
    }

    /// Run the Git that writes the files. It goes on if only this process is killed, so the next
    /// attempt has to know about it.
    pub fn run_writer(&self, command: &mut Command) -> anyhow::Result<()> {
        // With a process group of its own, it can be ended with all that it has started.
        std::os::unix::process::CommandExt::process_group(command, 0);
        command
            .stdin(self.lock.for_child().context("share a lock")?)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped());
        let output = process::spawn(command).and_then(|child| {
            let noted = self.add(&format!("{WRITER}{}\0", child.id()));
            let output = child.wait_with_output()?;
            noted.map(|()| output)
        });
        finished(command, output).map(|_| ())
    }

    /// The files and the index are as they should be. It only has to say so for as long as the
    /// computer is on: after that, whoever reads this looks at the files.
    pub fn note_written(&self) -> anyhow::Result<()> {
        let added = self.add(&format!("{WRITTEN}\0"));
        added.with_context(|| format!("write {}", self.path.display()))
    }

    fn add(&self, entry: &str) -> io::Result<()> {
        let mut file = File::options().append(true).open(&self.path)?;
        file.write_all(entry.as_bytes())
    }

    /// Everything has been cared for.
    pub fn remove(&self) {
        // Whoever finds it later looks again, and there is nothing to do.
        let _ = fs::remove_file(&self.path);
    }
}

const END: &str = "end ";
const WRITER: &str = "writer ";
const WRITTEN: &str = "written";

/// What a [`Record`] says.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Attempt {
    reference: String,
    old: String,
    new: String,
    locks: Vec<LockFile>,
    files: Seen,
    /// The Git that writes the files, which leads a process group.
    writer: Option<Pid>,
    is_written: bool,
}

impl Attempt {
    /// `None` if the file is damaged, or if another version has written something that this one
    /// does not know.
    pub fn read(path: &Path) -> Option<Self> {
        Self::parse(&fs::read(path).ok()?)
    }

    fn parse(content: &[u8]) -> Option<Self> {
        let mut entries = content.split_inclusive(|byte| *byte == 0);
        let mut length = 0;
        let mut known = Vec::new();
        let sum = loop {
            let entry = entries.next()?.strip_suffix(b"\0")?;
            if let Some(sum) = entry.strip_prefix(END.as_bytes()) {
                break sum;
            }
            length += entry.len() + 1;
            known.push(entry);
        };
        if sum != sha256(&content[..length]).as_bytes() {
            return None;
        }
        let mut known = known.into_iter();
        if known.next()? != FORMAT {
            return None;
        }
        let _by = known.next()?;
        let mut text = || String::from_utf8(known.next()?.to_vec()).ok();
        let [reference, old, new] = [text()?, text()?, text()?];
        let locks: usize = text()?.parse().ok()?;
        if ![&old, &new].into_iter().all(|commit| is_commit_id(commit)) {
            return None;
        }
        let locks = (0..locks).map(|_| LockFile::from_entry(known.next()?));
        let mut attempt = Self {
            reference,
            old,
            new,
            locks: locks.collect::<Option<_>>()?,
            files: Seen::from_entries(known)?,
            writer: None,
            is_written: false,
        };
        // These were added one by one, so the last one may not be complete.
        for entry in entries.filter_map(|entry| str::from_utf8(entry).ok()?.strip_suffix('\0')) {
            attempt.is_written |= entry == WRITTEN;
            if let Some(writer) = entry.strip_prefix(WRITER) {
                attempt.writer = writer.parse().ok().and_then(Pid::from_raw);
            }
        }
        Some(attempt)
    }
}

/// A file with which Git has locked the branch for an attempt. It is told from one that is there
/// later by where it is on the disk, its size and its two dates.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct LockFile {
    path: PathBuf,
    identity: String,
}

impl LockFile {
    /// `None` if there is none at `path`.
    pub fn at(path: PathBuf) -> Option<Self> {
        let identity = identity_of(&path)?;
        Some(Self { path, identity })
    }

    fn is_there(&self) -> bool {
        identity_of(&self.path).as_ref() == Some(&self.identity)
    }

    fn entry(&self) -> Vec<u8> {
        use std::os::unix::ffi::OsStrExt;
        let path = self.path.as_os_str().as_bytes();
        [self.identity.as_bytes(), b" ", path].concat()
    }

    fn from_entry(entry: &[u8]) -> Option<Self> {
        use std::os::unix::ffi::OsStrExt;
        let end = entry.iter().position(|byte| *byte == b' ')?;
        Some(Self {
            path: std::ffi::OsStr::from_bytes(&entry[end + 1..]).into(),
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
fn unlock(locks: &[LockFile]) -> anyhow::Result<()> {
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

/// Whether an attempt is at work in the checkout, or was interrupted there and the next one can
/// tell what it has written.
pub(super) fn has_readable_record(checkout: &Path) -> bool {
    let git_dir = git_directory(checkout, "--absolute-git-dir");
    git_dir.is_ok_and(|git_dir| Attempt::read(&record_in(&git_dir)).is_some())
}

/// Put back what earlier attempts have left in the checkouts of this repository. Nobody else is
/// at it, see [`super::take_turn`].
///
/// It fails if that is not possible now for a checkout of the branch with the full name
/// `reference`, which is to follow. The others are in nobody's way until it is their turn.
pub(super) fn recover(repo: &Path, reference: &str) -> anyhow::Result<()> {
    let common = git_directory(repo, "--git-common-dir")?;
    let linked = fs::read_dir(common.join("worktrees")).into_iter().flatten();
    let linked = linked.flatten().map(|entry| entry.path());
    let git_dirs = [common.clone()].into_iter().chain(linked);
    for git_dir in git_dirs.filter(|it| record_in(it).exists()) {
        let directory = git_dir.canonicalize().context("find a checkout")?;
        let is_here = |it: &Worktree| {
            let own = it.git_dir().and_then(|own| Ok(own.canonicalize()?));
            own.is_ok_and(|own| own == directory)
        };
        // It may be on a drive that comes back.
        let Some(worktree) = worktrees(repo)?.into_iter().find(is_here) else {
            continue;
        };
        match recover_in(repo, &worktree, &git_dir) {
            Err(error) if worktree.branch.as_deref() == Some(reference) => {
                return Err(error.context("tidy up after an attempt that was interrupted"));
            }
            _ => {}
        }
    }
    Ok(())
}

fn recover_in(repo: &Path, worktree: &Worktree, git_dir: &Path) -> anyhow::Result<()> {
    let Some(record) = Record::left_in(git_dir)? else {
        return Ok(());
    };
    HeldIndex::tidy_up(record.mark())?;
    let checkout = &worktree.path;
    let attempt = Attempt::read(record.mark());
    let Some(attempt) = attempt.filter(|it| has(repo, &it.new).unwrap_or(false)) else {
        // Nobody knows any more what it has written, so nothing is touched. If there is anything,
        // `Position::step` says so.
        let all = ["status", "--porcelain", "--untracked-files=all"];
        if git(checkout, &super::read_only(&all))?.is_empty() {
            record.remove();
        }
        return Ok(());
    };
    unlock(&attempt.locks)?;

    // Without a commit, it cannot be on the branch now. The files stay until it is again.
    let Some(at) = rev_parse(checkout, "HEAD") else {
        return Ok(());
    };
    if at == attempt.old {
        let is_on_branch = worktree.branch.as_ref() == Some(&attempt.reference);
        put_back(repo, checkout, git_dir, &attempt, &record, is_on_branch)?;
    } else if !(attempt.is_written && branch_is_merged(repo, &attempt.new, &at)?) {
        // The human has gone elsewhere, where the old files do not belong.
        name_differing(checkout, git_dir, &at, attempt.files.paths())?;
    }
    record.remove();
    Ok(())
}

/// The checkout is still at the old commit.
fn put_back(
    repo: &Path,
    checkout: &Path,
    git_dir: &Path,
    attempt: &Attempt,
    record: &Record,
    is_on_branch: bool,
) -> anyhow::Result<()> {
    let step = Step {
        repo: repo.to_path_buf(),
        reference: attempt.reference.clone(),
        old: attempt.old.clone(),
        new: attempt.new.clone(),
        commits: 0,
        changed: Vec::new(),
        added: Vec::new(),
        checkouts: vec![checkout.to_path_buf()],
        git_dirs: vec![git_dir.to_path_buf()],
        settings: settings_for(checkout),
    };
    let directories = step.directories()?;
    step.rehearse(&directories)?;
    // Until all is back, nobody can commit it. It is never released, so the branch stays.
    let _held = is_on_branch
        .then(|| once_free(|| step.hold_branch()))
        .transpose()?;

    let mut files = OldFiles::seen(checkout, &attempt.files, directories[0].path());
    let index = once_free(|| HeldIndex::take(record.mark()))?;
    if step.read_old_index(checkout, &index).is_ok() {
        index.install()?;
    } else {
        drop(index);
        // The human has staged some of these files, and they fit the index as they are.
        files.leave_alone(&staged(checkout, &attempt.old)?);
    }
    let left = step.put_back_files(&files, &directories[0]).left;
    let mut others = attempt.files.paths();
    others.retain(|path| !left.contains(path));
    if !left.is_empty() {
        let note = super::note_in(git_dir, &attempt.old);
        let checkout = checkout.to_path_buf();
        let files = left;
        let reason = Reason::HalfWritten {
            checkout,
            files,
            note,
        };
        reason.note_again();
    }
    name_differing(checkout, git_dir, &attempt.old, others)
}

/// The paths whose entry in the index is not that of the commit `old`.
fn staged(checkout: &Path, old: &str) -> anyhow::Result<HashSet<PathBuf>> {
    let differing = ["diff-index", "--cached", "--name-only", "-z", old];
    let differing = git(checkout, &super::read_only(&differing))?;
    Ok(super::paths(&differing).into_iter().collect())
}

/// Note which of the `files` differ from the commit `at`, where the checkout is now, so that
/// [`super::Position::step`] can name them. The human has changed them since the interruption, or
/// has gone to another commit.
fn name_differing(
    checkout: &Path,
    git_dir: &Path,
    at: &str,
    files: Vec<PathBuf>,
) -> anyhow::Result<()> {
    let files = still_differing(checkout, &files)?;
    if !files.is_empty() {
        let reason = Reason::Interrupted {
            checkout: checkout.to_path_buf(),
            files,
            note: super::note_of_interruption(git_dir, at),
        };
        reason.note_again();
    }
    Ok(())
}

#[cfg(test)]
mod tests;
