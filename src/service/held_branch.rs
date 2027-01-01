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
    /// Whether the branches are kept in reftable tables.
    reftable: bool,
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
    /// The locks that Git had when it had all of them.
    held: Vec<Lock>,
    /// The full name of the branch that Git locks.
    reference: String,
    /// Whether Git has got the first letter of [`COMMIT`] already.
    has_begun_to_commit: bool,
    has_given_up: bool,
}

impl HeldBranch {
    /// Have Git lock the branch. It is only held once [`Self::wait_for_the_locks`] says so. To drop
    /// this can take much longer than that, if Git is stuck.
    ///
    /// `update` is `git update-ref --stdin`, and `reference` the full name of the branch. `limit`
    /// is how long each answer may take, see [`limit`].
    pub fn begin(
        limit: Duration,
        mut update: Command,
        reference: &str,
        [old, new]: [&str; 2],
    ) -> anyhow::Result<Self> {
        #[cfg(test)]
        tests::replace_git(&mut update);
        let place = place_of(&update);
        let dirs = place.as_deref().and_then(directories_of);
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
            held: Vec::new(),
            reference: reference.to_string(),
            has_begun_to_commit: false,
            has_given_up: false,
        };
        held.say(&format!("start\nupdate {reference} {new} {old}\nprepare\n"));
        Ok(held)
    }

    /// Git says `prepare: ok` when it has them all. Before version 2.34 it kept its answers to
    /// itself until its input ended, so there its input has to tell: Git only reads on when it
    /// is done with the last command. Once it has read all, it gets the first letter of the
    /// next one, and when that is gone as well, it is done with `prepare`. If that had failed,
    /// Git would have ended instead.
    ///
    /// The files that are the locks do not tell whose they are, and another process may hold
    /// `HEAD.lock` or one of the tables while this Git updates another branch. So only what is
    /// known from that answer is its own.
    ///
    /// Fails if the branch is not at the old commit any more, and with [`NoAnswer`] if Git is stuck.
    /// Then it may still get the locks, but it never moves the branch.
    pub fn wait_for_the_locks(&mut self) -> anyhow::Result<()> {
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

    /// Whether this checkout is on the branch that is being updated, so that Git also locks its
    /// `HEAD`.
    fn head_is_the_branch(&self) -> bool {
        let Some(dirs) = &self.dirs else {
            return false;
        };
        let wanted = format!("ref: {}", self.reference);
        fs::read_to_string(dirs.git.join("HEAD")).is_ok_and(|head| head.trim_end() == wanted)
    }

    /// Git has confirmed `prepare`, so the locks that this update takes are its own. Another
    /// process may hold `HEAD.lock` or the lock of another branch at the same time.
    fn remember_locks(&mut self) {
        self.held = self.locks_there();
    }

    /// What is at the places where this update takes its locks. Before Git has confirmed
    /// `prepare`, it can be that of another process.
    fn locks_there(&self) -> Vec<Lock> {
        let Some(dirs) = &self.dirs else {
            return Vec::new();
        };
        let mut paths = Vec::new();
        if dirs.reftable {
            paths.push(dirs.git.join("reftable/tables.list.lock"));
            if dirs.common != dirs.git {
                paths.push(dirs.common.join("reftable/tables.list.lock"));
            }
        } else {
            if self.head_is_the_branch() {
                paths.push(dirs.git.join("HEAD.lock"));
            }
            paths.push(dirs.common.join(format!("{}.lock", self.reference)));
        }
        existing_locks(&paths)
    }

    /// The locks that Git has and still holds. Another process could have put a new lock where
    /// one of them was, so that one is not the same lock any more.
    fn our_locks(&self) -> Vec<PathBuf> {
        self.held
            .iter()
            .filter(|lock| identity_of(&lock.path).as_deref() == Some(lock.identity.as_str()))
            .map(|lock| lock.path.clone())
            .collect()
    }

    /// Git may have confirmed `prepare` after it was given up, or after its input was closed.
    fn remember_late_locks(&mut self) {
        if !self.held.is_empty() {
            return;
        }
        let mut confirmed = false;
        while let Ok(answer) = self.answers.try_recv() {
            confirmed |= answer == "prepare: ok";
        }
        confirmed |= self.has_begun_to_commit && self.has_read_all().unwrap_or(false);
        if confirmed {
            self.remember_locks();
        }
    }
}

impl Drop for HeldBranch {
    fn drop(&mut self) {
        self.remember_late_locks();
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
                self.remember_late_locks();
                // It may be in the middle of removing them, and on a computer that busy not
                // at it for a while. Only a Git that holds one of these locks has something
                // to remove. If it has not confirmed that it has them, they can be those of
                // another process: then it gets the time as well, but nothing is removed below.
                let grace = if self.locks_there().is_empty() {
                    Duration::ZERO
                } else {
                    removing(self.limit)
                };
                if !self.has_ended_within(grace) {
                    self.git.kill_group();
                    self.remember_late_locks();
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
    if let Some(dirs) = directories_with_format(place) {
        return Some(dirs);
    }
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
        reftable: false,
    })
}

/// The same with the format of the references, which older Git cannot tell.
fn directories_with_format(place: &Path) -> Option<Directories> {
    let mut command = Command::new("git");
    command.arg("--no-replace-objects").arg("-C").arg(place);
    command.args([
        "rev-parse",
        "--git-dir",
        "--git-common-dir",
        "--show-ref-format",
    ]);
    let output = process::output(&mut command).ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let mut lines = text.lines();
    Some(Directories {
        git: absolute(place, lines.next()?),
        common: absolute(place, lines.next()?),
        reftable: lines.next() == Some("reftable"),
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
    // A release build has neither of the shorter limits; `limit` is there for them.
    let _ = limit;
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
    use crate::test_fake::write_fake;
    use crate::test_script::while_test_runs;

    /// More than any machine needs. It is only the limit of a wait for something that has to
    /// happen: a busy machine can take long, and a program that does nothing fails instead of
    /// waiting forever.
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
        write_fake(&git, script);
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
            self.hold_ref("refs/heads/main")
        }

        fn hold_ref(&self, reference: &str) -> anyhow::Result<HeldBranch> {
            let update = command(&self.repo, &["update-ref", "--stdin"]);
            let [old, new] = &self.commits;
            let mut held = HeldBranch::begin(super::limit(), update, reference, [old, new])?;
            held.wait_for_the_locks()?;
            Ok(held)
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

    /// `None` if Git was given up before it had the locks: on a busy computer, it takes longer.
    fn in_time(held: anyhow::Result<HeldBranch>) -> Option<HeldBranch> {
        match held {
            Err(error) if error.is::<NoAnswer>() => None,
            held => Some(held.expect("it has the locks")),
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
                        // LONG only keeps Git that never gets there from hanging the test.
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
            let test_runs = while_test_runs(dir);
            let script = format!(
                "#!/bin/sh\necho $$ >'{}/pid'\nwhile {test_runs}; do sleep 0.05; done\n",
                path(dir)
            );
            let _git = use_git(dir, &script, limit);

            let started = Instant::now();
            repository.assert_stuck(repository.hold());

            // A lower bound: a busy machine only waits longer than the limit.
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
            let test_runs = while_test_runs(dir);
            let script = format!(
                "#!/bin/sh\ncd '{}'\nexec 3<&0\n\
                 {{ head -n 3 <&3; echo $$ >pid; while {test_runs}; do sleep 0.05; done; }} \
                 | git \"$@\" >/dev/null &\n\
                 until [ -e repo/.git/HEAD.lock ]; do {test_runs} || break; sleep 0.01; done\n\
                 touch has-locks\nwait\n",
                path(dir)
            );
            let _git = use_git(dir, &script, limit);

            let held = repository.hold();
            // Git removes its locks when it is told to end. On a busy computer it may not get
            // to that within this limit and be killed before. A larger limit tries again.
            if matches!(&held, Err(error) if error.is::<NoAnswer>())
                && repository.locks() != [false; 2]
            {
                return None;
            }
            repository.assert_stuck(held);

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
                 echo 'prepare: ok'\n\
                 while {test_runs}; do sleep 0.01; done\n",
                path(dir),
                test_runs = while_test_runs(dir),
            );
            let _git = use_git(dir, &script, limit);

            let Some(held) = in_time(repository.hold()) else {
                continue;
            };
            let pid = repository.pid("pid").expect("it has written that first");
            drop(held);
            assert_eq!(repository.locks(), [false; 2]);
            assert_eq!(repository.at(), repository.commits[0]);
            assert_gone(pid);
            return;
        }
        panic!("it got far enough within 3.2 s");
    }

    /// The same for a Git that was given up before it could say that it has the locks. Nobody
    /// can tell whose they are then, so nobody else would remove them.
    #[test]
    fn a_git_that_has_not_confirmed_its_locks_gets_time_to_remove_them_as_well() {
        // A busy computer may not get as far as the locks within the first limit.
        for limit in [200, 400, 800, 1600, 3200].map(Duration::from_millis) {
            let repository = Repository::new();
            let dir = repository.dir.path();
            // Longer than the limit after which Git is given up.
            let takes = limit.as_secs_f32() * 1.5;
            let script = format!(
                "#!/bin/sh\ncd '{}'\necho $$ >pid\n\
                 trap 'sleep {takes}; rm -f repo/.git/HEAD.lock repo/.git/refs/heads/main.lock; \
                 touch removed; exit 0' TERM\n\
                 : > repo/.git/refs/heads/main.lock\n\
                 : > repo/.git/HEAD.lock\n\
                 touch has-locks\n\
                 while {test_runs}; do sleep 0.01; done\n",
                path(dir),
                test_runs = while_test_runs(dir),
            );
            let _git = use_git(dir, &script, limit);

            let held = repository.hold();
            if !dir.join("has-locks").exists() {
                continue;
            }
            // On a busy computer the trap of the script may not get to remove the locks in
            // time, and Git is killed before. That leaves the lock on the branch. A larger
            // limit tries again.
            if matches!(&held, Err(error) if error.is::<NoAnswer>())
                && (repository.locks() != [false; 2] || !dir.join("removed").exists())
            {
                continue;
            }
            repository.assert_stuck(held);
            assert!(dir.join("removed").exists(), "it was killed before");
            assert_gone(repository.pid("pid").expect("it has written that first"));
            return;
        }
        panic!("it got far enough and removed its locks within 3.2 s");
    }

    #[test]
    fn a_git_that_does_not_want_to_end_is_killed() {
        with_enough_time(|limit| {
            let repository = Repository::new();
            let dir = repository.dir.path();
            let script = format!(
                "#!/bin/sh\ntrap '' TERM\necho $$ >'{}/pid'\nwhile {test_runs}; do sleep 0.05; done\n",
                path(dir),
                test_runs = while_test_runs(dir),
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
                 touch has-locks\n\
                 echo 'prepare: ok'\nwhile {test_runs}; do sleep 0.01; done\n",
                path(dir),
                test_runs = while_test_runs(dir),
            );
            let _git = use_git(dir, &script, limit);

            let held = in_time(repository.hold())?;
            assert!(dir.join("has-locks").exists());
            drop(held);
            assert_eq!(repository.locks(), [false; 2]);
            assert_gone(repository.pid("pid")?);
            Some(())
        });
    }

    /// Another process has prepared `main`. Our update of `side`, which is not checked out,
    /// does not take its locks, and they stay when our Git is killed.
    #[test]
    fn a_lock_of_somebody_else_on_the_head_stays_when_git_is_killed() {
        with_enough_time(|limit| {
            let repository = Repository::new();
            let dir = repository.dir.path();
            let git_dir = repository.repo.join(".git");
            let head = git_dir.join("HEAD.lock");
            let main_lock = git_dir.join("refs/heads/main.lock");
            fs::write(&head, "").expect("lock");
            fs::write(&main_lock, format!("{}\n", repository.commits[1])).expect("lock");
            let script = format!(
                "#!/bin/sh\ntrap '' TERM\ncd '{}'\necho $$ >pid\n\
                 read start; read update; read prepare\n\
                 new=$(echo \"$update\" | cut -d' ' -f3)\n\
                 mkdir -p repo/.git/refs/heads\n\
                 printf '%s\\n' \"$new\" > repo/.git/refs/heads/side.lock\n\
                 touch has-locks\n\
                 echo 'prepare: ok'\nwhile {test_runs}; do sleep 0.01; done\n",
                path(dir),
                test_runs = while_test_runs(dir),
            );
            let _git = use_git(dir, &script, limit);

            let held = in_time(repository.hold_ref("refs/heads/side"))?;
            assert!(dir.join("has-locks").exists());
            drop(held);
            assert!(!git_dir.join("refs/heads/side.lock").exists());
            assert!(head.exists(), "somebody else's lock stays");
            assert!(main_lock.exists(), "somebody else's lock stays");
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
                 touch has-locks\n\
                 echo 'prepare: ok'\nwhile {test_runs}; do sleep 0.01; done\n",
                path(dir),
                test_runs = while_test_runs(dir),
            );
            let _git = use_git(dir, &script, limit);

            let held = in_time(repository.hold())?;
            assert!(dir.join("has-locks").exists());
            drop(held);
            assert!(!lock.exists());
            assert_gone(repository.pid("pid")?);
            Some(())
        });
    }

    /// The reftable lock of another process, taken after our Git started but before it
    /// prepared, stays when our Git is killed.
    #[test]
    fn a_reftable_lock_of_somebody_else_stays_when_git_is_killed() {
        if Repository::reftable().is_none() {
            return;
        }
        with_enough_time(|limit| {
            let repository = Repository::reftable()?;
            let dir = repository.dir.path();
            let lock = repository.repo.join(".git/reftable/tables.list.lock");
            let script = format!(
                "#!/bin/sh\ntrap '' TERM\ncd '{}'\necho $$ >pid\n\
                 ( sleep 0.05; mkdir -p repo/.git/reftable; \
                   : > repo/.git/reftable/tables.list.lock; touch has-other ) &\n\
                 while {test_runs}; do sleep 0.05; done\n",
                path(dir),
                test_runs = while_test_runs(dir),
            );
            let _git = use_git(dir, &script, limit);

            let held = repository.hold();
            if !dir.join("has-other").exists() {
                return None;
            }
            let error = held.err().expect("no answer");
            assert!(error.is::<NoAnswer>(), "{error:#}");
            assert!(lock.exists(), "somebody else's lock stays");
            assert_gone(repository.pid("pid")?);
            Some(())
        });
    }

    /// Another update of `main` to the same commit has the locks with the same content.
    /// They stay when our Git is killed before it prepared.
    #[test]
    fn locks_of_another_update_to_the_same_commit_stay_when_git_is_killed() {
        with_enough_time(|limit| {
            let repository = Repository::new();
            let dir = repository.dir.path();
            let git_dir = repository.repo.join(".git");
            let new = &repository.commits[1];
            let script = format!(
                "#!/bin/sh\ntrap '' TERM\ncd '{}'\necho $$ >pid\n\
                 ( sleep 0.05; mkdir -p repo/.git/refs/heads; \
                   printf '%s\\n' '{new}' > repo/.git/refs/heads/main.lock; \
                   : > repo/.git/HEAD.lock; touch has-other ) &\n\
                 while {test_runs}; do sleep 0.05; done\n",
                path(dir),
                test_runs = while_test_runs(dir),
            );
            let _git = use_git(dir, &script, limit);

            let held = repository.hold();
            if !dir.join("has-other").exists() {
                return None;
            }
            let error = held.err().expect("no answer");
            assert!(error.is::<NoAnswer>(), "{error:#}");
            assert_eq!(repository.locks(), [true; 2]);
            assert_eq!(
                fs::read_to_string(git_dir.join("refs/heads/main.lock"))
                    .expect("read")
                    .trim(),
                new
            );
            assert_gone(repository.pid("pid")?);
            Some(())
        });
    }
}
