//! The last step after commits have arrived from the Main Machine: the branch of this
//! computer follows to where it is there.
//!
//! [`fast_forward`] only does that if it takes nothing away from the human. Otherwise
//! nothing changes at all, and it says why. What has arrived is at `refs/remotes/hub/`, see
//! [`super::bundle`], and stays there for them.

use std::collections::{BTreeSet, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow};

use super::bundle::{
    Temporary, command, directory_in, finished, git, line_of, objects_of,
    remove_unused_directories, without_hooks,
};
use super::finalize::{branch_is_merged, rev_parse, shell_quote, take_turn};
use super::held_branch::{HeldBranch, NoAnswer, limit};
use super::held_index::{HeldIndex, copy_index};
use super::old_files::{OldFiles, PutBack, WRITTEN, taken_place};
use super::received_commits::{OwnCommits, ReceivedCommits};
use crate::process;

mod interrupted;
mod locks;
mod room;

use interrupted::{Record, has_readable_record, record_in, recover};
use locks::{LockFile, LockPaths, LockRecord};

/// How often to try, and how long to wait in between: two seconds in all. An editor locks
/// the index for a moment whenever it refreshes its Git status.
const ATTEMPTS: usize = 10;
const PAUSE: Duration = Duration::from_millis(200);

/// How long to try in all to have Git lock the branch once more, before old files are written.
/// The one before it has just failed and may have been stuck for longer already. It is better to
/// put the files back without the lock than to leave them for as long again.
const AGAIN: Duration = Duration::from_secs(2);

/// What has become of the branch here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FastForward {
    /// It was there already.
    Unchanged,
    /// It has got this number of new commits.
    Advanced(usize),
    /// It is where it was, and lacks this number of commits.
    Stayed { reason: Reason, behind: usize },
}

/// Why a branch did not follow. Each checkout is one that has the branch checked out.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Reason {
    #[error("there is no such branch here")]
    NoBranch,

    #[error("a merge, rebase or cherry-pick is not finished in {}", .checkout.display())]
    Unfinished { checkout: PathBuf },

    #[error("commits on it that the Main Machine does not have: {0}")]
    OwnCommits(usize),

    /// `own` commits have never come from the Main Machine: the human would lose them by
    /// going to where it is now.
    #[error("the history was rewritten on the Main Machine; commits here that it never had: {own}")]
    Rewritten { own: usize },

    /// The human has told Git to say nothing about the `hidden` files, which are relative to
    /// the checkout. If `git status` shows any changes, this names none.
    #[error("{} has uncommitted changes{}", .checkout.display(), not_shown(.hidden))]
    UncommittedChanges {
        checkout: PathBuf,
        hidden: Vec<PathBuf>,
    },

    /// The `files` are relative to the checkout. Git may ignore them.
    #[error("untracked files in {} would be overwritten: {}", .checkout.display(), list(.files))]
    UntrackedFiles {
        checkout: PathBuf,
        files: Vec<PathBuf>,
    },

    /// An earlier attempt failed in the middle, and these `files` could not be put back. They
    /// are relative to the checkout, and `note` is a file that lists them for Git.
    #[error(
        "an attempt to follow failed, and files in {} that are not changes of yours could not be \
         put back: {}; this puts them aside: git -C {checkout} reset -q --pathspec-from-file={note} \
         --pathspec-file-nul && git -C {checkout} stash push --all --pathspec-file-nul \
         --pathspec-from-file={note}",
        .checkout.display(),
        list(.files),
        checkout = shell_quote(&.checkout.to_string_lossy()),
        note = shell_quote(&.note.to_string_lossy())
    )]
    HalfWritten {
        checkout: PathBuf,
        files: Vec<PathBuf>,
        note: PathBuf,
    },

    /// The process of an earlier attempt was killed. What Git had written was put back, except
    /// for these `files`: the human has changed or deleted them since then, as far as anybody can
    /// tell, or has gone to another commit. They are relative to the checkout, and `note` is a
    /// file that lists them.
    #[error(
        "an attempt to follow was interrupted, and these files in {} can be missing or empty, or \
         hold parts of the new version besides changes of yours: {}; they stay as they are until \
         you commit, stash or undo the changes",
        .checkout.display(),
        list(.files)
    )]
    Interrupted {
        checkout: PathBuf,
        files: Vec<PathBuf>,
        note: PathBuf,
    },

    /// The same, but the `record` of what Git was to write cannot be read. If `git status` shows
    /// any changes, this names no `files`.
    #[error(
        "an attempt to follow was interrupted, and its record {} is damaged or from another \
         version, so changes in {} may not be yours{}; nothing was put back, and the branch \
         follows once you have committed, stashed or undone them",
        .record.display(),
        .checkout.display(),
        match .files.as_slice() {
            [] => String::new(),
            files => format!(": {}", list(files)),
        }
    )]
    LostRecord {
        checkout: PathBuf,
        files: Vec<PathBuf>,
        record: PathBuf,
    },
}

/// Writing the files of the new commit failed, such as when the disk is full or a filter like
/// that of Git LFS cannot get a file. The files are as they were before.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct WriteFailed(pub String);

/// Some files could not be put back after an attempt to follow failed.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct FilesLeft(pub String);

fn write_failed(error: anyhow::Error) -> anyhow::Error {
    anyhow::Error::new(WriteFailed(format!("{error:#}")))
}

fn not_shown(hidden: &[PathBuf]) -> String {
    match hidden {
        [] => String::new(),
        hidden => format!(" that `git status` does not show: {}", list(hidden)),
    }
}

fn list(files: &[PathBuf]) -> String {
    const SHOWN: usize = 5;
    let names = files.iter().take(SHOWN).map(|it| it.display().to_string());
    let names = names.collect::<Vec<_>>().join(", ");
    match files.len().saturating_sub(SHOWN) {
        0 => names,
        more => format!("{names} and {more} more"),
    }
}

/// Move `branch` to what has arrived for it from the Main Machine, together with the files
/// and the index of every checkout that is on it.
///
/// It fails if nothing has arrived yet, if Git cannot write one of the files, if somebody else
/// keeps it from doing so for two seconds, or if Git does not say for ten seconds whether it
/// has locked or moved the branch. It also fails if the disk has no room for the new files.
/// Nothing has changed then either, or the error says which new files are still there. Before
/// that, it waits for as long as a merge or the creation of a Worktree takes in this repository.
///
/// If the process is killed in the middle, the next call puts back what it has left.
pub fn fast_forward(repo: &Path, branch: &str) -> anyhow::Result<FastForward> {
    // A Finalizer moves the same branch, in the same checkout.
    let _turn = take_turn(repo)?;
    recover(repo, &full_name(repo, branch).unwrap_or_default())?;
    if let Ok(objects) = objects_of(repo) {
        remove_unused_directories(&objects);
    }
    let mut attempt = 1;
    loop {
        let position = Position::of(repo, branch)?;
        // If somebody else is changing that, the next time is early enough.
        let _ = position.tidy_up(repo, branch);
        let step = match position.step(repo)? {
            Ok(step) => step,
            Err(outcome) => {
                if let FastForward::Stayed { reason, .. } = &outcome {
                    reason.note_again();
                }
                if outcome == FastForward::Unchanged {
                    let reference = full_name(repo, branch);
                    let at = reference.as_deref().and_then(|it| rev_parse(repo, it));
                    if let (Some(reference), Some(at)) = (reference, at) {
                        let _ = remove_notes_in_checkouts(repo, &reference, &at);
                    }
                }
                return Ok(outcome);
            }
        };
        let directories = step.directories().map_err(write_failed)?;
        room::check_again(&step, &directories).map_err(write_failed)?;
        step.rehearse(&directories)
            .map_err(|error| write_failed(room::explain(error, &step, &directories)))?;
        room::check(&step, &directories).map_err(write_failed)?;
        match step.take(&directories) {
            Ok(()) => return Ok(FastForward::Advanced(step.commits)),
            // If the human has just done something here, the next look tells what. But a Git
            // that is stuck has taken long enough.
            Err(Failure::Refused(error)) if attempt < ATTEMPTS && !error.is::<NoAnswer>() => {
                thread::sleep(PAUSE);
            }
            Err(Failure::Refused(error) | Failure::Left(error)) => return Err(error),
            // Not again at once: whoever watches the files sees them change back and forth.
            Err(Failure::PutBack(error)) => {
                let outcome = Step::find(repo, branch)?;
                return outcome.map_or_else(Ok, |_| Err(error));
            }
        }
        attempt += 1;
    }
}

/// What [`fast_forward`] would come to now, without doing it. This waits for nobody.
pub fn look(repo: &Path, branch: &str) -> anyhow::Result<FastForward> {
    let step = Step::find(repo, branch)?;
    Ok(match step {
        Ok(step) => FastForward::Advanced(step.commits),
        // Changes that are from Git and not from the human. The next attempt, or the one that is
        // at it now, cares for them.
        Err(FastForward::Stayed {
            reason: Reason::LostRecord { checkout, .. },
            behind,
        }) if has_readable_record(&checkout) => FastForward::Advanced(behind),
        Err(outcome) => outcome,
    })
}

/// The full name of the branch. `branch` can stand for another one, which is then the one that is
/// checked out. `None` if there is no such branch.
fn full_name(repo: &Path, branch: &str) -> Option<String> {
    let name = format!("refs/heads/{branch}");
    let name = ["rev-parse", "--verify", "--symbolic-full-name", &name];
    let name = git(repo, &name).map(|name| line_of(&name));
    // It is empty for something like `main~1`.
    name.ok().filter(|name| !name.is_empty())
}

/// Where a branch here is, compared with what has arrived for it.
#[derive(Debug)]
struct Position {
    received: ReceivedCommits,
    /// The full name of the branch, and its commit. `None` if there is no such branch.
    here: Option<(String, String)>,
    /// How many commits it lacks.
    behind: usize,
    /// How many commits it has that are not on the Main Machine now, and which of them have
    /// never been there. `None` if there are none at all.
    ahead: Option<(usize, OwnCommits)>,
}

impl Position {
    fn of(repo: &Path, branch: &str) -> anyhow::Result<Self> {
        let received = ReceivedCommits::of(repo, branch)?;
        let received =
            received.with_context(|| format!("nothing has arrived for the branch {branch} yet"))?;
        let new = &received.newest;

        let here = full_name(repo, branch).and_then(|name| Some((rev_parse(repo, &name)?, name)));
        let (behind, ahead) = match &here {
            None => (count(repo, &[new])?, 0),
            Some((old, _)) if old == new => (0, 0),
            Some((old, _)) => {
                let both = format!("{new}...{old}");
                let counts = git(repo, &["rev-list", "--left-right", "--count", &both])?;
                let counts = line_of(&counts);
                let numbers = counts.split_once('\t');
                let numbers =
                    numbers.and_then(|(one, other)| Some((one.parse().ok()?, other.parse().ok()?)));
                numbers.with_context(|| format!("count {counts}"))?
            }
        };
        let ahead = match &here {
            Some((old, _)) if ahead > 0 => Some((ahead, received.own_commits(repo, branch, old)?)),
            _ => None,
        };
        Ok(Self {
            received,
            here: here.map(|(commit, name)| (name, commit)),
            behind,
            ahead,
        })
    }

    /// Keep what it takes to tell later which commits have come from the Main Machine, and
    /// nothing else.
    fn tidy_up(&self, repo: &Path, branch: &str) -> anyhow::Result<()> {
        let needed = match &self.ahead {
            Some((ahead, own)) if own.count < *ahead => &own.received,
            _ => &BTreeSet::new(),
        };
        self.received.keep_only(repo, branch, needed)
    }

    /// Only looks. The inner error is what to answer if there is no step to take.
    fn step(self, repo: &Path) -> anyhow::Result<Result<Step, FastForward>> {
        let behind = self.behind;
        let stayed = |reason| Ok(Err(FastForward::Stayed { reason, behind }));
        let new = self.received.newest;
        let Some((reference, old)) = self.here else {
            return stayed(Reason::NoBranch);
        };
        if old == new {
            return Ok(Err(FastForward::Unchanged));
        }

        let mut checkouts = Vec::new();
        let mut git_dirs = Vec::new();
        for worktree in worktrees(repo)? {
            let is_on_branch = worktree.branch.as_deref() == Some(&*reference);
            // What goes on in the checkout of another branch does not matter here.
            if worktree.branch.is_some() && !is_on_branch {
                continue;
            }
            let git_dir = worktree.git_dir()?;
            if is_unfinished(&git_dir, is_on_branch, &reference) {
                let checkout = worktree.path;
                return stayed(Reason::Unfinished { checkout });
            }
            if is_on_branch {
                checkouts.push(worktree.path);
                git_dirs.push(git_dir);
            }
        }
        if let Some((ahead, own)) = self.ahead {
            return stayed(if own.count < ahead {
                Reason::Rewritten { own: own.count }
            } else {
                Reason::OwnCommits(own.count)
            });
        }
        for (checkout, git_dir) in checkouts.iter().zip(&git_dirs) {
            if has_changes(checkout)? {
                let reason = left_behind(checkout, git_dir, &old, &[])?;
                let checkout = checkout.clone();
                return stayed(reason.unwrap_or(Reason::UncommittedChanges {
                    checkout,
                    hidden: Vec::new(),
                }));
            }
        }
        let differences = ["diff-tree", "-r", "-z", "--name-status", "--no-renames"];
        let differences = [&differences[..], &[&old, &new]].concat();
        let differences = paths(&git(repo, &read_only(&differences))?);
        // Each one has a letter before its path, which is an entry as well.
        let (added, changed): (Vec<_>, Vec<_>) = differences
            .as_chunks()
            .0
            .iter()
            .partition(|[letter, _]| letter.as_os_str() == "A");
        let [added, changed] = [added, changed].map(|entries| {
            entries
                .iter()
                .map(|[_, path]| path.clone())
                .collect::<Vec<_>>()
        });
        for (checkout, git_dir) in checkouts.iter().zip(&git_dirs) {
            let hidden = hidden_changes(checkout, &changed)?;
            if !hidden.is_empty() {
                let checkout = checkout.clone();
                return stayed(Reason::UncommittedChanges { checkout, hidden });
            }
            let files = in_the_way(checkout, &added)?;
            if !files.is_empty() {
                let reason = left_behind(checkout, git_dir, &old, &files)?;
                let checkout = checkout.clone();
                return stayed(reason.unwrap_or(Reason::UntrackedFiles { checkout, files }));
            }
        }
        Ok(Ok(Step {
            settings: settings_for(checkouts.first().map_or(repo, |it| it.as_path())),
            repo: repo.to_path_buf(),
            reference,
            old,
            new,
            commits: behind,
            changed,
            added,
            checkouts,
            git_dirs,
        }))
    }
}

/// See [`Step::settings`].
fn settings_for(place: &Path) -> Vec<String> {
    let mut settings = without_hooks(place);
    // This can be a hook as well.
    settings.extend(["-c", "core.fsmonitor=false"].map(str::to_string));
    settings
}

/// A fast-forward that takes nothing away from the human, as far as could be seen.
#[derive(Debug)]
struct Step {
    repo: PathBuf,
    /// The full name of the branch.
    reference: String,
    old: String,
    new: String,
    /// How many commits are between the two.
    commits: usize,
    /// The files of `old` that are different in `new`, or gone.
    changed: Vec<PathBuf>,
    /// The files that `new` has and `old` has not.
    added: Vec<PathBuf>,
    /// The checkouts on the branch. Git allows several if one insists.
    checkouts: Vec<PathBuf>,
    /// For each of them, where Git keeps what belongs to it alone.
    git_dirs: Vec<PathBuf>,
    /// What every command here needs that writes something, so that no hook runs.
    settings: Vec<String>,
}

/// Why a [`Step`] was not taken.
#[derive(Debug)]
enum Failure {
    /// Nothing was written. Somebody may have been at it just then.
    Refused(anyhow::Error),
    /// Git had written something, which was put back.
    PutBack(anyhow::Error),
    /// The same, but not all could be put back, or was to be. The error says what is there now.
    Left(anyhow::Error),
}

impl From<anyhow::Error> for Failure {
    fn from(error: anyhow::Error) -> Self {
        Self::Refused(error)
    }
}

/// A checkout in which Git is about to write, or has written already.
#[derive(Debug)]
struct Begun<'a> {
    files: OldFiles<'a>,
    record: Record,
}

impl Drop for Begun<'_> {
    /// Everything is done or put back, or the human was told.
    fn drop(&mut self) {
        if !thread::panicking() {
            self.record.remove();
        }
    }
}

/// The branch while nobody else can move it. If this process is killed, the next attempt knows
/// which locks Git had for that.
struct Hold {
    branch: HeldBranch,
    paths: LockPaths,
    /// It goes after the locks.
    record: LockRecord,
}

impl Hold {
    /// The locks that are there now, which the next attempt then knows for certain.
    fn locks(&mut self) -> Vec<LockFile> {
        let locks = self.paths.locks();
        self.record.note_held(&locks);
        locks
    }

    /// See [`HeldBranch::release`].
    fn release(self) -> anyhow::Result<()> {
        let Self { branch, record, .. } = self;
        let released = branch.release();
        drop(record);
        released
    }
}

impl Step {
    fn find(repo: &Path, branch: &str) -> anyhow::Result<Result<Self, FastForward>> {
        Position::of(repo, branch)?.step(repo)
    }

    fn command(&self, place: &Path, args: &[&str]) -> Command {
        let settings = self.settings.iter().map(String::as_str);
        command(
            place,
            &settings.chain(args.iter().copied()).collect::<Vec<_>>(),
        )
    }

    /// Change the files and the index from one commit to the other. Git first looks whether
    /// this would overwrite any changes, and then does nothing.
    fn write_files(&self, checkout: &Path) -> Command {
        let read = ["read-tree", "-m", "-u", "--no-recurse-submodules"];
        self.command(checkout, &[&read[..], &[&self.old, &self.new]].concat())
    }

    /// An empty one for each checkout, for what [`Self::rehearse`] writes. They are among the
    /// objects, on the same disk as the checkouts if nobody has separated them.
    fn directories(&self) -> anyhow::Result<Vec<Temporary>> {
        let checkouts = self.checkouts.iter();
        checkouts
            .map(|_| directory_in(&objects_of(&self.repo)?))
            .collect()
    }

    /// Write the files that are new to these `directories`, to see whether that works. If it
    /// then fails in the checkout after all, they tell what has come from Git, see [`WRITTEN`].
    /// So for a moment these files need room twice.
    ///
    /// A filter can fail in the middle, such as that of Git LFS when it cannot get a file.
    /// In the checkout, Git would leave behind what it has written until then.
    fn rehearse(&self, directories: &[Temporary]) -> anyhow::Result<()> {
        for (checkout, directory) in self.checkouts.iter().zip(directories) {
            let files = directory.path().join(WRITTEN);
            fs::create_dir(&files).with_context(|| format!("create {}", files.display()))?;
            let begin = self.command(checkout, &["read-tree", &self.old]);
            for command in [begin, self.write_files(checkout)] {
                let mut command = elsewhere(command, directory.path(), &files);
                directory.share_with(&mut command);
                run(&mut command)?;
            }
        }
        Ok(())
    }

    /// Write these files of the old commit once more, to the directory `to`. It returns whether
    /// that has worked. `directory` is the temporary one of the checkout.
    fn write_old(
        &self,
        checkout: &Path,
        directory: &Temporary,
        paths: &[&Path],
        to: &Path,
    ) -> bool {
        let begin = self.command(checkout, &["read-tree", &self.old]);
        let mut begin = elsewhere(begin, directory.path(), to);
        directory.share_with(&mut begin);
        if run(&mut begin).is_err() {
            return false;
        }
        paths.chunks(500).all(|some| {
            let mut write = self.command(checkout, &["checkout-index", "--"]);
            write.args(some);
            let mut write = elsewhere(write, directory.path(), to);
            directory.share_with(&mut write);
            run(&mut write).is_ok()
        })
    }

    /// Do it, or leave everything as it is. [`Self::rehearse`] has filled the `directories`.
    ///
    /// `git merge --ff-only` moves the branch last. A commit that the human makes just before
    /// that would contain the new files as if they were theirs, and one that they make while
    /// the files are written would leave a checkout that does not fit its branch. So here
    /// nobody can move the branch from before the first file until after the last one: Git
    /// refuses their commit, and what they have staged stays staged.
    ///
    /// If the process is killed at any moment, [`recover`] can tell from the [`Record`]s what has
    /// to be put back, and removes the locks.
    fn take(&self, directories: &[Temporary]) -> Result<(), Failure> {
        // Before Git writes any file: what a half-written checkout needs is told by the old
        // files, not by what is there after it failed.
        let needed = room::needed_by_disk(self, directories);
        let mut branch = self.hold_branch(limit())?;
        if on_branch(worktrees(&self.repo)?, &self.reference) != self.checkouts {
            return Err(anyhow!("somebody is switching to {} now", self.reference).into());
        }
        for git_dir in &self.git_dirs {
            HeldIndex::check_free(git_dir)?;
        }
        let locks = branch.locks();
        let paths = (&self.changed[..], &self.added[..]);
        let mut begun = Vec::new();
        let places = self.checkouts.iter().zip(&self.git_dirs);
        for ((checkout, git_dir), directory) in places.zip(directories) {
            let finished = begun.len();
            // Git does not refuse to overwrite files that it ignores, so look once more.
            let free = in_the_way(checkout, &self.added).and_then(|files| {
                if files.is_empty() {
                    return Ok(());
                }
                Err(anyhow!("{} would be overwritten", list(&files)))
            });
            let files = OldFiles::look(checkout, paths, directory.path());
            let record = free.and_then(|()| Record::begin(git_dir, self, &files, &locks));
            let record =
                record.map_err(|error| self.put_back(&begun, finished, error, directories))?;
            let written = self.write(checkout, &record);
            begun.push(Begun { files, record });
            written.map_err(|error| {
                let error =
                    room::explain_write(error, self, checkout, directory, directories, &needed);
                self.put_back(&begun, finished, write_failed(error), directories)
            })?;
        }
        if let Err(error) = branch.release() {
            self.settle(&begun, error, directories)?;
        }
        for (checkout, git_dir) in self.checkouts.iter().zip(&self.git_dirs) {
            remove_other_notes(checkout, git_dir, &self.new);
        }
        Ok(())
    }

    /// Write the files and the index of one checkout.
    fn write(&self, checkout: &Path, record: &Record) -> anyhow::Result<()> {
        let index = HeldIndex::take(record.mark())?;
        // Otherwise Git takes a file that was only touched for one with changes.
        let refresh = ["update-index", "-q", "--ignore-submodules", "--refresh"];
        run(self
            .command(checkout, &refresh)
            .env("GIT_INDEX_FILE", index.own()))?;
        let mut write = self.write_files(checkout);
        record.run_writer(write.env("GIT_INDEX_FILE", index.own()))?;
        index.install()?;
        record.note_written()
    }

    /// Where Git locks the branch. `common` is the directory that it keeps for the repository.
    fn lock_paths(&self, common: &Path) -> LockPaths {
        // The first one is where `hold_branch` runs Git.
        let git_dir = self.git_dirs.first();
        let directories =
            BTreeSet::from_iter(git_dir.map(PathBuf::as_path).into_iter().chain([common]));
        LockPaths {
            branch: common.join(format!("{}.lock", self.reference)),
            head: git_dir.map(|it| it.join("HEAD.lock")),
            tables: directories
                .into_iter()
                .map(|it| it.join("reftable/tables.list.lock"))
                .collect(),
        }
    }

    /// Fails if the branch is not at the old commit any more, or if Git is stuck for longer than
    /// `limit`.
    fn hold_branch(&self, limit: Duration) -> anyhow::Result<Hold> {
        let mut hold = self.begin_to_hold(limit)?;
        hold.branch.wait_for_the_locks()?;
        Ok(hold)
    }

    /// The same without waiting for Git, see [`HeldBranch::begin`].
    fn begin_to_hold(&self, limit: Duration) -> anyhow::Result<Hold> {
        // In a checkout that is on the branch, Git also writes the log of its HEAD, and
        // nobody can switch it to another branch until then.
        let place = self.checkouts.first().unwrap_or(&self.repo);
        let update = [
            "update-ref",
            "-m",
            "fast-forwarded through the hub",
            "--stdin",
        ];
        let update = self.command(place, &update);
        let common = git_directory(&self.repo, "--git-common-dir")?;
        let paths = self.lock_paths(&common);
        let record = LockRecord::begin(&common, paths.clone(), &self.new)?;
        let branch = HeldBranch::begin(limit, update, &self.reference, [&self.old, &self.new])?;
        Ok(Hold {
            branch,
            paths,
            record,
        })
    }

    /// Decide what becomes of the new files after the `error` of [`HeldBranch::release`]. It
    /// succeeds if they are to stay because the branch has got the new commit.
    ///
    /// Git may have moved the branch and then not said so. And nobody holds it any more, so by
    /// now somebody else may have moved it as well. Only where it was do the old files fit:
    /// anywhere else they would look like changes of the human. So it is held once more while
    /// they are written. If that is not possible within [`AGAIN`], they are written all the same,
    /// unless the branch has moved by then.
    fn settle(
        &self,
        begun: &[Begun<'_>],
        error: anyhow::Error,
        directories: &[Temporary],
    ) -> Result<(), Failure> {
        let commit = format!("{}^{{commit}}", self.reference);
        let find = || git(&self.repo, &["rev-parse", "--verify", &commit]).map(|at| line_of(&at));
        let has_new = |at: &str| branch_is_merged(&self.repo, &self.new, at).unwrap_or(false);
        let mut at = find();
        let mut held = None;
        let deadline = Instant::now() + limit().min(AGAIN);
        // Without new files, there is nothing to put back.
        while !begun.is_empty() && held.is_none() && at.as_ref().is_ok_and(|at| *at == self.old) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let hold = self.begin_to_hold(left).and_then(|mut hold| {
                match hold.branch.wait_for_the_locks() {
                    // It is stuck. To end it can take a minute, and the files come first.
                    Err(error) if !error.is::<NoAnswer>() => Err(error),
                    _ => Ok(hold),
                }
            });
            match hold {
                Ok(hold) => held = Some(hold),
                // Somebody is moving it just now.
                Err(_) => thread::sleep(PAUSE),
            }
            at = find();
        }
        let (place, at) = match at {
            Ok(at) if at == self.old => {
                let failure = self.put_back(begun, begun.len(), error, directories);
                drop(held);
                return Err(failure);
            }
            Ok(at) if at == self.new || has_new(&at) => return Ok(()),
            Ok(at) => (format!("{} is at {} now", self.reference, &at[..12]), at),
            Err(unknown) => {
                let place = format!("cannot tell where {} is now ({unknown:#})", self.reference);
                (place, self.old.clone())
            }
        };
        if begun.is_empty() {
            return Err(Failure::Refused(error.context(place)));
        }
        // If the branch is still there the next time, they are no changes of the human either.
        // Only what Git has written: what the human has changed since then stays theirs.
        for (Begun { files, .. }, git_dir) in begun.iter().zip(&self.git_dirs) {
            let paths = files.as_written();
            if paths.is_empty() {
                continue;
            }
            let reason = Reason::HalfWritten {
                checkout: files.checkout().to_path_buf(),
                files: paths,
                note: note_in(git_dir, &at),
            };
            reason.note_again();
        }
        Err(Failure::Left(error.context(format!(
            "{place}, so the files of {} stay in {}",
            &self.new[..12],
            list(&self.checkouts)
        ))))
    }

    /// Put back what was in these checkouts, after the `error`. In the first ones, as many as
    /// are `finished`, Git has also written the index.
    fn put_back(
        &self,
        begun: &[Begun<'_>],
        finished: usize,
        error: anyhow::Error,
        directories: &[Temporary],
    ) -> Failure {
        let mut has_changed = false;
        let mut left = Vec::new();
        for (index, Begun { files, record }) in begun.iter().enumerate() {
            record.note_failed();
            let checkout = files.checkout();
            let is_finished = index < finished;
            let result = if is_finished && self.put_back_index(checkout, record).is_err() {
                // The files fit the index as they are.
                PutBack {
                    has_changed: true,
                    left: files.paths(),
                }
            } else {
                self.put_back_files(files, &directories[index], record)
            };
            has_changed |= result.has_changed;
            if !result.left.is_empty() {
                left.push(Reason::HalfWritten {
                    checkout: checkout.to_path_buf(),
                    files: result.left,
                    note: note_in(&self.git_dirs[index], &self.old),
                });
            }
        }
        if left.is_empty() {
            return if has_changed {
                Failure::PutBack(error)
            } else {
                Failure::Refused(error)
            };
        }
        left.iter().for_each(Reason::note_again);
        let left: Vec<String> = left.iter().map(Reason::to_string).collect();
        Failure::Left(error.context(FilesLeft(left.join("; "))))
    }

    fn put_back_files(
        &self,
        files: &OldFiles<'_>,
        directory: &Temporary,
        record: &Record,
    ) -> PutBack {
        files.put_back(
            |paths, to| self.write_old(files.checkout(), directory, paths, to),
            |path| record.note_back(path),
        )
    }

    /// Only the index. Git refuses if the human has staged one of the files in the meantime, and
    /// keeps what else they have staged.
    fn put_back_index(&self, checkout: &Path, record: &Record) -> anyhow::Result<()> {
        let index = once_free(|| HeldIndex::take(record.mark()))?;
        self.read_old_index(checkout, &index)?;
        index.install()
    }

    /// It makes no difference if it is that of the old commit already.
    fn read_old_index(&self, checkout: &Path, index: &HeldIndex) -> anyhow::Result<()> {
        let read = ["read-tree", "-i", "-m", &self.new, &self.old];
        let mut read = self.command(checkout, &read);
        run(read.env("GIT_INDEX_FILE", index.own())).map(|_| ())
    }
}

/// What `act` returns once nobody else is in the way any more, or after two seconds. But a Git
/// that is stuck has taken long enough.
fn once_free<T>(act: impl Fn() -> anyhow::Result<T>) -> anyhow::Result<T> {
    let mut attempt = 1;
    loop {
        match act() {
            Err(error) if attempt < ATTEMPTS && !error.is::<NoAnswer>() => thread::sleep(PAUSE),
            outcome => return outcome,
        }
        attempt += 1;
    }
}

/// The same command with an index of its own in `directory`, and with the files in `files`
/// instead of the checkout. There Git also looks for the attributes, and then in that index.
fn elsewhere(mut command: Command, directory: &Path, files: &Path) -> Command {
    command.env("GIT_INDEX_FILE", directory.join("index"));
    command.env("GIT_WORK_TREE", files);
    command
}

fn run(command: &mut Command) -> anyhow::Result<Vec<u8>> {
    let output = process::output(command);
    finished(command, output)
}

/// How many commits `git rev-list` finds with these arguments.
pub(super) fn count(repo: &Path, commits: &[&str]) -> anyhow::Result<usize> {
    let count = git(repo, &[&["rev-list", "--count"], commits].concat())?;
    let count = line_of(&count);
    count.parse().with_context(|| format!("count {count}"))
}

/// A checkout of the repository, be it the main one or a linked worktree.
#[derive(Debug)]
struct Worktree {
    path: PathBuf,
    /// The full name of its branch. A checkout has none during a rebase.
    branch: Option<String>,
    is_locked: bool,
}

fn worktrees(repo: &Path) -> anyhow::Result<Vec<Worktree>> {
    let listing = git(repo, &["worktree", "list", "--porcelain"])?;
    let mut worktrees: Vec<Worktree> = Vec::new();
    for line in listing.split(|byte| *byte == b'\n') {
        if let Some(path) = line.strip_prefix(b"worktree ") {
            worktrees.push(Worktree {
                path: PathBuf::from(OsStr::from_bytes(path)),
                branch: None,
                is_locked: false,
            });
        } else if let Some(worktree) = worktrees.last_mut() {
            if let Some(branch) = line.strip_prefix(b"branch ") {
                worktree.branch = Some(String::from_utf8_lossy(branch).into_owned());
            }
            worktree.is_locked |= line.starts_with(b"locked");
        }
    }
    // Git also lists those whose directory was deleted. One that is locked may be on a
    // drive that comes back. If that is on the branch, Git fails there, and the branch stays.
    worktrees.retain(|it| {
        let is_locked = || it.is_locked || is_locked(repo, &it.path);
        it.path.is_dir() || (it.branch.is_some() && is_locked())
    });
    Ok(worktrees)
}

/// Whether the linked worktree at `path` is locked. Git before 2.31 does not list that, but the
/// file has always been there.
fn is_locked(repo: &Path, path: &Path) -> bool {
    let Ok(directory) = git(repo, &["rev-parse", "--git-common-dir"]) else {
        return false;
    };
    let directory = OsStr::from_bytes(directory.strip_suffix(b"\n").unwrap_or(&directory));
    let all = fs::read_dir(repo.join(directory).join("worktrees"));
    let mut all = all.into_iter().flatten().flatten().map(|it| it.path());
    let file = path.join(".git");
    all.any(|own| {
        let belongs_to = fs::read(own.join("gitdir")).unwrap_or_default();
        belongs_to.trim_ascii_end() == file.as_os_str().as_bytes() && own.join("locked").exists()
    })
}

fn on_branch(worktrees: Vec<Worktree>, reference: &str) -> Vec<PathBuf> {
    let on_branch = worktrees
        .into_iter()
        .filter(|worktree| worktree.branch.as_deref() == Some(reference));
    on_branch.map(|worktree| worktree.path).collect()
}

/// Whether a rebase of the branch `reference` is not finished in one of the checkouts, which has
/// no branch until then.
pub(super) fn is_being_rebased(repo: &Path, reference: &str) -> anyhow::Result<bool> {
    for worktree in worktrees(repo)? {
        if worktree.branch.is_none() && is_unfinished(&worktree.git_dir()?, false, reference) {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Worktree {
    /// Where Git keeps what belongs to this checkout alone.
    fn git_dir(&self) -> anyhow::Result<PathBuf> {
        git_directory(&self.path, "--absolute-git-dir")
    }
}

/// The directory that `git rev-parse` prints with this `option` in `place`.
fn git_directory(place: &Path, option: &str) -> anyhow::Result<PathBuf> {
    let directory = git(place, &["rev-parse", option])?;
    let directory = directory.strip_suffix(b"\n").unwrap_or(&directory);
    Ok(place.join(OsStr::from_bytes(directory)))
}

/// Whether something is going on in a checkout that will end with a commit on the branch. It
/// is on this branch, or on none.
fn is_unfinished(git_dir: &Path, is_on_branch: bool, reference: &str) -> bool {
    if is_on_branch {
        // The fourth one is there for `git am`.
        let states = [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-apply",
            "rebase-merge",
            "sequencer",
        ];
        return states.iter().any(|name| git_dir.join(name).exists());
    }
    // The branches that a rebase moves at its end. The last one is there for `--update-refs`.
    let branches = [
        "rebase-merge/head-name",
        "rebase-apply/head-name",
        "rebase-merge/update-refs",
    ];
    branches.iter().any(|name| {
        let branches = fs::read_to_string(git_dir.join(name)).unwrap_or_default();
        branches.lines().any(|line| line == reference)
    })
}

/// The file in which the paths are listed that could not be put back in a checkout, in the
/// directory that Git keeps for it. It is of no use any more once the branch is at another
/// commit than `old`: what differs then is a change of the human.
fn note_in(git_dir: &Path, old: &str) -> PathBuf {
    git_dir.join(format!("scrum-half-written-{}", &old[..12]))
}

/// The same for the files of [`Reason::Interrupted`].
fn note_of_interruption(git_dir: &Path, old: &str) -> PathBuf {
    git_dir.join(format!("scrum-interrupted-{}", &old[..12]))
}

/// Remove the notes that earlier attempts have left in `git_dir` for commits other than `at`,
/// where the branch is now. A note for `at` stays only if its files still differ, so that it
/// still says what needs the human.
fn remove_other_notes(checkout: &Path, git_dir: &Path, at: &str) {
    room::forget(git_dir);
    let entries = fs::read_dir(git_dir).into_iter().flatten().flatten();
    for entry in entries {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let suffix = name
            .strip_prefix("scrum-half-written-")
            .or_else(|| name.strip_prefix("scrum-interrupted-"));
        let Some(commit) = suffix else {
            continue;
        };
        let path = entry.path();
        let is_current = commit == &at[..at.len().min(12)];
        let is_needed = || {
            let files = listed_in(&path).ok()?;
            match still_differing(checkout, &files) {
                Ok(differing) => Some(!differing.is_empty()),
                Err(_) => None,
            }
        };
        if is_current && is_needed().unwrap_or(true) {
            continue;
        }
        let _ = fs::remove_file(path);
    }
}

/// The same for every checkout that is on `reference`, which is at `at`.
fn remove_notes_in_checkouts(repo: &Path, reference: &str, at: &str) -> anyhow::Result<()> {
    for worktree in worktrees(repo)? {
        if worktree.branch.as_deref() == Some(reference) {
            let git_dir = worktree.git_dir()?;
            remove_other_notes(&worktree.path, &git_dir, at);
        }
    }
    Ok(())
}

/// What `git stash` takes as a name and not as a pattern.
const LITERAL: &[u8] = b":(literal)";

impl Reason {
    /// The code that the protocol of the Hub uses for this reason.
    pub fn code(&self) -> &'static str {
        use crate::domain::not_followed;
        match self {
            Self::NoBranch => not_followed::NO_BRANCH,
            Self::Unfinished { .. } => not_followed::UNFINISHED,
            Self::OwnCommits(_) => not_followed::OWN_COMMITS,
            Self::Rewritten { .. } => not_followed::REWRITTEN,
            Self::UncommittedChanges { .. } => not_followed::UNCOMMITTED_CHANGES,
            Self::UntrackedFiles { .. } => not_followed::UNTRACKED_FILES,
            Self::HalfWritten { .. } | Self::Interrupted { .. } | Self::LostRecord { .. } => {
                not_followed::HALF_WRITTEN
            }
        }
    }

    /// List the files that could not be put back, so that they are not taken for changes of the
    /// human later, and so that Git can read which ones they are.
    fn note_again(&self) {
        if let Self::HalfWritten { files, note, .. } | Self::Interrupted { files, note, .. } = self
        {
            let paths = files.iter().map(|path| path.as_os_str().as_bytes());
            let entries = paths.flat_map(|path| [LITERAL, path, b"\0"]);
            // The error of this attempt names them in any case.
            let _ = fs::write(note, entries.collect::<Vec<_>>().concat());
        }
    }
}

/// Whether an earlier attempt has left files in a checkout that is at the commit `old`. Those that
/// the human has cared for do not count any more. `in_the_way` are files that Git does not track.
fn left_behind(
    checkout: &Path,
    git_dir: &Path,
    old: &str,
    in_the_way: &[PathBuf],
) -> anyhow::Result<Option<Reason>> {
    let note = note_in(git_dir, old);
    let files = still_differing(checkout, &listed_in(&note)?)?;
    let checkout = checkout.to_path_buf();
    if !files.is_empty() {
        return Ok(Some(Reason::HalfWritten {
            checkout,
            files,
            note,
        }));
    }
    let note = note_of_interruption(git_dir, old);
    let files = still_differing(&checkout, &listed_in(&note)?)?;
    if !files.is_empty() {
        return Ok(Some(Reason::Interrupted {
            checkout,
            files,
            note,
        }));
    }
    // If it could be read, `recover` has removed it.
    let record = record_in(git_dir);
    Ok(record.exists().then(|| Reason::LostRecord {
        checkout,
        files: in_the_way.to_vec(),
        record,
    }))
}

/// The files that [`Reason::note_again`] has written to `note`.
fn listed_in(note: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let listed = match fs::read(note) {
        Ok(listed) => listed,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| format!("read {}", note.display())),
    };
    let listed = listed.split(|byte| *byte == 0);
    let listed = listed.filter_map(|entry| entry.strip_prefix(LITERAL));
    Ok(listed
        .map(|path| PathBuf::from(OsStr::from_bytes(path)))
        .collect())
}

/// Which of these files are not as they are in the commit of the checkout.
fn still_differing(checkout: &Path, listed: &[PathBuf]) -> anyhow::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for some in listed.chunks(500) {
        let status = [
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "--untracked-files=all",
            "--ignored",
            "--",
        ];
        let mut status = command(checkout, &read_only(&status));
        status.args(some.iter().map(|path| pattern(":(literal)", path)));
        // There are two letters and a space before each path.
        let status = run(&mut status)?;
        let differing = status.split(|byte| *byte == 0);
        let differing = differing.filter_map(|entry| Some(OsStr::from_bytes(entry.get(3..)?)));
        let differing: HashSet<&OsStr> = differing.collect();
        let still = some.iter().filter(|it| differing.contains(it.as_os_str()));
        files.extend(still.cloned());
    }
    Ok(files)
}

fn pattern(kind: &str, path: &Path) -> OsString {
    let mut pattern = OsString::from(kind);
    pattern.push(path);
    pattern
}

/// Git, without locking the index: the human may need it at the same moment. What reads the
/// index would also run a hook that the human has set for `core.fsmonitor`.
fn read_only<'a>(args: &[&'a str]) -> Vec<&'a str> {
    [&["-c", "core.fsmonitor=false", "--no-optional-locks"], args].concat()
}

/// Whether files that Git tracks in the checkout differ from its commit.
fn has_changes(checkout: &Path) -> anyhow::Result<bool> {
    let status = [
        "status",
        "--porcelain=v2",
        "--untracked-files=no",
        "--ignore-submodules=dirty",
    ];
    let status = git(checkout, &read_only(&status))?;
    // A submodule is on another commit than it should be. A fast-forward leaves it alone, so
    // each one that brings a new commit for it ends like this.
    let is_submodule = |line: &[u8]| line.starts_with(b"1 .M S");
    Ok(status
        .split(|byte| *byte == b'\n')
        // The settings of the user can add headings.
        .filter(|line| !line.is_empty() && !line.starts_with(b"#"))
        .any(|line| !is_submodule(line)))
}

/// Which of the `changed` files differ in the checkout although `git status` does not say so,
/// because the human has set `--skip-worktree` or `--assume-unchanged` for them.
///
/// Git refuses to overwrite them, but it would bring back one that they have deleted. It goes
/// by the date and the size, and does so here: otherwise the reason would only be an error.
fn hidden_changes(checkout: &Path, changed: &[PathBuf]) -> anyhow::Result<Vec<PathBuf>> {
    let changed: HashSet<&OsStr> = changed.iter().map(|path| path.as_os_str()).collect();
    let listing = git(checkout, &read_only(&["ls-files", "-v", "-z"]))?;
    let mut files = Vec::new();
    let mut are_missing = Vec::new();
    for entry in listing.split(|byte| *byte == 0) {
        let [mark, b' ', path @ ..] = entry else {
            continue;
        };
        // The letter is small for `--assume-unchanged`.
        let is_skipped = matches!(mark, b'S' | b's');
        let path = OsStr::from_bytes(path);
        if (is_skipped || mark.is_ascii_lowercase()) && changed.contains(path) {
            let path = PathBuf::from(path);
            if is_skipped && taken_place(checkout, &path).is_none() {
                are_missing.push(path);
            } else {
                files.push(path);
            }
        }
    }
    // In a sparse checkout they are missing because the human wants only some of the files.
    let is_sparse = || {
        let setting = ["config", "--type=bool", "--get", "core.sparseCheckout"];
        git(checkout, &setting).is_ok_and(|it| line_of(&it) == "true")
    };
    if !are_missing.is_empty() && !is_sparse() {
        files.extend(are_missing);
    }
    if files.is_empty() {
        return Ok(files);
    }

    // An index in which nothing is hidden. The one of the human stays as it is.
    let index = git(checkout, &["rev-parse", "--git-path", "index"])?;
    let index = checkout.join(OsStr::from_bytes(
        index.strip_suffix(b"\n").unwrap_or(&index),
    ));
    let own = tempfile::tempdir().context("create a directory")?;
    let copy = own.path().join("index");
    copy_index(&index, &copy).with_context(|| format!("copy {}", index.display()))?;
    let mut settings = without_hooks(checkout);
    let more = ["core.fsmonitor=false", "core.splitIndex=false"];
    settings.extend(
        more.iter()
            .flat_map(|it| ["-c".to_string(), it.to_string()]),
    );
    let ask = |args: &[&str], paths: &[PathBuf]| {
        let settings = settings.iter().map(String::as_str);
        let args: Vec<&str> = settings.chain(args.iter().copied()).collect();
        run(command(checkout, &args)
            .args(paths)
            .env("GIT_INDEX_FILE", &copy))
    };
    for show in ["--no-assume-unchanged", "--no-skip-worktree"] {
        for some in files.chunks(500) {
            ask(&["update-index", show, "--"], some)?;
        }
    }
    let differing = paths(&ask(&["diff-files", "--name-only", "-z"], &[])?);
    let differing: HashSet<PathBuf> = differing.into_iter().collect();
    files.retain(|path| differing.contains(path));
    Ok(files)
}

/// What Git does not track in `checkout`, but would have to make room for the `added` files.
fn in_the_way(checkout: &Path, added: &[PathBuf]) -> anyhow::Result<Vec<PathBuf>> {
    let taken = added.iter().filter_map(|path| taken_place(checkout, path));
    let taken: Vec<&Path> = BTreeSet::from_iter(taken).into_iter().collect();
    let mut files = Vec::new();
    // Most of the time there is nothing to ask. There is a limit for the arguments.
    for places in taken.chunks(500) {
        // Without a further option, this also lists what Git ignores.
        let mut others = command(checkout, &read_only(&["ls-files", "--others", "-z", "--"]));
        // On a disk where `a` and `A` are the same file, it can have the other name.
        others.args(
            places
                .iter()
                .map(|place| pattern(":(literal,icase)", place)),
        );
        files.extend(paths(&run(&mut others)?));
    }
    Ok(files)
}

/// The paths in the output of a Git command with `-z`.
fn paths(output: &[u8]) -> Vec<PathBuf> {
    output
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| PathBuf::from(OsStr::from_bytes(path)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::{Barrier, LazyLock};
    use std::time::UNIX_EPOCH;

    use crate::service::bundle::tests::{commit, everything_in, git, identify, path};
    use crate::service::bundle::{Bundle, Destination, Packed, directory_in, pack, receive};
    use crate::service::held_branch::tests::{OtherGit, use_an_old_git, use_git};
    use crate::test_fake::write_fake;
    use crate::test_script::{while_test_runs, write_script};
    use crate::test_template::Template;

    /// The Main Machine, and another one whose `main` is to follow the one there.
    pub(super) struct Machines {
        pub(super) dir: tempfile::TempDir,
        pub(super) main_machine: PathBuf,
        pub(super) here: PathBuf,
        pub(super) first: String,
    }

    impl Machines {
        pub(super) fn new() -> Self {
            /// Both repositories, and the first commit.
            static NEW: LazyLock<(Template, String)> = LazyLock::new(|| {
                let (dir, root) = Machines::place();
                let first = Machines::make(&root);
                let both = Template::of(&root);
                drop(dir);
                (both, first)
            });
            let (dir, root) = Self::place();
            let (both, first) = &*NEW;
            both.write_to(&root);
            let [main_machine, here] = Self::repositories(&root);
            // The Main Machine needs it only once it commits, which does it as well. Until then,
            // its files stay those of the template, see `merge_there`.
            git(&here, &["update-index", "-q", "--refresh"]);
            Self {
                dir,
                main_machine,
                here,
                first: first.clone(),
            }
        }

        fn place() -> (tempfile::TempDir, PathBuf) {
            let dir = tempfile::tempdir().expect("tempdir");
            // Git resolves links in the paths that it lists.
            let root = dir.path().canonicalize().expect("path");
            (dir, root)
        }

        fn repositories(root: &Path) -> [PathBuf; 2] {
            ["main-machine", "here"].map(|name| root.join(name))
        }

        /// Have Git make both repositories in `root`. Returns the commit that they are at.
        fn make(root: &Path) -> String {
            let [main_machine, here] = Self::repositories(root);
            git(root, &["init", "-q", "-b", "main", path(&main_machine)]);
            identify(&main_machine);
            fs::write(main_machine.join(".gitignore"), "*.log\n").expect("write");
            git(&main_machine, &["add", ".gitignore"]);
            commit(&main_machine, "goes");
            let first = commit(&main_machine, "first");
            git(root, &["clone", "-q", path(&main_machine), path(&here)]);
            identify(&here);
            first
        }

        pub(super) fn file(&self, name: &str) -> PathBuf {
            self.main_machine.with_file_name(name)
        }

        /// Pass on what `main` has on the Main Machine.
        pub(super) fn send(&self) -> String {
            let packed = self.pack();
            self.receive(&packed)
        }

        fn pack(&self) -> Packed {
            let theirs = [self.first.clone()];
            pack(&self.main_machine, "main", &theirs, &self.file("bundle")).expect("pack")
        }

        fn receive(&self, packed: &Packed) -> String {
            let file = self.file("bundle");
            let bundle = packed.sha256.as_deref().map(|sha256| Bundle {
                file: &file,
                sha256,
            });
            let to = Destination::Branch("main");
            receive(&self.here, bundle, &packed.commit, to).expect("receive");
            packed.commit.clone()
        }

        /// Two commits on the Main Machine that change, add, move and delete files.
        pub(super) fn merge_there(&self) -> String {
            /// The Main Machine before and after that, and what it sends then.
            static MERGED: LazyLock<([Template; 2], Packed, Vec<u8>)> = LazyLock::new(|| {
                let machines = Machines::new();
                let there = &machines.main_machine;
                let before = Template::of(there);
                machines.commit_there();
                let packed = machines.pack();
                let sent = fs::read(machines.file("bundle")).expect("read");
                ([before, Template::of(there)], packed, sent)
            });
            let there = &self.main_machine;
            let ([before, after], packed, sent) = &*MERGED;
            if !before.is_in(there) {
                // The test has done something there.
                self.commit_there();
                return self.send();
            }
            fs::remove_dir_all(there).expect("remove");
            after.write_to(there);
            git(there, &["update-index", "-q", "--refresh"]);
            fs::write(self.file("bundle"), sent).expect("write");
            self.receive(packed)
        }

        fn commit_there(&self) {
            let there = &self.main_machine;
            fs::write(there.join("first"), "changed there").expect("write");
            fs::create_dir(there.join("directory")).expect("mkdir");
            fs::write(there.join("directory/[new].log"), "new there").expect("write");
            write_script(there.join("script"), "#!/bin/sh\n");
            git(there, &["add", "--force", "."]);
            git(there, &["commit", "-q", "-m", "second"]);
            git(there, &["rm", "-q", "goes"]);
            commit(there, "third");
        }

        /// One commit there that changes and adds files, with what is staged already.
        pub(super) fn merge_there_without_goes(&self) -> String {
            let there = &self.main_machine;
            fs::write(there.join("first"), "changed there").expect("write");
            fs::write(there.join("third"), "new there").expect("write");
            git(there, &["add", "."]);
            git(there, &["commit", "-q", "-m", "second"]);
            self.send()
        }

        /// A checkout of `main` here in another directory. The main one is on `mine` then.
        pub(super) fn worktree(&self) -> PathBuf {
            let worktree = self.file("worktree");
            git(&self.here, &["switch", "-q", "-c", "mine"]);
            git(
                &self.here,
                &["worktree", "add", "-q", path(&worktree), "main"],
            );
            worktree
        }

        /// The checkout of `main` here.
        pub(super) fn checkout(&self, in_worktree: bool) -> PathBuf {
            if in_worktree {
                self.worktree()
            } else {
                self.here.clone()
            }
        }

        pub(super) fn follow(&self) -> FastForward {
            fast_forward(&self.here, "main").expect("fast-forward")
        }
    }

    /// As [`fast_forward`] does it.
    fn take(step: &Step) -> Result<(), Failure> {
        let directories = step.directories()?;
        step.rehearse(&directories)?;
        room::check(step, &directories)?;
        step.take(&directories)
    }

    pub(super) fn at(repo: &Path, reference: &str) -> String {
        git(repo, &["rev-parse", "--verify", reference])
    }

    pub(super) fn status(checkout: &Path) -> String {
        git(
            checkout,
            &["status", "--porcelain", "--untracked-files=all"],
        )
    }

    /// What a checkout contains for the human: every file, what is staged, and where it is.
    pub(super) fn state(checkout: &Path) -> impl PartialEq + std::fmt::Debug + use<> {
        let mut files = everything_in(checkout);
        files.retain(|file, _| !file.starts_with(checkout.join(".git")));
        (
            files,
            git(checkout, &["ls-files", "--stage", "-v"]),
            status(checkout),
            git(checkout, &["for-each-ref", "refs/heads"]),
            git(checkout, &["rev-parse", "--symbolic-full-name", "HEAD"]),
        )
    }

    /// The branch stays, and so does everything in `checkout`. Also if it is tried again.
    pub(super) fn assert_stays(
        machines: &Machines,
        checkout: &Path,
        reason: &Reason,
        behind: usize,
    ) {
        let before = state(checkout);
        let expected = FastForward::Stayed {
            reason: reason.clone(),
            behind,
        };
        for _ in 0..2 {
            assert_eq!(machines.follow(), expected);
            assert_eq!(state(checkout), before, "{reason}");
        }
    }

    #[test]
    fn the_branch_follows_wherever_it_is_checked_out() {
        for place in ["nowhere", "main checkout", "worktree"] {
            let machines = Machines::new();
            let here = &machines.here;
            let (checkout, other) = match place {
                "nowhere" => {
                    git(here, &["switch", "-q", "-c", "mine"]);
                    (None, Some(here.clone()))
                }
                "main checkout" => (Some(here.clone()), None),
                _ => (Some(machines.worktree()), Some(here.clone())),
            };
            if let Some(other) = &other {
                fs::write(other.join("first"), "my change").expect("write");
                git(other, &["add", "first"]);
            }
            let untouched = other.as_ref().map(|other| git(other, &["diff", "HEAD"]));
            // An untracked file does no harm, and neither does a new date.
            if let Some(checkout) = &checkout {
                let first = fs::File::options().write(true).open(checkout.join("first"));
                let touched = first.and_then(|file| file.set_modified(UNIX_EPOCH));
                touched.expect("touch");
                fs::write(checkout.join("notes.log"), "mine").expect("write");
            }
            let new = machines.merge_there();

            assert_eq!(machines.follow(), FastForward::Advanced(2), "{place}");

            assert_eq!(at(here, "refs/heads/main"), new);
            if let Some(checkout) = &checkout {
                assert_eq!(status(checkout), "", "{place}");
                assert_eq!(at(checkout, "HEAD"), new);
                let branch = git(checkout, &["symbolic-ref", "HEAD"]);
                assert_eq!(branch, "refs/heads/main");
                let read = |name: &str| fs::read_to_string(checkout.join(name)).ok();
                assert_eq!(read("first").as_deref(), Some("changed there"));
                let added = read("directory/[new].log");
                assert_eq!(added.as_deref(), Some("new there"));
                assert_eq!(read("goes"), None);
                assert_eq!(read("notes.log").as_deref(), Some("mine"));
                let log = git(checkout, &["log", "-g", "-1", "--format=%H %gs", "HEAD"]);
                assert_eq!(log, format!("{new} fast-forwarded through the hub"));
            }
            if let Some(other) = &other {
                assert_eq!(Some(git(other, &["diff", "HEAD"])), untouched);
                assert_eq!(at(other, "HEAD"), machines.first);
            }

            // The same once more.
            let before = everything_in(machines.dir.path());
            assert_eq!(machines.follow(), FastForward::Unchanged);
            let after = everything_in(machines.dir.path());
            assert!(after == before, "{place}: something was written");
        }
    }

    #[test]
    fn a_checkout_with_uncommitted_changes_stays_as_it_is() {
        type Change = fn(&Path);
        let changes: [(&str, Change); 4] = [
            ("a file that also changed there", |checkout| {
                fs::write(checkout.join("first"), "mine").expect("write");
            }),
            ("a file that did not change there", |checkout| {
                fs::write(checkout.join(".gitignore"), "mine").expect("write");
            }),
            ("only staged", |checkout| {
                fs::write(checkout.join("staged"), "mine").expect("write");
                git(checkout, &["add", "staged"]);
            }),
            ("a deleted file", |checkout| {
                fs::remove_file(checkout.join("first")).expect("remove");
            }),
        ];
        for (index, (name, change)) in changes.into_iter().enumerate() {
            let machines = Machines::new();
            let checkout = machines.checkout(index % 2 == 1);
            machines.merge_there();
            change(&checkout);

            let reason = Reason::UncommittedChanges {
                checkout: checkout.clone(),
                hidden: Vec::new(),
            };
            assert_stays(&machines, &checkout, &reason, 2);
            let text = reason.to_string();
            assert!(text.contains(path(&checkout)), "{name}: {text}");
        }
    }

    #[test]
    fn an_untracked_file_is_not_overwritten_even_if_git_ignores_it() {
        let machines = Machines::new();
        let here = &machines.here;
        machines.merge_there();
        let stays = |file: &str| {
            let reason = Reason::UntrackedFiles {
                checkout: here.clone(),
                files: vec![file.into()],
            };
            assert_stays(&machines, here, &reason, 2);
            assert!(reason.to_string().contains(file), "{reason}");
        };

        fs::write(here.join("third"), "mine").expect("write");
        stays("third");
        fs::remove_file(here.join("third")).expect("remove");
        // In place of a directory.
        fs::write(here.join("directory"), "mine").expect("write");
        stays("directory");
        fs::remove_file(here.join("directory")).expect("remove");
        // Ignored.
        fs::create_dir(here.join("directory")).expect("mkdir");
        fs::write(here.join("directory/[new].log"), "mine").expect("write");
        stays("directory/[new].log");
        fs::remove_file(here.join("directory/[new].log")).expect("remove");
        // A directory in place of a file, with an ignored file in it.
        fs::create_dir(here.join("third")).expect("mkdir");
        fs::write(here.join("third/my.log"), "mine").expect("write");
        stays("third/my.log");
        fs::remove_file(here.join("third/my.log")).expect("remove");

        // What is left are empty directories and files that are in nobody's way.
        fs::write(here.join("directory/n.log"), "mine").expect("write");
        assert_eq!(machines.follow(), FastForward::Advanced(2));
        assert_eq!(status(here), "");
        assert!(here.join("directory/n.log").exists());
    }

    #[test]
    fn a_name_that_changes_only_its_case_is_no_untracked_file() {
        let machines = Machines::new();
        let (there, here) = (&machines.main_machine, &machines.here);
        git(there, &["mv", "first", "First"]);
        fs::write(there.join("Local.log"), "there").expect("write");
        git(there, &["add", "--force", "Local.log"]);
        git(there, &["commit", "-q", "-m", "rename"]);
        machines.send();
        fs::write(here.join("local.log"), "mine").expect("write");

        let outcome = machines.follow();

        // On such a disk this is the file that would be written.
        if here.join("LOCAL.LOG").exists() {
            let reason = Reason::UntrackedFiles {
                checkout: here.clone(),
                files: vec!["local.log".into()],
            };
            assert_eq!(outcome, FastForward::Stayed { reason, behind: 1 });
            let kept = fs::read_to_string(here.join("local.log")).expect("read");
            assert_eq!(kept, "mine");
            fs::remove_file(here.join("local.log")).expect("remove");
            assert_eq!(machines.follow(), FastForward::Advanced(1));
        } else {
            assert_eq!(outcome, FastForward::Advanced(1));
        }
        assert_eq!(status(here), "");
        assert!(here.join("First").exists());
    }

    #[test]
    fn own_commits_are_kept() {
        for checked_out in [true, false] {
            let machines = Machines::new();
            let here = &machines.here;
            commit(here, "mine");
            commit(here, "also-mine");
            if !checked_out {
                git(here, &["switch", "-q", "-c", "elsewhere"]);
            }
            let reason = Reason::OwnCommits(2);
            // Nothing new has arrived yet.
            machines.send();
            assert_stays(&machines, here, &reason, 0);
            machines.merge_there();
            assert_stays(&machines, here, &reason, 2);
        }
    }

    #[test]
    fn a_rewritten_history_is_told_from_own_commits() {
        let machines = Machines::new();
        let (there, here) = (&machines.main_machine, &machines.here);
        // Without this, only new logs are written, and `git clone` has made none for it.
        git(here, &["config", "core.logAllRefUpdates", "false"]);
        // The branch here stops in the middle of what arrives at once.
        machines.merge_there();
        git(
            here,
            &["merge", "-q", "--ff-only", "refs/remotes/hub/main~1"],
        );
        git(there, &["reset", "-q", "--hard", &machines.first]);

        // The commits are gone there, and nothing has taken their place.
        machines.send();
        assert_stays(&machines, here, &Reason::Rewritten { own: 0 }, 0);
        commit(there, "instead");
        machines.send();
        assert_stays(&machines, here, &Reason::Rewritten { own: 0 }, 1);
        commit(here, "mine");
        assert_stays(&machines, here, &Reason::Rewritten { own: 1 }, 1);

        // It does no harm to a branch that had not got that far.
        git(here, &["reset", "-q", "--hard", &machines.first]);
        assert_eq!(machines.follow(), FastForward::Advanced(1));
        assert_eq!(status(here), "");
    }

    /// As Git does it by itself after 30 days.
    fn forget_the_log(repo: &Path) {
        git(repo, &["reflog", "expire", "--expire=now", "--all"]);
        let log = ["rev-list", "--walk-reflogs", "refs/remotes/hub/main"];
        assert_eq!(git(repo, &log), "");
    }

    fn kept_commits(repo: &Path) -> Vec<String> {
        let list = ["for-each-ref", "--format=%(objectname)"];
        let list = git(repo, &[&list[..], &["refs/scrum/received/main/"]].concat());
        list.lines().map(str::to_string).collect()
    }

    #[test]
    fn a_rewritten_history_is_still_known_when_git_has_forgotten_it() {
        let machines = Machines::new();
        let (there, here) = (&machines.main_machine, &machines.here);
        machines.merge_there();
        let old = at(here, "refs/remotes/hub/main~1");
        git(here, &["merge", "-q", "--ff-only", &old]);
        assert_eq!(kept_commits(here), [] as [String; 0]);
        git(there, &["reset", "-q", "--hard", &machines.first]);
        commit(there, "instead");
        machines.send();

        // Before anybody has looked at it.
        forget_the_log(here);
        assert_stays(&machines, here, &Reason::Rewritten { own: 0 }, 1);
        commit(here, "mine");
        commit(here, "also-mine");
        assert_stays(&machines, here, &Reason::Rewritten { own: 2 }, 1);

        // Again and again. No more is kept than the branch here needs.
        for name in ["a", "b", "c"] {
            git(there, &["reset", "-q", "--hard", &machines.first]);
            commit(there, name);
            machines.send();
            forget_the_log(here);
            assert_stays(&machines, here, &Reason::Rewritten { own: 2 }, 1);
            assert_eq!(kept_commits(here), [&*old]);
        }

        // They keep their own commits, and nothing of the old history.
        git(here, &["rebase", "-q", "--onto", "hub/main", &old]);
        forget_the_log(here);
        assert_stays(&machines, here, &Reason::OwnCommits(2), 0);
        assert_eq!(kept_commits(here), [] as [String; 0]);
    }

    #[test]
    fn nothing_is_kept_for_a_branch_that_follows_or_is_not_here() {
        let machines = Machines::new();
        let (there, here) = (&machines.main_machine, &machines.here);
        let rewrite = |name: &str| {
            git(there, &["reset", "-q", "--hard", &machines.first]);
            commit(there, name);
            machines.send();
            assert_eq!(kept_commits(here).len(), 1);
        };
        machines.merge_there();
        // It had not got that far.
        rewrite("a");
        // Another branch whose name begins like this one.
        let other = "refs/scrum/received/main/x/";
        let other = format!("{other}{}", machines.first);
        git(here, &["update-ref", &other, &machines.first]);
        assert_eq!(machines.follow(), FastForward::Advanced(1));
        assert_eq!(kept_commits(here), [&*machines.first]);
        git(here, &["update-ref", "-d", &other]);

        git(here, &["switch", "-q", "-c", "mine"]);
        git(here, &["branch", "-q", "-D", "main"]);
        rewrite("b");
        assert_stays(&machines, here, &Reason::NoBranch, 3);
        assert_eq!(kept_commits(here), [] as [String; 0]);
    }

    #[test]
    fn a_branch_that_is_not_here_is_not_created() {
        let machines = Machines::new();
        let here = &machines.here;
        git(here, &["switch", "-q", "-c", "mine"]);
        git(here, &["branch", "-q", "-D", "main"]);
        machines.merge_there();
        // It has nothing of the whole history.
        assert_stays(&machines, here, &Reason::NoBranch, 4);

        // This means a commit, but it is no branch.
        git(here, &["branch", "-q", "main", "mine"]);
        let outcome = fast_forward(here, "main~0").expect("look");
        let reason = Reason::NoBranch;
        assert_eq!(outcome, FastForward::Stayed { reason, behind: 4 });
        assert_eq!(at(here, "main"), machines.first);
    }

    #[test]
    fn a_merge_or_a_rebase_can_be_finished_first() {
        type Begin = fn(&Path);
        let begun: [(&str, Begin); 6] = [
            ("merge", |checkout| {
                // Without a change in the index.
                git(
                    checkout,
                    &["merge", "-q", "--no-commit", "-s", "ours", "side"],
                );
            }),
            ("conflict", |checkout| {
                fails(checkout, &["merge", "-q", "clash"]);
            }),
            ("cherry-pick", |checkout| {
                fails(checkout, &["cherry-pick", "clash"]);
            }),
            ("rebase", |checkout| {
                fails(checkout, &["rebase", "-q", "clash"]);
            }),
            ("rebase with patches", |checkout| {
                fails(checkout, &["rebase", "-q", "--apply", "clash"]);
            }),
            ("rebase of a branch on top", |checkout| {
                git(checkout, &["switch", "-q", "-c", "top"]);
                commit(checkout, "top");
                fails(checkout, &["rebase", "-q", "--update-refs", "clash"]);
            }),
        ];
        // Before version 2.38, Git cannot do the last one.
        let usage = process::output(Command::new("git").args(["rebase", "-h"])).expect("run git");
        let usage = [usage.stdout, usage.stderr].concat();
        let has_all = String::from_utf8_lossy(&usage).contains("update-refs");
        let count = begun.len() - usize::from(!has_all);
        for (index, (name, begin)) in begun.into_iter().take(count).enumerate() {
            let machines = Machines::new();
            let here = &machines.here;
            git(here, &["switch", "-q", "-c", "side"]);
            commit(here, "side");
            git(here, &["switch", "-q", "-c", "clash", "main"]);
            change_first(here, "clash");
            git(here, &["switch", "-q", "main"]);
            change_first(here, "mine");
            let checkout = machines.checkout(index % 2 == 1);
            machines.merge_there();
            begin(&checkout);

            let reason = Reason::Unfinished {
                checkout: checkout.clone(),
            };
            assert_stays(&machines, &checkout, &reason, 2);
            let text = reason.to_string();
            assert!(text.contains(path(&checkout)), "{name}: {text}");
        }
    }

    fn change_first(checkout: &Path, content: &str) {
        fs::write(checkout.join("first"), content).expect("write");
        git(checkout, &["commit", "-q", "-a", "-m", content]);
    }

    fn fails(checkout: &Path, args: &[&str]) {
        let output = process::output(&mut command(checkout, args)).expect("run git");
        assert!(!output.status.success(), "git {args:?} went through");
    }

    /// The rebase of another branch does not touch this one.
    #[test]
    fn a_rebase_of_another_branch_is_in_nobodys_way() {
        let machines = Machines::new();
        let here = &machines.here;
        git(here, &["switch", "-q", "-c", "clash"]);
        change_first(here, "clash");
        git(here, &["switch", "-q", "-c", "mine", "main"]);
        change_first(here, "mine");
        fails(here, &["rebase", "-q", "clash"]);
        let before = status(here);
        let new = machines.merge_there();

        assert_eq!(machines.follow(), FastForward::Advanced(2));

        assert_eq!(at(here, "main"), new);
        assert_eq!(status(here), before);
    }

    #[test]
    fn a_commit_right_after_the_look_is_kept() {
        for checked_out in [true, false] {
            let machines = Machines::new();
            let here = &machines.here;
            machines.merge_there();
            let find = || Step::find(here, "main").expect("look");
            let step = find().expect("a step");
            let mine = commit(here, "mine");
            if !checked_out {
                git(here, &["switch", "-q", "-c", "elsewhere"]);
            }
            let before = state(here);

            take(&step).expect_err("the branch has moved");

            assert_eq!(state(here), before);
            assert_eq!(at(here, "main"), mine);
            let reason = Reason::OwnCommits(1);
            assert_eq!(machines.follow(), FastForward::Stayed { reason, behind: 2 });
        }
    }

    /// Everything else that can happen in that moment.
    #[test]
    fn what_changes_right_after_the_look_is_kept() {
        type Change = fn(&Path);
        let changes: [(&str, Change); 5] = [
            ("an edit", |here| {
                fs::write(here.join("first"), "mine").expect("write");
            }),
            ("an ignored file", |here| {
                fs::create_dir(here.join("directory")).expect("mkdir");
                fs::write(here.join("directory/[new].log"), "mine").expect("write");
            }),
            ("another branch", |here| {
                git(here, &["switch", "-q", "-c", "elsewhere"]);
            }),
            ("a second checkout", |here| {
                let second = here.with_file_name("second");
                let add = ["worktree", "add", "-q", "--force", path(&second), "main"];
                git(here, &add);
            }),
            ("a lock", |here| {
                fs::write(here.join(".git/index.lock"), "").expect("lock");
            }),
        ];
        for (name, change) in changes {
            let machines = Machines::new();
            let here = &machines.here;
            machines.merge_there();
            let step = Step::find(here, "main").expect("look").expect("a step");
            change(here);
            let before = state(here);

            take(&step).expect_err(name);

            assert_eq!(state(here), before, "{name}");
        }
    }

    /// The filter of an attribute runs while Git writes the files.
    #[test]
    fn nobody_can_commit_while_the_files_are_written() {
        let machines = Machines::new();
        let here = &machines.here;
        let script = machines.file("commit");
        let log = machines.file("log");
        let tree = at(here, "HEAD^{tree}");
        // Only in the checkout, not when it is tried out elsewhere before. The second way does
        // not need the index.
        write_fake(
            &script,
            format!(
                "#!/bin/sh\n[ \"$(pwd -P)\" = '{}' ] || exec cat\n\
                 git commit -q --allow-empty -m mine && echo done >>'{log}'\n\
                 new=$(git commit-tree -p HEAD -m mine {tree})\n\
                 git update-ref refs/heads/main $new && echo done >>'{log}'\n\
                 echo tried >>'{log}'\ncat\n",
                here.display(),
                log = log.display(),
            ),
        );
        git(here, &["config", "filter.commit.smudge", path(&script)]);
        fs::write(here.join(".git/info/attributes"), "third filter=commit\n").expect("write");
        let new = machines.merge_there();

        assert_eq!(machines.follow(), FastForward::Advanced(2));

        assert_eq!(fs::read_to_string(&log).expect("log"), "tried\n");
        assert_eq!(at(here, "main"), new);
        assert_eq!(status(here), "");
        // They try again.
        commit(here, "mine");
        assert_eq!(git(here, &["rev-parse", "main~1"]), new);
    }

    /// Git before 2.34 does not say when it has locked the branch, and all is to be as safe.
    #[test]
    fn a_git_that_answers_only_at_the_end_makes_no_difference() {
        let dir = tempfile::tempdir().expect("tempdir");
        let _git = use_an_old_git(dir.path());
        the_branch_follows_wherever_it_is_checked_out();
        several_checkouts_of_the_branch_move_together_or_not_at_all();
        a_name_that_stands_for_the_branch_moves_what_is_checked_out();
        the_hooks_and_settings_of_the_user_make_no_difference();
    }

    #[test]
    fn nobody_can_move_the_branch_with_a_git_that_answers_only_at_the_end_either() {
        let dir = tempfile::tempdir().expect("tempdir");
        let _git = use_an_old_git(dir.path());
        nobody_can_commit_while_the_files_are_written();
        a_commit_right_after_the_look_is_kept();
        what_changes_right_after_the_look_is_kept();
        a_failure_in_the_middle_leaves_everything_as_it_was();
    }

    #[test]
    fn a_commit_is_never_lost_with_a_git_that_answers_only_at_the_end_either() {
        let dir = tempfile::tempdir().expect("tempdir");
        let _git = use_an_old_git(dir.path());
        a_commit_at_the_same_time_is_never_lost();
    }

    /// The branch is where it should be, so the files must not be put back.
    #[test]
    fn a_git_that_has_moved_the_branch_and_does_not_say_so_is_believed() {
        let machines = Machines::new();
        let here = &machines.here;
        let new = machines.merge_there();
        // It says nothing when it fails to do that in time, and then the branch is not moved.
        let test_runs = while_test_runs(machines.dir.path());
        let script = format!(
            "#!/bin/sh\ngit \"$@\" >/dev/null 2>&1\nwhile {test_runs}; do sleep 0.05; done\n"
        );
        process::with_enough_time(|limit| {
            let _git = use_git(machines.dir.path(), &script, limit);
            match fast_forward(here, "main") {
                Ok(outcome) => assert_eq!(outcome, FastForward::Advanced(2)),
                Err(error) => {
                    assert!(error.is::<NoAnswer>(), "{error:#}");
                    assert_eq!(at(here, "main"), machines.first);
                    assert_eq!(status(here), "");
                    return None;
                }
            }
            Some(())
        });
        assert_eq!(at(here, "main"), new);
        assert_eq!(status(here), "");
    }

    /// A Git that holds the branch, and fails when it is to release it. Whether it has moved the
    /// branch before or not, nobody holds it any more when it runs `meanwhile` in `checkout`.
    /// After that, it is the usual one.
    fn fail_to_release(
        machines: &Machines,
        checkout: &Path,
        moves: bool,
        meanwhile: &str,
    ) -> OtherGit {
        let hold = if moves {
            // Without a word about it.
            "git \"$@\" >/dev/null"
        } else {
            // It never gets to read `commit`. The `:;` after `cat` keeps dash from running `cat`
            // in place of the subshell: `cat >/dev/null` would close the pipe to Git, which would
            // see the end of its input and release the lock.
            "{ head -n 3; cat >/dev/null; :; } | git \"$@\""
        };
        fail_to_release_and_then(machines, checkout, hold, meanwhile, "exec git \"$@\"")
    }

    /// The same with what it does when it is asked again.
    fn fail_to_release_and_then(
        machines: &Machines,
        checkout: &Path,
        hold: &str,
        meanwhile: &str,
        again: &str,
    ) -> OtherGit {
        let failed = machines.file("failed-to-release");
        let _ = fs::remove_file(&failed);
        let script = format!(
            "#!/bin/sh\nif [ -e '{failed}' ]; then\n{again}\nfi\n: >'{failed}'\n\
             {hold}\ncd '{}' || exit\n{meanwhile}\necho 'it broke' >&2\nexit 1\n",
            checkout.display(),
            failed = failed.display(),
        );
        use_git(machines.dir.path(), &script, Duration::from_secs(60))
    }

    /// Otherwise they could end up on another commit.
    #[test]
    fn nobody_can_move_the_branch_while_the_old_files_come_back() {
        let machines = Machines::new();
        let here = &machines.here;
        let log = machines.file("log");
        let filter = machines.file("filter");
        // It runs when Git writes the old `first` once more, which is not in the checkout.
        write_fake(
            &filter,
            format!(
                "#!/bin/sh\nif [ -e '{failed}' ]; then\n\
                 unset GIT_DIR GIT_INDEX_FILE GIT_WORK_TREE\n\
                 git -C '{here}' update-ref refs/heads/main main~1 && echo moved >>'{log}'\n\
                 echo tried >>'{log}'\nfi\nexec cat\n",
                failed = machines.file("failed-to-release").display(),
                here = here.display(),
                log = log.display(),
            ),
        );
        git(here, &["config", "filter.move.smudge", path(&filter)]);
        fs::write(here.join(".git/info/attributes"), "first filter=move\n").expect("write");
        machines.merge_there();
        let before = state(here);

        let other = fail_to_release(&machines, here, false, "");
        let error = fast_forward(here, "main").expect_err("it is not released");
        drop(other);

        assert!(error.to_string().contains("it broke"), "{error:#}");
        let log = fs::read_to_string(&log).expect("log");
        assert!(log.contains("tried") && !log.contains("moved"), "{log}");
        assert_eq!(state(here), before);
        assert!(!here.join(".git/scrum-follow-locks").exists());
    }

    /// What is there and what the error says if the branch cannot be held once more, but
    /// `again` happens instead.
    fn follow_without_a_second_hold(machines: &Machines, again: &str) -> String {
        let here = &machines.here;
        // The `:;` after `cat` keeps dash from running `cat` in place of the subshell: `cat`
        // writes to /dev/null, which would close the pipe to Git before the branch is held.
        let hold = "{ head -n 3; cat >/dev/null; :; } | git \"$@\"";
        let again = format!("cd '{}'; {again}; exit 1", here.display());
        let other = fail_to_release_and_then(machines, here, hold, "", &again);
        let error = fast_forward(here, "main").expect_err("it is not released");
        drop(other);
        let text = format!("{error:#}");
        assert!(text.contains("it broke"), "{text}");
        text
    }

    /// To end it can take a minute. This takes more than two seconds: for as long, it waits for an
    /// answer.
    #[test]
    fn a_git_that_is_stuck_once_more_is_ended_when_the_old_files_are_back() {
        let machines = Machines::new();
        machines.merge_there();
        let before = state(&machines.here);
        let found = machines.file("found");
        let stuck = format!(
            "trap 'cat first >\"{}\"; exit 1' TERM; while {}; do sleep 0.05; done",
            found.display(),
            while_test_runs(machines.dir.path())
        );

        follow_without_a_second_hold(&machines, &stuck);

        assert_eq!(
            fs::read_to_string(found).expect("it was told to end"),
            "first".repeat(100)
        );
        assert_eq!(state(&machines.here), before);
    }

    /// This takes more than two seconds: for as long, it waits for whoever has the branch.
    #[test]
    fn the_old_files_come_back_also_if_the_branch_cannot_be_held_again() {
        let machines = Machines::new();
        machines.merge_there();
        let before = state(&machines.here);
        follow_without_a_second_hold(&machines, ":");
        assert_eq!(state(&machines.here), before);
    }

    #[test]
    fn no_old_files_are_written_if_somebody_moves_the_branch_before_it_is_held_again() {
        let machines = Machines::new();
        machines.merge_there();
        let moves = "git update-ref refs/heads/main main~1";
        let text = follow_without_a_second_hold(&machines, moves);
        assert!(text.contains("refs/heads/main is at"), "{text}");
        let first = fs::read_to_string(machines.here.join("first")).expect("read");
        assert_eq!(first, "changed there");
    }

    /// What differs from the commit `new` in the files of a checkout, and in its index.
    fn differences(checkout: &Path, new: &str) -> [String; 2] {
        let diff = ["diff", "--name-only", new];
        let staged = ["diff", "--name-only", "--cached", new];
        [git(checkout, &diff), git(checkout, &staged)]
    }

    #[test]
    fn the_old_files_come_back_if_the_branch_was_not_moved() {
        let machines = Machines::new();
        let checkout = machines.worktree();
        machines.merge_there();
        let before = state(&checkout);

        let git = fail_to_release(&machines, &checkout, false, "");
        let error = fast_forward(&machines.here, "main").expect_err("it is not released");
        drop(git);

        assert!(error.to_string().contains("it broke"), "{error:#}");
        assert_eq!(state(&checkout), before);

        let git = fail_to_release(&machines, &checkout, false, "echo mine >>first");
        let outcome = machines.follow();
        drop(git);

        let reason = Reason::UncommittedChanges {
            checkout: checkout.clone(),
            hidden: Vec::new(),
        };
        assert_eq!(outcome, FastForward::Stayed { reason, behind: 2 });
        let first = fs::read_to_string(checkout.join("first")).expect("read");
        assert_eq!(first, "changed theremine\n");
        assert_eq!(status(&checkout), " M first");
    }

    /// Old files would look like changes of the human there, and the branch would never follow
    /// again.
    #[test]
    fn the_new_files_stay_if_somebody_has_gone_on_from_the_new_commit() {
        let commit_here = "echo mine >mine && git add mine && git commit -q -m mine";
        // The checkout does not notice this one.
        let move_only = "tree=$(git rev-parse main~2^{tree})\n\
                         git update-ref refs/heads/main $(git commit-tree -p main -m mine $tree)";
        for (goes_on, staged) in [("", ""), (commit_here, "mine"), (move_only, "")] {
            let machines = Machines::new();
            let checkout = machines.worktree();
            let new = machines.merge_there();
            let meanwhile = format!("{goes_on}\necho mine >>third");

            let git = fail_to_release(&machines, &checkout, true, &meanwhile);
            let outcome = machines.follow();
            drop(git);

            assert_eq!(outcome, FastForward::Advanced(2), "{goes_on}");
            let tip = if goes_on.is_empty() { "main" } else { "main~1" };
            assert_eq!(at(&checkout, tip), new, "{goes_on}");
            // Also what they have changed after that.
            let third = fs::read_to_string(checkout.join("third")).expect("read");
            assert!(third.ends_with("mine\n"), "{third}");
            let [files, index] = differences(&checkout, &new);
            assert_eq!(files.replace("mine\n", ""), "third", "{goes_on}");
            assert_eq!(index, staged, "{goes_on}");
        }
    }

    #[test]
    fn no_old_files_are_written_if_the_branch_is_anywhere_else() {
        // The last two cannot be read.
        let cases = [
            "git commit -q -m mine",
            "git update-ref refs/heads/main main~1",
            "git update-ref -d refs/heads/main",
            "echo broken >\"$(git rev-parse --git-path refs/heads/main)\"",
        ];
        for (index, meanwhile) in cases.into_iter().enumerate() {
            let machines = Machines::new();
            let checkout = machines.worktree();
            let new = machines.merge_there();
            let meanwhile = format!("{meanwhile}\necho mine >>third");

            let git = fail_to_release(&machines, &checkout, false, &meanwhile);
            let error = fast_forward(&machines.here, "main").expect_err("it is elsewhere");
            drop(git);

            let text = format!("{error:#}");
            let is_at = rev_parse(&machines.here, "refs/heads/main");
            assert_eq!(is_at.is_some(), index < 2, "{meanwhile}");
            let place = match &is_at {
                Some(at) => format!("refs/heads/main is at {} now", &at[..12]),
                None => "cannot tell where refs/heads/main is now".to_string(),
            };
            assert!(text.starts_with(&place), "{text}");
            let files = format!("the files of {} stay in {}", &new[..12], checkout.display());
            assert!(text.contains(&files), "{text}");
            assert!(text.contains("it broke"), "{text}");
            let expected = ["third", ""].map(str::to_string);
            assert_eq!(differences(&checkout, &new), expected, "{meanwhile}");
            let third = fs::read_to_string(checkout.join("third")).expect("read");
            assert!(third.ends_with("mine\n"), "{third}");
        }
    }

    /// The next attempt has to tell them from changes of the human. No file is deleted here:
    /// `git stash` fails if it is to put aside a deletion that is staged.
    #[test]
    fn new_files_on_an_older_commit_are_named_until_somebody_cares_for_them() {
        for goes_back in [
            "git update-ref refs/heads/main main~1",
            "echo broken >\"$(git rev-parse --git-path refs/heads/main)\"",
        ] {
            let machines = Machines::new();
            let checkout = machines.worktree();
            let new = machines.merge_there_without_goes();

            let git = fail_to_release(&machines, &checkout, false, goes_back);
            fast_forward(&machines.here, "main").expect_err("it is elsewhere");
            drop(git);
            if rev_parse(&machines.here, "refs/heads/main").is_none() {
                let main = machines.here.join(".git/refs/heads/main");
                fs::write(main, format!("{}\n", machines.first)).expect("write");
            }

            let outcome = machines.follow();
            let FastForward::Stayed { reason, .. } = outcome else {
                panic!("{outcome:?}");
            };
            assert!(matches!(reason, Reason::HalfWritten { .. }), "{reason}");
            put_aside(&reason);
            assert_eq!(status(&checkout), "", "{goes_back}");
            assert!(matches!(machines.follow(), FastForward::Advanced(_)));
            assert_eq!(at(&checkout, "HEAD"), new);
            assert_eq!(status(&checkout), "");
        }
    }

    /// Such as with Git LFS, whose files do not come with the commits.
    #[test]
    fn a_filter_that_fails_leaves_nothing_half_written() {
        let machines = Machines::new();
        let here = &machines.here;
        machines.merge_there();
        git(here, &["config", "filter.fetch.smudge", "false"]);
        git(here, &["config", "filter.fetch.clean", "cat"]);
        git(here, &["config", "filter.fetch.required", "true"]);
        // Git writes the others before this one.
        fs::write(here.join(".git/info/attributes"), "third filter=fetch\n").expect("write");
        let before = everything_in(here);

        let error = fast_forward(here, "main").expect_err("the filter fails");

        assert!(error.to_string().contains("third"), "{error}");
        assert!(everything_in(here) == before, "something was written");
        git(here, &["config", "filter.fetch.smudge", "cat"]);
        assert_eq!(machines.follow(), FastForward::Advanced(2));
        assert_eq!(status(here), "");
        let objects = fs::read_dir(here.join(".git/objects")).expect("objects");
        for entry in objects.map(|entry| entry.expect("entry").file_name()) {
            assert!(!path(entry.as_ref()).starts_with("tmp_"), "{entry:?}");
        }
    }

    /// A filter for the file that Git writes last, which works when it is tried out and then
    /// fails the first time in `checkout`. Before that, it runs `meanwhile` there.
    fn fail_once(machines: &Machines, checkout: &Path, meanwhile: &str) {
        let failed = machines.file("failed");
        let script = format!("touch '{}'\n{meanwhile}\nexit 1", failed.display());
        filter_until(machines, checkout, &failed, &script);
    }

    /// Have a filter for the file that Git writes last run `script` in `checkout` as long as
    /// there is no file `over`.
    pub(super) fn filter_until(machines: &Machines, checkout: &Path, over: &Path, script: &str) {
        let here = &machines.here;
        let filter = machines.file("filter");
        write_fake(
            &filter,
            format!(
                "#!/bin/sh\n[ \"$(pwd -P)\" = '{}' ] && [ ! -e '{}' ] || exec cat\n{script}\n",
                checkout.display(),
                over.display(),
            ),
        );
        git(here, &["config", "filter.fetch.smudge", path(&filter)]);
        git(here, &["config", "filter.fetch.clean", "cat"]);
        git(here, &["config", "filter.fetch.required", "true"]);
        fs::write(here.join(".git/info/attributes"), "third filter=fetch\n").expect("write");
    }

    /// What Git itself keeps about a repository, without the objects.
    fn references(repo: &Path) -> String {
        git(repo, &["for-each-ref"])
    }

    #[test]
    fn a_failure_in_the_middle_leaves_everything_as_it_was() {
        // The disk is full in the second case.
        let truncated = "printf 'changed' >first; : >script";
        for (index, meanwhile) in ["", truncated].into_iter().enumerate() {
            let machines = Machines::new();
            let checkout = machines.checkout(index % 2 == 1);
            let new = machines.merge_there();
            fs::write(checkout.join("notes"), "mine").expect("write");
            fs::write(checkout.join("notes.log"), "mine").expect("write");
            fs::create_dir(checkout.join("third")).expect("mkdir");
            fail_once(&machines, &checkout, meanwhile);
            let before = (state(&checkout), references(&checkout));

            let error = fast_forward(&machines.here, "main").expect_err("the filter fails");

            assert!(error.to_string().contains("third"), "{error}");
            assert!(machines.file("failed").exists());
            assert_eq!((state(&checkout), references(&checkout)), before);
            let git_dir = git_directory(&checkout, "--absolute-git-dir").expect("a directory");
            for entry in fs::read_dir(git_dir).expect("the directory of Git") {
                let name = entry.expect("entry").file_name();
                let name = path(name.as_ref());
                let is_left = name.starts_with("scrum-") || name.ends_with(".lock");
                assert!(!is_left, "{name}");
            }
            let objects = fs::read_dir(machines.here.join(".git/objects")).expect("objects");
            for entry in objects.map(|entry| entry.expect("entry").file_name()) {
                assert!(!path(entry.as_ref()).starts_with("tmp_"), "{entry:?}");
            }

            assert_eq!(machines.follow(), FastForward::Advanced(2));
            assert_eq!(at(&checkout, "HEAD"), new);
            assert_eq!(status(&checkout), "?? notes");
        }
    }

    #[test]
    fn a_failure_in_the_second_checkout_also_puts_back_the_first() {
        let machines = Machines::new();
        let here = &machines.here;
        let second = machines.file("second");
        let add = ["worktree", "add", "-q", "--force", path(&second), "main"];
        git(here, &add);
        machines.merge_there();
        // What else they stage meanwhile stays staged.
        let stage = format!(
            "echo mine >'{here}/staged'\nenv -u GIT_DIR -u GIT_INDEX_FILE git -C '{here}' add staged",
            here = here.display()
        );
        fail_once(&machines, &second, &stage);
        let [one, other] = [here, &second].map(|checkout| everything_but_git(checkout));

        let outcome = machines.follow();

        let reason = Reason::UncommittedChanges {
            checkout: here.clone(),
            hidden: Vec::new(),
        };
        assert_eq!(outcome, FastForward::Stayed { reason, behind: 2 });
        assert_eq!(status(here), "A  staged");
        git(here, &["rm", "-q", "--force", "staged"]);
        assert!(everything_but_git(here) == one);
        assert!(everything_but_git(&second) == other);
        assert_eq!(status(&second), "");

        assert_eq!(machines.follow(), FastForward::Advanced(2));
        assert_eq!([here, &second].map(|it| status(it)), ["", ""]);
    }

    fn everything_but_git(checkout: &Path) -> impl PartialEq + use<> {
        let mut files = everything_in(checkout);
        files.retain(|file, _| !file.starts_with(checkout.join(".git")));
        files
    }

    #[test]
    fn what_the_human_changes_during_a_failure_is_kept() {
        let machines = Machines::new();
        let here = &machines.here;
        machines.merge_there();
        // Git has written the first two already.
        let meanwhile = "echo mine >>first\necho mine >>'directory/[new].log'\necho mine >goes";
        fail_once(&machines, here, meanwhile);

        let outcome = machines.follow();

        let reason = Reason::UncommittedChanges {
            checkout: here.clone(),
            hidden: Vec::new(),
        };
        assert_eq!(outcome, FastForward::Stayed { reason, behind: 2 });
        let read = |name: &str| fs::read_to_string(here.join(name)).expect("read");
        assert_eq!(read("first"), "changed theremine\n");
        assert_eq!(read("directory/[new].log"), "new theremine\n");
        assert_eq!(read("goes"), "mine\n");
        assert_eq!(status(here), " M first\n M goes");
        assert!(!here.join("script").exists());
        assert_eq!(at(here, "main"), machines.first);
    }

    /// Do as it says.
    fn put_aside(reason: &Reason) {
        let text = reason.to_string();
        let (_, advice) = text.split_once("puts them aside: ").expect("a command");
        let mut advised = Command::new("sh");
        advised.args(["-c", advice]);
        let output = process::output(&mut advised).expect("run");
        assert!(output.status.success(), "{output:?}");
    }

    /// The human puts a file into a directory that takes the place of a file.
    #[test]
    fn what_cannot_be_put_back_is_named_until_somebody_cares_for_it() {
        let machines = Machines::new();
        let (there, here) = (&machines.main_machine, &machines.here);
        git(there, &["rm", "-q", "goes"]);
        fs::create_dir(there.join("goes")).expect("mkdir");
        fs::write(there.join("goes/inside"), "new there").expect("write");
        git(there, &["add", "goes"]);
        let new = machines.merge_there_without_goes();
        fail_once(&machines, here, "echo mine >goes/notes");

        let error = fast_forward(here, "main").expect_err("the filter fails");

        let note = note_in(&here.join(".git"), &machines.first);
        let reason = Reason::HalfWritten {
            checkout: here.clone(),
            files: vec!["goes".into()],
            note: note.clone(),
        };
        let text = format!("{error:#}");
        assert!(text.starts_with(&reason.to_string()), "{text}");
        assert!(text.contains("read-tree"), "why it failed: {text}");
        assert_eq!(status(here), " D goes\n?? goes/notes");
        // Not that these are changes of the human.
        assert_stays(&machines, here, &reason, 1);
        assert_eq!(
            look(here, "main").expect("look"),
            FastForward::Stayed {
                reason: reason.clone(),
                behind: 1
            }
        );

        // What they commit is theirs, and what they change after that as well.
        git(here, &["commit", "-q", "-a", "-m", "mine"]);
        assert_stays(&machines, here, &Reason::OwnCommits(1), 1);
        git(here, &["reset", "-q", "--soft", "HEAD~1"]);
        git(here, &["reset", "-q"]);
        assert_stays(&machines, here, &reason, 1);

        put_aside(&reason);
        assert_eq!(status(here), "");
        assert_eq!(machines.follow(), FastForward::Advanced(1));
        assert_eq!(at(here, "main"), new);
        let kept = git(here, &["show", "stash@{0}^3:goes/notes"]);
        assert_eq!(kept, "mine");

        assert!(!note.exists());
    }

    /// Then the files stay as they fit the index, and nothing staged is lost.
    #[test]
    fn a_file_that_is_staged_during_a_failure_stays_staged() {
        let machines = Machines::new();
        let here = &machines.here;
        let second = machines.file("second");
        let add = ["worktree", "add", "-q", "--force", path(&second), "main"];
        git(here, &add);
        machines.merge_there();
        let stage = format!(
            "cd '{}' && echo mine >first && env -u GIT_DIR -u GIT_INDEX_FILE git add first",
            here.display()
        );
        fail_once(&machines, &second, &stage);

        let error = fast_forward(here, "main").expect_err("the filter fails");

        let text = format!("{error:#}");
        let named = "directory/[new].log, script, third";
        assert!(
            text.contains("first, goes") && text.contains(named),
            "{text}"
        );
        assert_eq!(git(here, &["show", ":first"]), "mine");
        assert_eq!(status(&second), "");
        let outcome = look(here, "main").expect("look");
        let FastForward::Stayed { reason, behind: 2 } = outcome else {
            panic!("{outcome:?}");
        };
        let is_named = matches!(&reason, Reason::HalfWritten { files, .. } if files.len() == 5);
        assert!(is_named, "{reason}");
    }

    /// `git status` says nothing about them.
    #[test]
    fn a_hidden_change_is_kept_and_named() {
        type Change = fn(&Path);
        let edit: Change = |file| fs::write(file, "mine").expect("write");
        let delete: Change = |file| fs::remove_file(file).expect("remove");
        let cases = [
            ("--skip-worktree", "first", edit),
            ("--assume-unchanged", "first", edit),
            // It is gone on the Main Machine.
            ("--skip-worktree", "goes", edit),
            ("--skip-worktree", "first", delete),
            ("--assume-unchanged", "first", delete),
        ];
        for (index, (option, file, change)) in cases.into_iter().enumerate() {
            let machines = Machines::new();
            let checkout = machines.checkout(index % 2 == 1);
            machines.merge_there();
            git(&checkout, &["update-index", option, file]);
            change(&checkout.join(file));
            assert_eq!(status(&checkout), "");

            let reason = Reason::UncommittedChanges {
                checkout: checkout.clone(),
                hidden: vec![file.into()],
            };
            assert_stays(&machines, &checkout, &reason, 2);
            let expected = FastForward::Stayed {
                reason: reason.clone(),
                behind: 2,
            };
            assert_eq!(look(&machines.here, "main").expect("look"), expected);
            let text = reason.to_string();
            assert!(text.ends_with(&format!("does not show: {file}")), "{text}");
        }
    }

    #[test]
    fn what_is_hidden_but_in_nobodys_way_does_not_stop_the_branch() {
        for option in ["--skip-worktree", "--assume-unchanged"] {
            let machines = Machines::new();
            let here = &machines.here;
            let new = machines.merge_there();
            // One that did not change there, and one that has no change here.
            git(here, &["update-index", option, ".gitignore", "first"]);
            fs::write(here.join(".gitignore"), "mine").expect("write");

            assert_eq!(machines.follow(), FastForward::Advanced(2), "{option}");

            assert_eq!(at(here, "main"), new);
            let read = |name: &str| fs::read_to_string(here.join(name)).expect("read");
            assert_eq!(read(".gitignore"), "mine");
            assert_eq!(read("first"), "changed there");
        }
    }

    #[test]
    fn a_sparse_checkout_stays_sparse_also_after_a_failure() {
        let machines = Machines::new();
        let here = &machines.here;
        let new = machines.merge_there();
        let patterns = ["sparse-checkout", "set", "--no-cone", "/*", "!/first"];
        git(here, &patterns);
        assert!(!here.join("first").exists());
        fail_once(&machines, here, "");
        let before = state(here);

        fast_forward(here, "main").expect_err("the filter fails");
        assert_eq!(state(here), before);

        assert_eq!(machines.follow(), FastForward::Advanced(2));
        assert_eq!(at(here, "main"), new);
        assert!(!here.join("first").exists());
        assert!(here.join("third").exists());
        assert_eq!(status(here), "");
    }

    /// Both really at the same time. Whoever comes first, the commit has what the human
    /// staged and nothing else, and the files fit the branch.
    #[test]
    fn a_commit_at_the_same_time_is_never_lost() {
        // Each time a little later, so that it meets every part of the fast-forward.
        for delay in (0..160).step_by(16).map(Duration::from_millis) {
            let machines = Machines::new();
            let here = &machines.here;
            let new = machines.merge_there();
            let start = Barrier::new(2);
            let try_git = |args: &[&str]| {
                let output = process::output(&mut command(here, args)).expect("run git");
                output.status.success()
            };

            let outcome = thread::scope(|scope| {
                scope.spawn(|| {
                    fs::write(here.join("mine"), "mine").expect("write");
                    start.wait();
                    thread::sleep(delay);
                    // Git says when it could not. They do it again then.
                    for args in [&["add", "mine"][..], &["commit", "-q", "-m", "mine"]] {
                        let done = (0..200).any(|_| {
                            let done = try_git(args);
                            if !done {
                                thread::sleep(Duration::from_millis(10));
                            }
                            done
                        });
                        assert!(done, "git {args:?}");
                    }
                });
                start.wait();
                machines.follow()
            });

            let tip = at(here, "main");
            assert_eq!(git(here, &["log", "-1", "--format=%s"]), "mine");
            let changed = ["diff-tree", "-r", "--name-only", "--no-commit-id", &tip];
            assert_eq!(git(here, &changed), "mine");
            assert_eq!(status(here), "");
            let parent = at(here, "main~1");
            match outcome {
                FastForward::Advanced(2) => assert_eq!(parent, new),
                FastForward::Stayed { reason, behind } => {
                    assert_eq!(parent, machines.first, "{reason}");
                    assert_eq!(behind, 2);
                }
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn a_checkout_that_is_locked_for_a_moment_is_waited_for() {
        let machines = Machines::new();
        let here = &machines.here;
        machines.merge_there();
        let lock = here.join(".git/index.lock");
        fs::write(&lock, "").expect("lock");

        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(300));
                fs::remove_file(&lock).expect("unlock");
            });
            assert_eq!(machines.follow(), FastForward::Advanced(2));
        });

        assert_eq!(status(here), "");
    }

    #[test]
    fn it_waits_while_a_finalizer_merges() {
        let machines = Machines::new();
        let here = &machines.here;
        let new = machines.merge_there();
        let turn = take_turn(here).expect("the turn of the finalizer");

        thread::scope(|scope| {
            let follow = scope.spawn(|| machines.follow());
            thread::sleep(Duration::from_millis(300));
            assert!(!follow.is_finished());
            assert_eq!(at(here, "main"), machines.first);
            drop(turn);
            assert_eq!(follow.join().expect("join"), FastForward::Advanced(2));
        });

        assert_eq!(at(here, "main"), new);
    }

    #[test]
    fn several_checkouts_of_the_branch_move_together_or_not_at_all() {
        let machines = Machines::new();
        let here = &machines.here;
        let second = machines.file("second");
        let add = ["worktree", "add", "-q", "--force", path(&second), "main"];
        git(here, &add);
        let new = machines.merge_there();

        // It turns out only while the second one is written.
        let step = Step::find(here, "main").expect("look").expect("a step");
        fs::write(second.join("third"), "mine").expect("write");
        let before = [here, &second].map(|checkout| state(checkout));
        take(&step).expect_err("the file is in the way");
        assert_eq!([here, &second].map(|checkout| state(checkout)), before);

        fs::remove_file(second.join("third")).expect("remove");
        assert_eq!(machines.follow(), FastForward::Advanced(2));
        for checkout in [here, &second] {
            assert_eq!(at(checkout, "HEAD"), new);
            assert_eq!(status(checkout), "");
        }
    }

    #[test]
    fn a_name_that_stands_for_the_branch_moves_what_is_checked_out() {
        let machines = Machines::new();
        let here = &machines.here;
        git(here, &["branch", "-q", "-m", "main", "master"]);
        git(
            here,
            &["symbolic-ref", "refs/heads/main", "refs/heads/master"],
        );
        let new = machines.merge_there();

        assert_eq!(machines.follow(), FastForward::Advanced(2));

        assert_eq!(at(here, "refs/heads/master"), new);
        assert_eq!(git(here, &["symbolic-ref", "HEAD"]), "refs/heads/master");
        let alias = git(here, &["symbolic-ref", "refs/heads/main"]);
        assert_eq!(alias, "refs/heads/master");
        assert_eq!(status(here), "");
    }

    #[test]
    fn a_checkout_that_is_not_there_only_counts_if_it_is_locked() {
        let machines = Machines::new();
        let here = &machines.here;
        let worktree = machines.worktree();
        git(here, &["worktree", "lock", path(&worktree)]);
        fs::rename(&worktree, machines.file("elsewhere")).expect("move");
        machines.merge_there();

        let error = fast_forward(here, "main").expect_err("on another drive");
        assert!(error.to_string().contains(path(&worktree)), "{error}");
        assert_eq!(at(here, "main"), machines.first);

        git(here, &["worktree", "unlock", path(&worktree)]);
        assert_eq!(machines.follow(), FastForward::Advanced(2));
    }

    /// The commits of a submodule are not fetched with those of the repository, so it stays
    /// behind until the human updates it.
    #[test]
    fn a_submodule_that_stayed_behind_does_not_stop_the_branch() {
        let machines = Machines::new();
        let (there, here) = (&machines.main_machine, &machines.here);
        let point_to = |commit: &str| {
            let entry = format!("160000,{commit},module");
            git(there, &["update-index", "--add", "--cacheinfo", &entry]);
            git(there, &["commit", "-q", "-m", "module"]);
            machines.send()
        };
        let settings = "[submodule \"module\"]\n\tpath = module\n\turl = ../module\n";
        fs::write(there.join(".gitmodules"), settings).expect("write");
        git(there, &["add", ".gitmodules"]);
        // Git would try to update it.
        git(here, &["config", "submodule.recurse", "true"]);
        git(here, &["config", "submodule.module.active", "true"]);
        let one = "1".repeat(40);
        point_to(&one);
        assert_eq!(machines.follow(), FastForward::Advanced(1));
        let module = here.join("module");
        git(here, &["init", "-q", path(&module)]);
        identify(&module);
        commit(&module, "content");
        assert_eq!(status(here), " M module");

        let new = point_to(&"2".repeat(40));
        assert_eq!(machines.follow(), FastForward::Advanced(1));
        assert_eq!(at(here, "main"), new);
        assert!(module.join("content").exists());

        // But this is a change of the human.
        git(here, &["add", "module"]);
        point_to(&one);
        let reason = Reason::UncommittedChanges {
            checkout: here.clone(),
            hidden: Vec::new(),
        };
        assert_stays(&machines, here, &reason, 1);
    }

    /// The settings of a repository count as much as those of the user, which a test cannot
    /// change for this process alone.
    #[test]
    fn the_hooks_and_settings_of_the_user_make_no_difference() {
        let machines = Machines::new();
        let here = &machines.here;
        let ran = machines.file("a-hook-ran");
        let hooks = machines.file("hooks");
        fs::create_dir(&hooks).expect("mkdir");
        let refuse = format!("#!/bin/sh\necho \"$0\" >>'{}'\nexit 1\n", ran.display());
        for hook in [
            "reference-transaction",
            "post-index-change",
            "post-checkout",
            "post-merge",
            "pre-merge-commit",
            "post-rewrite",
            "pre-auto-gc",
            "fsmonitor",
        ] {
            write_fake(hooks.join(hook), &refuse);
        }
        let new = machines.merge_there();
        fs::write(here.join("first"), "stashed").expect("write");
        git(here, &["stash", "push", "-q"]);
        // A replacement that hides the new commits.
        git(here, &["replace", &new, &machines.first]);
        let hook = path(&hooks.join("reference-transaction")).to_string();
        for (name, value) in [
            ("core.hooksPath", path(&hooks)),
            ("core.fsmonitor", path(&hooks.join("fsmonitor"))),
            // Git knows these since 2.54.
            ("hook.strict.event", "reference-transaction"),
            ("hook.strict.command", &hook),
            ("merge.ff", "false"),
            ("merge.autoStash", "true"),
            ("merge.verifySignatures", "true"),
            ("branch.main.mergeOptions", "--squash --no-commit"),
            ("commit.gpgSign", "true"),
            ("gpg.program", "false"),
            ("log.showSignature", "true"),
            ("color.ui", "always"),
            ("core.abbrev", "4"),
            ("core.quotePath", "true"),
            ("core.logAllRefUpdates", "false"),
            ("diff.ignoreSubmodules", "all"),
            ("diff.noprefix", "true"),
            ("diff.renames", "copies"),
            ("status.branch", "true"),
            ("status.short", "true"),
            ("status.showStash", "true"),
            ("status.showUntrackedFiles", "no"),
            ("submodule.recurse", "true"),
        ] {
            git(here, &["config", name, value]);
        }
        let ran_none = || assert_eq!(fs::read_to_string(&ran).unwrap_or_default(), "");

        // The answers are the same with something in the way.
        let stays = |reason: Reason| {
            let expected = FastForward::Stayed { reason, behind: 2 };
            assert_eq!(machines.follow(), expected);
            ran_none();
        };
        let checkout = here.clone();
        fs::write(here.join("first"), "mine").expect("write");
        let hidden = Vec::new();
        stays(Reason::UncommittedChanges { checkout, hidden });
        fs::write(here.join("first"), "first".repeat(100)).expect("write");
        let checkout = here.clone();
        fs::write(here.join("third"), "mine").expect("write");
        let files = vec!["third".into()];
        stays(Reason::UntrackedFiles { checkout, files });
        fs::remove_file(here.join("third")).expect("remove");

        assert_eq!(machines.follow(), FastForward::Advanced(2));
        ran_none();
        assert_eq!(machines.follow(), FastForward::Unchanged);
        ran_none();

        git(here, &["config", "core.hooksPath", "/dev/null"]);
        git(here, &["config", "core.fsmonitor", "false"]);
        git(here, &["config", "status.showStash", "false"]);
        git(here, &["config", "hook.strict.enabled", "false"]);
        git(here, &["replace", "-d", &new]);
        assert_eq!(at(here, "main"), new);
        assert_eq!(status(here), "");
        let stash = git(here, &["show", "stash@{0}:first"]);
        assert_eq!(stash, "stashed");
    }

    #[test]
    fn it_fails_if_nothing_has_arrived() {
        let machines = Machines::new();
        let error = fast_forward(&machines.here, "main").expect_err("nothing");
        assert!(error.to_string().contains("nothing has arrived"), "{error}");
        fast_forward(machines.dir.path(), "main").expect_err("no repository");
        assert_eq!(at(&machines.here, "main"), machines.first);
    }

    #[test]
    fn putting_aside_works_with_a_staged_deletion_and_a_name_with_a_space() {
        let machines = Machines::new();
        let moved = machines.file("here with a space");
        fs::rename(&machines.here, &moved).expect("move the checkout");
        let machines = Machines {
            dir: machines.dir,
            main_machine: machines.main_machine,
            here: moved,
            first: machines.first,
        };
        let (there, here) = (&machines.main_machine, &machines.here);
        fs::write(there.join("two words"), "old").expect("write");
        git(there, &["add", "two words"]);
        git(there, &["commit", "-q", "-m", "spaced"]);
        machines.send();
        assert_eq!(machines.follow(), FastForward::Advanced(1));

        let second = machines.file("second checkout");
        git(
            here,
            &["worktree", "add", "-q", "--force", path(&second), "main"],
        );
        git(there, &["rm", "-q", "two words"]);
        git(there, &["commit", "-q", "-m", "without two words"]);
        let new = machines.merge_there();
        // The branch here has the spaced commit, so it lacks three of the new ones: the removal
        // and the two of `merge_there`.
        let stage = format!(
            "cd '{}' && echo mine >first && env -u GIT_DIR -u GIT_INDEX_FILE git add first",
            here.display()
        );
        fail_once(&machines, &second, &stage);

        fast_forward(here, "main").expect_err("the filter fails");

        let FastForward::Stayed { reason, behind } = look(here, "main").expect("look") else {
            panic!("it stays");
        };
        assert_eq!(behind, 3);
        let Reason::HalfWritten { files, .. } = &reason else {
            panic!("{reason}");
        };
        assert!(files.contains(&PathBuf::from("two words")), "{files:?}");
        assert_eq!(
            git(
                here,
                &["diff", "--cached", "--name-status", "--", "two words"]
            ),
            "D\ttwo words"
        );

        put_aside(&reason);

        assert_eq!(status(here), "");
        let stashed = git(
            here,
            &[
                "stash",
                "show",
                "--include-untracked",
                "--name-only",
                "stash@{0}",
            ],
        );
        assert!(stashed.lines().any(|line| line == "two words"), "{stashed}");
        assert_eq!(machines.follow(), FastForward::Advanced(3));
        assert_eq!(at(here, "HEAD"), new);
        assert_eq!(status(here), "");
        assert_eq!(status(&second), "");
    }

    /// The branch has gone to another commit, and the human has changed one of the files that
    /// Git wrote there. Only what Git wrote still belongs in the note.
    #[test]
    fn what_the_human_changes_during_a_failure_is_not_left_in_the_note() {
        let machines = Machines::new();
        let checkout = machines.worktree();
        machines.merge_there();
        let second = git(&machines.here, &["rev-parse", "refs/remotes/hub/main~1"]);
        let meanwhile = format!("git update-ref refs/heads/main {second}\necho mine >>third");
        let git_hold = fail_to_release(&machines, &checkout, false, &meanwhile);
        fast_forward(&machines.here, "main").expect_err("it is elsewhere");
        drop(git_hold);

        let git_dir = git_directory(&checkout, "--absolute-git-dir").expect("a directory");
        let note = note_in(&git_dir, &second);
        let mut listed = listed_in(&note).expect("read the note");
        listed.sort();
        let expected = ["directory/[new].log", "first", "script"].map(PathBuf::from);
        assert_eq!(listed, expected);
        let third = || fs::read_to_string(checkout.join("third")).expect("read");
        let written = format!("{}mine\n", "third".repeat(100));
        assert_eq!(third(), written);

        let outcome = machines.follow();

        let FastForward::Stayed { reason, behind } = outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(behind, 1);
        let Reason::UncommittedChanges {
            checkout: at,
            hidden,
        } = &reason
        else {
            panic!("{reason}");
        };
        assert_eq!(at, &checkout);
        assert!(hidden.is_empty());
        assert!(!reason.to_string().contains("third"), "{reason}");
        assert_eq!(third(), written);
    }

    /// Make `path` look as if it had not been changed for a long time.
    fn age(path: &Path) {
        fs::File::open(path)
            .expect("open")
            .set_modified(UNIX_EPOCH)
            .expect("set the date");
    }

    #[test]
    fn the_next_attempt_removes_the_temporary_directories_that_nobody_uses() {
        let machines = Machines::new();
        let objects = objects_of(&machines.here).expect("the objects");
        let in_use = directory_in(&objects).expect("a directory in use");
        fs::write(in_use.path().join("file"), "in use").expect("write");
        age(in_use.path());
        let dead = objects.join("tmp_objdir-scrum-dead");
        fs::create_dir(&dead).expect("mkdir");
        fs::write(dead.join("file"), "dead").expect("write");
        age(&dead);
        // A process of this program has just made it, before it locked it.
        let fresh = objects.join("tmp_objdir-scrum-fresh");
        fs::create_dir(&fresh).expect("mkdir");
        // An older version of this program uses it without a lock.
        let old_version = objects.join("tmp_objdir-scrum-old-version");
        fs::create_dir(&old_version).expect("mkdir");
        fs::write(old_version.join("file"), "in use").expect("write");
        // A process was killed between making the mark and locking it.
        let fresh_marked = objects.join("tmp_objdir-scrum-fresh-marked");
        fs::create_dir(&fresh_marked).expect("mkdir");
        fs::write(fresh_marked.join("scrum-in-use"), "").expect("write");
        let old_marked = objects.join("tmp_objdir-scrum-old-marked");
        fs::create_dir(&old_marked).expect("mkdir");
        fs::write(old_marked.join("scrum-in-use"), "").expect("write");
        age(&old_marked);
        let foreign = objects.join("tmp_objdir-other");
        fs::create_dir(&foreign).expect("mkdir");
        fs::write(foreign.join("file"), "not ours").expect("write");
        let not_a_directory = objects.join("tmp_objdir-scrum-file");
        fs::write(&not_a_directory, "not ours").expect("write");
        machines.merge_there();

        assert_eq!(machines.follow(), FastForward::Advanced(2));

        assert!(in_use.path().join("file").exists(), "the one in use stays");
        assert!(!dead.exists(), "the dead one is gone");
        assert!(fresh.exists(), "the one just made stays");
        assert!(
            old_version.join("file").exists(),
            "an older version may use it"
        );
        assert!(fresh_marked.exists(), "the one just made stays");
        assert!(!old_marked.exists(), "the old one nobody holds is gone");
        assert!(foreign.join("file").exists(), "not ours");
        assert!(not_a_directory.exists(), "not ours");
    }

    #[test]
    fn notes_of_other_commits_are_gone_once_the_branch_has_followed() {
        let machines = Machines::new();
        let here = &machines.here;
        let second = machines.file("second");
        git(
            here,
            &["worktree", "add", "-q", "--force", path(&second), "main"],
        );
        let new = machines.merge_there();
        let old = machines.first.clone();
        let older = git(here, &["rev-parse", "main~1"]);
        let second_git_dir = git_directory(&second, "--absolute-git-dir").expect("a directory");
        let git_dirs = [here.join(".git"), second_git_dir];
        for git_dir in &git_dirs {
            fs::write(note_in(git_dir, &old), ":(literal)first\0").expect("write");
            fs::write(note_of_interruption(git_dir, &older), ":(literal)first\0").expect("write");
        }
        // Still needed in the first checkout, and no longer in the second.
        fs::write(note_in(&git_dirs[0], &new), ":(literal)notes\0").expect("write");
        fs::write(
            note_of_interruption(&git_dirs[0], &new),
            ":(literal)notes\0",
        )
        .expect("write");
        fs::write(note_in(&git_dirs[1], &new), ":(literal)first\0").expect("write");
        fs::write(
            note_of_interruption(&git_dirs[1], &new),
            ":(literal)first\0",
        )
        .expect("write");
        fs::write(here.join("notes"), "mine").expect("write");

        assert_eq!(machines.follow(), FastForward::Advanced(2));

        for git_dir in &git_dirs {
            assert!(!note_in(git_dir, &old).exists());
            assert!(!note_of_interruption(git_dir, &older).exists());
        }
        assert!(note_in(&git_dirs[0], &new).exists());
        assert!(note_of_interruption(&git_dirs[0], &new).exists());
        assert!(!note_in(&git_dirs[1], &new).exists());
        assert!(!note_of_interruption(&git_dirs[1], &new).exists());
        assert_eq!(status(here), "?? notes");
        assert_eq!(
            fs::read_to_string(here.join("notes")).expect("read"),
            "mine"
        );

        // Even when the branch was there already.
        fs::write(note_in(&git_dirs[0], &old), ":(literal)first\0").expect("write");
        assert_eq!(machines.follow(), FastForward::Unchanged);
        assert!(!note_in(&git_dirs[0], &old).exists());
        assert!(note_in(&git_dirs[0], &new).exists());
    }

    #[test]
    fn a_long_list_of_files_is_cut() {
        let files: Vec<PathBuf> = (1..=7).map(|it| PathBuf::from(format!("f{it}"))).collect();
        assert_eq!(list(&files[..5]), "f1, f2, f3, f4, f5");
        assert_eq!(list(&files), "f1, f2, f3, f4, f5 and 2 more");
    }
}
