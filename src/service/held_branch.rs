//! A branch that no other Git process can move for a while.
//!
//! `git update-ref --stdin` locks it when it is told to `prepare`, and then waits for what to
//! do next. If its input ends there, it gives everything up. So nothing stays locked if this
//! process is killed.

use std::fs;
use std::io::{BufRead, BufReader, PipeReader, PipeWriter, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow};
use rustix::io::ioctl_fionread;

use crate::process::{self, Running};

/// How long to wait for an answer of Git. It takes a second at most to wait for the locks of
/// others, and the rest is there for a busy computer.
const LIMIT: Duration = Duration::from_secs(10);

/// How long Git gets to remove its locks after it was told to end, once it has them. It does
/// that at once, but a computer may be so busy that Git is not at it for a while. Killing it
/// then would leave the locks behind.
const REMOVING: Duration = Duration::from_secs(60);

/// How often to look whether Git has read its input, as long as there is no answer.
const LOOK: Duration = Duration::from_millis(10);

const COMMIT: &str = "commit\n";

/// The Git directories of the checkout in which Git runs.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Directories {
    /// That of the checkout, where `HEAD` is.
    git: PathBuf,
    /// That of all checkouts of the repository, where the branches are.
    common: PathBuf,
}

/// A lock file that Git has, and what tells it from one that is there later.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Lock {
    path: PathBuf,
    identity: String,
}

/// Git may do it a moment later, or never. It was made to end, so nothing is locked any more.
#[derive(Debug, thiserror::Error)]
#[error("`git update-ref` did not answer within {}s", .0.as_secs_f32())]
pub(super) struct NoAnswer(Duration);

/// It is at the old commit until [`HeldBranch::release`] moves it. If this is dropped before
/// that, it stays there.
pub(super) struct HeldBranch {
    git: Running,
    /// `None` once there is nothing more to say.
    input: Option<PipeWriter>,
    /// The other end of it. Only Git reads from it, but it tells how much is still unread.
    unread: PipeReader,
    /// Each line that Git prints.
    answers: Receiver<String>,
    /// All that Git says about problems, once nobody is left who could add to it.
    problems: Receiver<String>,
    limit: Duration,
    /// Where Git keeps its files. `None` if it cannot be told.
    dirs: Option<Directories>,
    /// The locks that were there before Git started: they belong to another process.
    before: Vec<Lock>,
    /// The locks that Git had when it had all of them.
    held: Vec<Lock>,
    /// The full name of the branch that Git locks, and the commit that it is to get.
    reference: String,
    new: String,
    /// Whether Git has got the first letter of [`COMMIT`] already.
    has_begun_to_commit: bool,
    has_given_up: bool,
}

impl HeldBranch {
    /// `update` is `git update-ref --stdin`, and `reference` the full name of the branch. Fails
    /// if that is not at the `old` commit any more, and with [`NoAnswer`] if Git is stuck.
    pub fn take(update: Command, reference: &str, [old, new]: [&str; 2]) -> anyhow::Result<Self> {
        Self::take_within(limit(), update, reference, [old, new])
    }

    fn take_within(
        limit: Duration,
        mut update: Command,
        reference: &str,
        [old, new]: [&str; 2],
    ) -> anyhow::Result<Self> {
        #[cfg(test)]
        tests::replace_git(&mut update);
        let place = place_of(&update);
        let dirs = place.as_deref().and_then(directories_of);
        let paths = dirs.as_ref().map(|dirs| lock_paths(dirs, reference));
        let before = paths.as_deref().map_or_else(Vec::new, existing_locks);
        let (unread, input) = process::pipe().context("create a pipe")?;
        let read = unread.try_clone().context("create a pipe")?;
        update.stdin(read).stdout(Stdio::piped());
        // The name `git` can stand for a script, which has started what holds the locks.
        update.stderr(Stdio::piped()).process_group(0);
        let mut git = Running::spawn(&mut update).context("run git update-ref")?;

        let (tell, answers) = channel();
        let stdout = git.take_stdout().context("git update-ref has no output")?;
        thread::spawn(move || {
            let lines = BufReader::new(stdout).lines();
            // Nobody listens any more once this has been dropped.
            lines
                .map_while(Result::ok)
                .try_for_each(|line| tell.send(line))
        });
        let (tell, problems) = channel();
        let stderr = git.take_stderr().context("git update-ref has no output")?;
        thread::spawn(move || {
            let mut said = Vec::new();
            let _ = BufReader::new(stderr).read_to_end(&mut said);
            tell.send(String::from_utf8_lossy(&said).trim().to_string())
        });

        let mut held = Self {
            git,
            input: Some(input),
            unread,
            answers,
            problems,
            limit,
            dirs,
            before,
            held: Vec::new(),
            reference: reference.to_string(),
            new: new.to_string(),
            has_begun_to_commit: false,
            has_given_up: false,
        };
        held.say(&format!("start\nupdate {reference} {new} {old}\nprepare\n"));
        held.wait_for_the_locks()?;
        Ok(held)
    }

    /// Git says `prepare: ok` when it has them all. Before version 2.34 it kept its answers to
    /// itself until its input ended, so there its input has to tell: Git only reads on when it
    /// is done with the last command. Once it has read all, it gets the first letter of the
    /// next one, and when that is gone as well, it is done with `prepare`. If that had failed,
    /// Git would have ended instead.
    ///
    /// The files that are the locks do not tell it. Git has written the new commit into that of
    /// the branch before it tries to lock the HEAD of the checkout, and the lock on that can
    /// be the one of somebody who is just making a commit.
    fn wait_for_the_locks(&mut self) -> anyhow::Result<()> {
        let deadline = Instant::now() + self.limit;
        loop {
            match self.next_answer(deadline, LOOK)? {
                Some(answer) if answer == "prepare: ok" => {
                    self.remember_locks();
                    return Ok(());
                }
                Some(_) => {}
                None if !self.has_read_all()? => {}
                None if self.has_begun_to_commit => {
                    self.remember_locks();
                    return Ok(());
                }
                None => {
                    self.say(&COMMIT[..1]);
                    self.has_begun_to_commit = true;
                }
            }
        }
    }

    /// Move the branch to the new commit. After an error, it may have moved all the same, and
    /// nothing keeps others from moving it further.
    pub fn release(mut self) -> anyhow::Result<()> {
        self.say(&COMMIT[usize::from(self.has_begun_to_commit)..]);
        // An older Git only answers after that.
        self.input = None;
        let deadline = Instant::now() + self.limit;
        loop {
            let answer = self.next_answer(deadline, self.limit)?;
            if answer.is_some_and(|answer| answer == "commit: ok") {
                return Ok(());
            }
        }
    }

    /// `None` if there is none for a `moment`. Fails if Git has ended, and with [`NoAnswer`]
    /// after the `deadline`.
    fn next_answer(
        &mut self,
        deadline: Instant,
        moment: Duration,
    ) -> anyhow::Result<Option<String>> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            self.has_given_up = true;
            return Err(NoAnswer(self.limit).into());
        }
        match self.answers.recv_timeout(left.min(moment)) {
            Ok(answer) => Ok(Some(answer)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => {
                let problems = self.problems.recv_timeout(left).unwrap_or_default();
                Err(anyhow!("git update-ref failed: {problems}"))
            }
        }
    }

    fn say(&mut self, text: &str) {
        if let Some(input) = &mut self.input {
            // This is far less than fits into a pipe, so it does not wait for Git.
            let _ = input.write_all(text.as_bytes());
        }
    }

    fn has_read_all(&self) -> anyhow::Result<bool> {
        let unread = ioctl_fionread(&self.unread).context("look what git update-ref has read")?;
        Ok(unread == 0)
    }

    /// Whether Git has ended after `limit` at most, with all that belongs to it. Its locks are
    /// gone then: it removes them before.
    fn has_ended_within(&self, limit: Duration) -> bool {
        let said = self.problems.recv_timeout(limit);
        !matches!(said, Err(RecvTimeoutError::Timeout))
    }

    /// The lock files that Git may hold while it updates the branch.
    fn lock_paths(&self) -> Vec<PathBuf> {
        self.dirs
            .as_ref()
            .map_or_else(Vec::new, |dirs| lock_paths(dirs, &self.reference))
    }

    fn branch_lock_path(&self) -> Option<PathBuf> {
        let dirs = self.dirs.as_ref()?;
        Some(dirs.common.join(format!("{}.lock", self.reference)))
    }

    /// Git has all the locks now, so those that are there are its own.
    fn remember_locks(&mut self) {
        self.held = existing_locks(&self.lock_paths());
    }

    /// The locks that Git holds and that are its own, not those of another process. Git writes
    /// the new commit into the branch lock before it tries to lock `HEAD`, and the checkout
    /// lock of a reftable repository has no content that tells whose it is.
    fn our_locks(&self) -> Vec<PathBuf> {
        let Some(branch) = self.branch_lock_path() else {
            return Vec::new();
        };
        let branch_ours =
            fs::read(&branch).is_ok_and(|content| content.trim_ascii() == self.new.as_bytes());
        let mut ours = Vec::new();
        for path in self.lock_paths() {
            let Some(identity) = identity_of(&path) else {
                continue;
            };
            let known = self
                .held
                .iter()
                .any(|lock| lock.path == path && lock.identity == identity);
            let was_there = self
                .before
                .iter()
                .any(|lock| lock.path == path && lock.identity == identity);
            let is_branch = path == branch;
            if known || (is_branch && branch_ours) {
                ours.push(path);
            } else if self.held.is_empty() && !was_there && !is_branch {
                let is_head = self
                    .dirs
                    .as_ref()
                    .is_some_and(|dirs| path == dirs.git.join("HEAD.lock"));
                // A reftable lock has no content to tell whose it is; `HEAD.lock` is only
                // Git's if the branch lock already carries the new commit.
                if !is_head || branch_ours {
                    ours.push(path);
                }
            }
        }
        ours
    }
}

impl Drop for HeldBranch {
    fn drop(&mut self) {
        // This is what usually ends it.
        self.input = None;
        let patience = if self.has_given_up {
            Duration::ZERO
        } else {
            self.limit
        };
        if !self.has_ended_within(patience) {
            // Git also removes its locks when it is told to end.
            self.git.end_group();
            if !self.has_ended_within(self.limit) {
                // It may be in the middle of removing them, and on a computer that busy not
                // at it for a while. Only a Git that holds one of these locks has something
                // to remove.
                let locks = self.our_locks();
                let grace = if locks.is_empty() {
                    Duration::ZERO
                } else {
                    removing(self.limit)
                };
                if !self.has_ended_within(grace) {
                    self.git.kill_group();
                    for lock in self.our_locks() {
                        // Still the one that Git had: nobody else has taken it since.
                        let _ = fs::remove_file(&lock);
                    }
                }
            }
        }
        if !matches!(self.git.wait_for(self.limit), Ok(Some(_))) {
            self.git.kill_group();
        }
    }
}

/// Where `update` runs Git, from `-C` of its arguments. `None` if there is none.
fn place_of(update: &Command) -> Option<PathBuf> {
    let mut args = update.get_args();
    while let Some(arg) = args.next() {
        if arg == "-C" {
            return args.next().map(PathBuf::from);
        }
    }
    None
}

/// Where Git keeps its files for the checkout at `place`, and those that all checkouts share.
fn directories_of(place: &Path) -> Option<Directories> {
    let mut command = Command::new("git");
    command.arg("--no-replace-objects").arg("-C").arg(place);
    command.args(["rev-parse", "--git-dir", "--git-common-dir"]);
    let output = process::output(&mut command).ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let mut lines = text.lines();
    Some(Directories {
        git: absolute(place, lines.next()?),
        common: absolute(place, lines.next()?),
    })
}

fn absolute(place: &Path, dir: &str) -> PathBuf {
    let dir = PathBuf::from(dir);
    // It is relative to where Git runs.
    if dir.is_absolute() {
        dir
    } else {
        place.join(dir)
    }
}

/// The lock files that Git may hold while it updates `reference` in the checkout that `dirs`
/// belongs to. The branch lock comes last, so that the branch stays locked while the rest go.
fn lock_paths(dirs: &Directories, reference: &str) -> Vec<PathBuf> {
    let mut paths = vec![
        dirs.git.join("HEAD.lock"),
        dirs.git.join("reftable/tables.list.lock"),
    ];
    if dirs.common != dirs.git {
        paths.push(dirs.common.join("reftable/tables.list.lock"));
    }
    paths.push(dirs.common.join(format!("{reference}.lock")));
    paths
}

fn existing_locks(paths: &[PathBuf]) -> Vec<Lock> {
    paths
        .iter()
        .filter_map(|path| {
            Some(Lock {
                path: path.clone(),
                identity: identity_of(path)?,
            })
        })
        .collect()
}

/// What tells `path` from a lock that another process puts there later.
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

/// How long Git gets to remove its locks before it is killed. Tests with a shorter limit for
/// answering do not wait a minute too.
fn removing(limit: Duration) -> Duration {
    #[cfg(test)]
    if tests::fake_git() {
        return limit * 2;
    }
    #[cfg(debug_assertions)]
    if std::env::var("HERDR_SCRUM_TEST_GIT_LIMIT_MS").is_ok() {
        return limit * 2;
    }
    REMOVING
}

/// The integration tests run a debug build, and do not wait that long for a Git that is stuck.
pub(super) fn limit() -> Duration {
    #[cfg(test)]
    if let Some(limit) = tests::limit() {
        return limit;
    }
    let own = std::env::var("HERDR_SCRUM_TEST_GIT_LIMIT_MS").ok();
    let own = own.filter(|_| cfg!(debug_assertions));
    own.and_then(|own| own.parse().ok())
        .map_or(LIMIT, Duration::from_millis)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    use std::cell::RefCell;
    use std::path::{Path, PathBuf};

    use rustix::process::Pid;

    use crate::process::{assert_gone, pid_in, with_enough_time};
    use crate::service::bundle::command;
    use crate::service::bundle::tests::{commit, git, identify, path};
    use crate::test_script::write_script;

    /// More than any machine needs.
    const LONG: Duration = Duration::from_secs(60);

    thread_local! {
        /// What this thread asks instead of `git` to hold a branch, and how long it waits.
        static GIT: RefCell<Option<(PathBuf, Duration)>> = const { RefCell::new(None) };
    }

    pub(super) fn replace_git(update: &mut Command) {
        if let Some((git, _)) = GIT.with_borrow(Clone::clone) {
            let mut other = Command::new(git);
            other.args(update.get_args());
            *update = other;
        }
    }

    pub(super) fn limit() -> Option<Duration> {
        GIT.with_borrow(|git| git.as_ref().map(|(_, limit)| *limit))
    }

    pub(super) fn fake_git() -> bool {
        GIT.with_borrow(|git| git.is_some())
    }

    /// The usual Git again once this is dropped.
    pub struct OtherGit;

    impl Drop for OtherGit {
        fn drop(&mut self) {
            GIT.set(None);
        }
    }

    /// Have this thread hold branches with this `script`, which is written to `dir`.
    #[must_use]
    pub fn use_git(dir: &Path, script: &str, limit: Duration) -> OtherGit {
        let git = dir.join("other-git");
        write_script(&git, script);
        GIT.set(Some((git, limit)));
        OtherGit
    }

    /// The same with a Git that keeps its answers to itself until its input ends, as it was
    /// before version 2.34.
    #[must_use]
    pub fn use_an_old_git(dir: &Path) -> OtherGit {
        let script = "#!/bin/sh\nanswers=$(git \"$@\")\ncode=$?\n\
                      [ -z \"$answers\" ] || echo \"$answers\"\nexit $code\n";
        use_git(dir, script, LONG)
    }

    /// A repository with `main` checked out at the first of two commits.
    struct Repository {
        dir: tempfile::TempDir,
        repo: PathBuf,
        commits: [String; 2],
    }

    impl Repository {
        fn new() -> Self {
            Self::with_ref_format(None).expect("initialize a repository")
        }

        /// A repository that keeps its branches in reftable tables, if this Git can make one.
        fn reftable() -> Option<Self> {
            Self::with_ref_format(Some("reftable"))
        }

        fn with_ref_format(ref_format: Option<&str>) -> Option<Self> {
            let dir = tempfile::tempdir().expect("tempdir");
            let repo = dir.path().join("repo");
            let mut init = Command::new("git");
            init.args(["init", "-q", "-b", "main"]);
            if let Some(ref_format) = ref_format {
                init.arg("--ref-format").arg(ref_format);
            }
            init.arg(path(&repo));
            let output = process::output(&mut init).expect("run git init");
            if !output.status.success() {
                return None;
            }
            identify(&repo);
            let commits = ["old", "new"].map(|name| commit(&repo, name));
            git(&repo, &["reset", "-q", "--hard", &commits[0]]);
            Some(Self { dir, repo, commits })
        }

        fn hold(&self) -> anyhow::Result<HeldBranch> {
            let update = command(&self.repo, &["update-ref", "--stdin"]);
            let [old, new] = &self.commits;
            HeldBranch::take(update, "refs/heads/main", [old, new])
        }

        /// Whether somebody else can move the branch, and with it the HEAD.
        fn can_move(&self) -> bool {
            let [old, _] = &self.commits;
            let mut update = command(&self.repo, &["update-ref", "refs/heads/main", old, old]);
            process::output(&mut update)
                .expect("run git")
                .status
                .success()
        }

        fn at(&self) -> String {
            git(&self.repo, &["rev-parse", "main"])
        }

        fn locks(&self) -> [bool; 2] {
            ["HEAD.lock", "refs/heads/main.lock"]
                .map(|lock| self.repo.join(".git").join(lock).exists())
        }

        /// It was given up, and nothing of it is left.
        fn assert_stuck(&self, held: anyhow::Result<HeldBranch>) {
            let error = held.err().expect("no answer");
            assert!(error.is::<NoAnswer>(), "{error:#}");
            assert_eq!(self.locks(), [false; 2]);
            assert_eq!(self.at(), self.commits[0]);
        }

        fn pid(&self, name: &str) -> Option<Pid> {
            pid_in(&self.dir.path().join(name))
        }
    }

    #[test]
    fn a_branch_is_held_until_it_is_released_or_dropped() {
        for is_old in [false, true] {
            let repository = Repository::new();
            let _git = is_old.then(|| use_an_old_git(repository.dir.path()));
            let [old, new] = &repository.commits;

            let held = repository.hold().expect("hold it");
            assert!(held.has_begun_to_commit || !is_old, "it has answered");
            assert_eq!(repository.locks(), [true; 2]);
            assert!(!repository.can_move());
            drop(held);
            assert_eq!(repository.locks(), [false; 2]);
            assert_eq!(repository.at(), *old);
            assert!(repository.can_move());

            let held = repository.hold().expect("hold it again");
            assert_eq!(repository.at(), *old);
            held.release().expect("release it");
            assert_eq!(repository.locks(), [false; 2]);
            assert_eq!(repository.at(), *new);

            let error = repository.hold().err().expect("it is not at the old one");
            let error = error.to_string();
            assert!(error.contains("git update-ref failed: fatal: "), "{error}");
            assert_eq!(repository.locks(), [false; 2]);
        }
    }

    /// Git gets the lock on the branch first. The other one is that of somebody else.
    #[test]
    fn a_branch_is_not_held_as_long_as_somebody_else_has_the_head() {
        for is_old in [false, true] {
            let repository = Repository::new();
            let _git = is_old.then(|| use_an_old_git(repository.dir.path()));
            // Longer than any test takes, so that Git waits for it.
            let settings = ["config", "core.filesRefLockTimeout", "60000"];
            git(&repository.repo, &settings);
            let head = repository.repo.join(".git/HEAD.lock");
            std::fs::write(&head, "").expect("lock");
            thread::scope(|scope| {
                let (tell, unlocks) = channel();
                let (repository, head) = (&repository, &head);
                scope.spawn(move || {
                    // Its lock on the branch has the new commit from the beginning.
                    let lock = repository.repo.join(".git/refs/heads/main.lock");
                    let started = Instant::now();
                    while std::fs::read(&lock).unwrap_or_default().is_empty() {
                        assert!(started.elapsed() < LONG, "it does not begin");
                        thread::sleep(Duration::from_millis(1));
                    }
                    thread::sleep(20 * LOOK);
                    tell.send(()).expect("tell");
                    std::fs::remove_file(head).expect("unlock");
                });
                let held = repository.hold().expect("hold it");
                unlocks.try_recv().expect("somebody else still had it");
                assert_eq!(repository.locks(), [true; 2]);
                drop(held);
            });
        }
    }

    #[test]
    fn a_git_that_never_answers_is_given_up() {
        with_enough_time(|limit| {
            let repository = Repository::new();
            let dir = repository.dir.path();
            let script = format!("#!/bin/sh\necho $$ >'{}/pid'\nexec sleep 600\n", path(dir));
            let _git = use_git(dir, &script, limit);

            let started = Instant::now();
            repository.assert_stuck(repository.hold());

            assert!(started.elapsed() >= limit);
            assert_gone(repository.pid("pid")?);
            Some(())
        });
    }

    /// It even has the locks, but does not get any further. So does all that belongs to it.
    #[test]
    fn a_git_that_is_stuck_with_its_locks_does_not_keep_them() {
        with_enough_time(|limit| {
            let repository = Repository::new();
            let dir = repository.dir.path();
            // `sleep` keeps the input of Git open, also after the one of the script has ended.
            let script = format!(
                "#!/bin/sh\ncd '{}'\nexec 3<&0\n\
                 {{ head -n 3 <&3; echo $$ >pid; exec sleep 600; }} | git \"$@\" >/dev/null &\n\
                 until [ -e repo/.git/HEAD.lock ]; do sleep 0.01; done\n\
                 touch has-locks\nwait\n",
                path(dir)
            );
            let _git = use_git(dir, &script, limit);

            repository.assert_stuck(repository.hold());

            assert_gone(repository.pid("pid")?);
            dir.join("has-locks").exists().then_some(())
        });
    }

    /// A Git that has the locks and removes them only a while after it was told to end, as a
    /// Git on a very busy computer does. Killing it then would leave the lock on the branch.
    #[test]
    fn a_git_that_takes_its_time_to_remove_its_locks_is_not_killed_before() {
        // A busy computer may not get as far as the locks within the first limit.
        for limit in [200, 400, 800, 1600, 3200].map(Duration::from_millis) {
            let repository = Repository::new();
            let dir = repository.dir.path();
            // Longer than the limit after which Git is given up.
            let takes = limit.as_secs_f32() * 1.5;
            let script = format!(
                "#!/bin/sh\ncd '{}'\necho $$ >pid\n\
                 trap 'sleep {takes}; rm -f repo/.git/HEAD.lock repo/.git/refs/heads/main.lock; \
                 exit 0' TERM\n\
                 read start; read update; read prepare\n\
                 new=$(echo \"$update\" | cut -d' ' -f3)\n\
                 mkdir -p repo/.git/refs/heads\n\
                 printf '%s\\n' \"$new\" > repo/.git/refs/heads/main.lock\n\
                 : > repo/.git/HEAD.lock\n\
                 touch has-locks\n\
                 while :; do sleep 0.01; done\n",
                path(dir)
            );
            let _git = use_git(dir, &script, limit);

            let held = repository.hold();
            let locks = dir.join("has-locks").exists();
            let (Some(pid), true) = (repository.pid("pid"), locks) else {
                continue;
            };
            repository.assert_stuck(held);
            assert_gone(pid);
            return;
        }
        panic!("it got far enough within 3.2 s");
    }

    #[test]
    fn a_git_that_does_not_want_to_end_is_killed() {
        with_enough_time(|limit| {
            let repository = Repository::new();
            let dir = repository.dir.path();
            let script = format!(
                "#!/bin/sh\ntrap '' TERM\necho $$ >'{}/pid'\nexec sleep 600\n",
                path(dir)
            );
            let _git = use_git(dir, &script, limit);

            repository.assert_stuck(repository.hold());

            assert_gone(repository.pid("pid")?);
            Some(())
        });
    }

    /// Git ignores the signal, and is killed while it has the locks. The lock on `HEAD` goes
    /// as well as the one on the branch.
    #[test]
    fn a_git_that_is_killed_removes_its_lock_on_the_head() {
        with_enough_time(|limit| {
            let repository = Repository::new();
            let dir = repository.dir.path();
            let script = format!(
                "#!/bin/sh\ntrap '' TERM\ncd '{}'\necho $$ >pid\n\
                 read start; read update; read prepare\n\
                 new=$(echo \"$update\" | cut -d' ' -f3)\n\
                 mkdir -p repo/.git/refs/heads\n\
                 printf '%s\\n' \"$new\" > repo/.git/refs/heads/main.lock\n\
                 : > repo/.git/HEAD.lock\n\
                 touch has-locks\nwhile :; do sleep 0.01; done\n",
                path(dir)
            );
            let _git = use_git(dir, &script, limit);

            let held = repository.hold();
            if !dir.join("has-locks").exists() {
                return None;
            }
            let error = held.err().expect("no answer");
            assert!(error.is::<NoAnswer>(), "{error:#}");
            assert_eq!(repository.locks(), [false; 2]);
            assert_gone(repository.pid("pid")?);
            Some(())
        });
    }

    /// Another process has the lock on `HEAD`. Our Git is killed while it holds the branch lock,
    /// and the other process's lock stays.
    #[test]
    fn a_lock_of_somebody_else_on_the_head_stays_when_git_is_killed() {
        with_enough_time(|limit| {
            let repository = Repository::new();
            let dir = repository.dir.path();
            let head = repository.repo.join(".git/HEAD.lock");
            fs::write(&head, "").expect("lock");
            let script = format!(
                "#!/bin/sh\ntrap '' TERM\ncd '{}'\necho $$ >pid\n\
                 read start; read update; read prepare\n\
                 new=$(echo \"$update\" | cut -d' ' -f3)\n\
                 mkdir -p repo/.git/refs/heads\n\
                 printf '%s\\n' \"$new\" > repo/.git/refs/heads/main.lock\n\
                 touch has-locks\nwhile :; do sleep 0.01; done\n",
                path(dir)
            );
            let _git = use_git(dir, &script, limit);

            let held = repository.hold();
            if !dir.join("has-locks").exists() {
                return None;
            }
            let error = held.err().expect("no answer");
            assert!(error.is::<NoAnswer>(), "{error:#}");
            assert!(!repository.repo.join(".git/refs/heads/main.lock").exists());
            assert!(head.exists(), "somebody else's lock stays");
            assert_gone(repository.pid("pid")?);
            Some(())
        });
    }

    /// A repository that keeps its branches in reftable tables has another lock file.
    #[test]
    fn a_git_that_is_killed_removes_the_reftable_lock() {
        if Repository::reftable().is_none() {
            return;
        }
        with_enough_time(|limit| {
            let repository = Repository::reftable()?;
            let dir = repository.dir.path();
            let lock = repository.repo.join(".git/reftable/tables.list.lock");
            let script = format!(
                "#!/bin/sh\ntrap '' TERM\ncd '{}'\necho $$ >pid\n\
                 read start; read update; read prepare\n\
                 mkdir -p repo/.git/reftable\n\
                 : > repo/.git/reftable/tables.list.lock\n\
                 touch has-locks\nwhile :; do sleep 0.01; done\n",
                path(dir)
            );
            let _git = use_git(dir, &script, limit);

            let held = repository.hold();
            if !dir.join("has-locks").exists() {
                return None;
            }
            let error = held.err().expect("no answer");
            assert!(error.is::<NoAnswer>(), "{error:#}");
            assert!(!lock.exists());
            assert_gone(repository.pid("pid")?);
            Some(())
        });
    }

    /// The reftable lock of another process stays when our Git is killed.
    #[test]
    fn a_reftable_lock_of_somebody_else_stays_when_git_is_killed() {
        if Repository::reftable().is_none() {
            return;
        }
        with_enough_time(|limit| {
            let repository = Repository::reftable()?;
            let dir = repository.dir.path();
            let lock = repository.repo.join(".git/reftable/tables.list.lock");
            fs::create_dir_all(lock.parent().expect("a directory")).expect("mkdir");
            fs::write(&lock, "").expect("lock");
            let script = format!(
                "#!/bin/sh\ntrap '' TERM\necho $$ >'{}/pid'\nexec sleep 600\n",
                path(dir)
            );
            let _git = use_git(dir, &script, limit);

            let held = repository.hold();
            let error = held.err().expect("no answer");
            assert!(error.is::<NoAnswer>(), "{error:#}");
            assert!(lock.exists(), "somebody else's lock stays");
            assert_gone(repository.pid("pid")?);
            Some(())
        });
    }
}
