//! What an attempt to follow leaves behind when its process is killed or the computer goes off,
//! and how the next one tidies it up.
//!
//! Before Git writes the first file in a checkout, a [`Record`] of what is about to happen is on
//! the disk, and it is gone again once all is done or put back. So whoever finds one knows that
//! nobody got to the end, and which files are concerned. Nothing else could tell them from
//! changes of the human.
//!
//! A file that is gone or empty says nothing about who has done that: Git removes the old one
//! before it writes the new one. So the record also says until when the attempt was alive. What
//! was changed after that is from the human, see [`OldFiles::lost`].

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::{self, File, TryLockError};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::thread;
use std::time::Duration;

use anyhow::{Context, bail};
use jiff::Timestamp;
use rustix::process::Pid;

use super::locks::{Date, LockFile, remove_left_locks, unlock, write_durably};
use super::{
    Reason, Step, Worktree, git_directory, once_free, room, settings_for, still_differing,
    worktrees,
};
use crate::process;
use crate::service::bundle::{command, finished, git, has, is_commit_id, sha256};
use crate::service::file_lock::FileLock;
use crate::service::finalize::{branch_is_merged, rev_parse};
use crate::service::held_branch::limit;
use crate::service::held_index::HeldIndex;
use crate::service::old_files::{Interruption, OldFiles, Seen};

/// The first entry. Whoever changes what follows after it has to change the number.
const FORMAT: &[u8] = b"herdr-scrum follow 1";

/// How often an attempt says that it is alive while Git writes the files. What Git has done after
/// the last time cannot be told from what the human does, so this is short.
const ALIVE: Duration = Duration::from_millis(100);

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

        let lock = write_durably(&path, &content, |file| {
            FileLock::try_exclusive(file).map_err(io::Error::from)
        })?;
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
            let output = self.alive_during(|| child.wait_with_output())?;
            noted.map(|()| output)
        });
        finished(command, output).map(|_| ())
    }

    /// Keep the date of the record up to date while `work` goes on. Every entry does that too.
    fn alive_during<T>(&self, work: impl FnOnce() -> T) -> T {
        let (over, is_over) = channel::<()>();
        thread::scope(|scope| {
            scope.spawn(move || {
                while is_over.recv_timeout(ALIVE) == Err(RecvTimeoutError::Timeout) {
                    // Without it, more of what Git has done is taken for changes of the human.
                    let _ = self.lock.touch();
                }
            });
            let result = work();
            drop(over);
            result
        })
    }

    /// The attempt has failed and is about to put everything back, and can be interrupted there as
    /// well. This has to say so before [`Self::note_back`], which changes the date of the record.
    pub fn note_failed(&self) {
        // The disk may be full. Then there are no such notes either.
        let _ = self.date().and_then(|date| self.note_over(date, false));
    }

    /// Nobody is at the attempt any more, which was alive until then. What tells how far it had got
    /// is written down before anything changes: whoever puts it back can be interrupted as well.
    fn note_over(&self, alive_at: Date, has_finished: bool) -> anyhow::Result<()> {
        let (seconds, nanoseconds) = alive_at;
        let finished = if has_finished { FINISHED } else { "" };
        Ok(self.add(&format!("{OVER}{seconds} {nanoseconds}{finished}\0"))?)
    }

    /// Git has removed these, or has begun to write them, and they are about to be put back.
    fn note_lost(&self, files: &[PathBuf]) -> anyhow::Result<()> {
        let mut file = File::options().append(true).open(&self.path)?;
        let entries = files.iter().flat_map(|path| {
            let path = path.as_os_str().as_bytes();
            [LOST.as_bytes(), path, b"\0"]
        });
        file.write_all(&entries.collect::<Vec<_>>().concat())
            .with_context(|| format!("write {}", self.path.display()))
    }

    /// This file is about to be there again. If it is not later, the human has deleted it: at most
    /// it is one that was about to be put back just when the process was killed.
    pub fn note_back(&self, path: &Path) {
        let entry = [BACK.as_bytes(), path.as_os_str().as_bytes(), b"\0"].concat();
        let file = File::options().append(true).open(&self.path);
        // Without it, the file is put back a second time.
        let _ = file.and_then(|mut file| file.write_all(&entry));
    }

    /// The files and the index are as they should be. It only has to say so for as long as the
    /// computer is on: after that, whoever reads this looks at the files.
    pub fn note_written(&self) -> anyhow::Result<()> {
        let added = self.add(&format!("{WRITTEN}\0"));
        added.with_context(|| format!("write {}", self.path.display()))
    }

    fn date(&self) -> anyhow::Result<Date> {
        let found = self.path.metadata()?;
        Ok((found.mtime(), found.mtime_nsec()))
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
const OVER: &str = "over, alive until ";
const FINISHED: &str = " finished";
const LOST: &str = "lost ";
const BACK: &str = "back ";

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
    /// The last moment at which the attempt is known to have been at it.
    alive_at: Date,
    /// What somebody has found who was to put this back before: that moment, and whether Git had
    /// written everything.
    over: Option<(Date, bool)>,
    /// The files that they were about to put back because Git had removed them.
    lost: HashSet<PathBuf>,
    /// The files that they have put back since then.
    back: HashSet<PathBuf>,
}

impl Attempt {
    /// `None` if the file is damaged, or if another version has written something that this one
    /// does not know.
    pub fn read(path: &Path) -> Option<Self> {
        let found = path.metadata().ok()?;
        let mut attempt = Self::parse(&fs::read(path).ok()?)?;
        let last = (found.mtime(), found.mtime_nsec());
        attempt.alive_at = attempt.over.map_or(last, |(alive_at, _)| alive_at);
        Some(attempt)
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
            alive_at: Date::default(),
            over: None,
            lost: HashSet::new(),
            back: HashSet::new(),
        };
        // These were added one by one, so the last one may not be complete.
        for entry in entries.filter_map(|entry| entry.strip_suffix(b"\0")) {
            if let Some(path) = entry.strip_prefix(LOST.as_bytes()) {
                attempt.lost.insert(OsStr::from_bytes(path).into());
            }
            if let Some(path) = entry.strip_prefix(BACK.as_bytes()) {
                attempt.back.insert(OsStr::from_bytes(path).into());
            }
            let Ok(entry) = str::from_utf8(entry) else {
                continue;
            };
            attempt.is_written |= entry == WRITTEN;
            if let Some(over) = entry.strip_prefix(OVER) {
                attempt.over = attempt.over.or_else(|| {
                    let date = over.strip_suffix(FINISHED);
                    let (seconds, nanoseconds) = date.unwrap_or(over).split_once(' ')?;
                    let date = (seconds.parse().ok()?, nanoseconds.parse().ok()?);
                    Some((date, over.ends_with(FINISHED)))
                });
            }
            if let Some(writer) = entry.strip_prefix(WRITER) {
                attempt.writer = writer.parse().ok().and_then(Pid::from_raw);
            }
        }
        Some(attempt)
    }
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
    remove_left_locks(&common)?;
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
    let checkout = &worktree.path;
    let attempt = Attempt::read(record.mark());
    let attempt = attempt.filter(|it| has(repo, &it.new).unwrap_or(false));
    let finished_at = attempt
        .as_ref()
        .and_then(|it| index_written_at(checkout, &it.new, record.mark()));
    let has_finished = attempt.as_ref().is_some_and(|it| {
        it.is_written || it.over.is_some_and(|(_, finished)| finished) || finished_at.is_some()
    });
    if let Some(attempt) = attempt.as_ref().filter(|it| it.over.is_none()) {
        let noted = record.note_over(attempt.alive_at, has_finished);
        noted.with_context(|| format!("write {}", record.mark().display()))?;
    }
    HeldIndex::tidy_up(record.mark())?;
    let Some(attempt) = attempt else {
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
        let interruption = Interruption {
            alive_at: attempt.alive_at,
            has_finished,
            finished_at,
            lost: &attempt.lost,
            back: &attempt.back,
        };
        put_back(
            (repo, checkout, git_dir),
            &attempt,
            &record,
            &interruption,
            is_on_branch,
        )?;
    } else if !(attempt.is_written && branch_is_merged(repo, &attempt.new, &at)?) {
        // The human has gone elsewhere, where the old files do not belong.
        name_differing(checkout, git_dir, &at, attempt.files.paths())?;
    }
    record.remove();
    Ok(())
}

/// When the Git that writes the files had got to the index that belongs to the record `mark`, if
/// it had. It writes that last, in one step.
fn index_written_at(checkout: &Path, new: &str, mark: &Path) -> Option<Date> {
    let index = HeldIndex::own_of(mark);
    let found = index.metadata().ok()?;
    let compare = ["diff-index", "--cached", "--quiet", new];
    let mut compare = command(checkout, &super::read_only(&compare));
    super::run(compare.env("GIT_INDEX_FILE", index)).ok()?;
    Some((found.mtime(), found.mtime_nsec()))
}

/// The checkout is still at the old commit.
fn put_back(
    (repo, checkout, git_dir): (&Path, &Path, &Path),
    attempt: &Attempt,
    record: &Record,
    interruption: &Interruption<'_>,
    is_on_branch: bool,
) -> anyhow::Result<()> {
    let step = Step {
        repo: repo.to_path_buf(),
        reference: attempt.reference.clone(),
        old: attempt.old.clone(),
        new: attempt.new.clone(),
        commits: 0,
        // All of them, which makes no difference here.
        changed: attempt.files.paths(),
        added: Vec::new(),
        checkouts: vec![checkout.to_path_buf()],
        git_dirs: vec![git_dir.to_path_buf()],
        settings: settings_for(checkout),
    };
    let directories = step.directories()?;
    room::check_again(&step, &directories)?;
    step.rehearse(&directories)
        .map_err(|error| room::explain(error, &step, &directories))?;
    // Until all is back, nobody can commit it. It is never released, so the branch stays.
    let _held = is_on_branch
        .then(|| once_free(|| step.hold_branch(limit())))
        .transpose()?;

    let mut files = OldFiles::seen(checkout, &attempt.files, directories[0].path());
    // Before anything changes, which would give the directories another date.
    let lost = files.lost(interruption);
    record.note_lost(&lost.to_git)?;
    files.leave_alone(&lost.to_human);
    let index = once_free(|| HeldIndex::take(record.mark()))?;
    if step.read_old_index(checkout, &index).is_ok() {
        index.install()?;
    } else {
        drop(index);
        // The human has staged some of these files, and they fit the index as they are.
        files.leave_alone(&staged(checkout, &attempt.old)?);
    }
    let left = step.put_back_files(&files, &directories[0], record).left;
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
