//! The last step after commits have arrived from the Main Machine: the branch of this
//! computer follows to where it is there.
//!
//! [`fast_forward`] only does that if it takes nothing away from the human. Otherwise
//! nothing changes at all, and it says why. What has arrived is at `refs/remotes/hub/`, see
//! [`super::bundle`], and stays there for them.

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::thread;
use std::time::Duration;

use anyhow::{Context, anyhow};

use super::bundle::{
    Destination, command, directory_in, finished, git, line_of, objects_of, without_hooks,
};
use super::finalize::{rev_parse, take_turn};
use crate::process;

/// How often to try, and how long to wait in between: two seconds in all. An editor locks
/// the index for a moment whenever it refreshes its Git status.
const ATTEMPTS: usize = 10;
const PAUSE: Duration = Duration::from_millis(200);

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

    #[error("{} has uncommitted changes", .checkout.display())]
    UncommittedChanges { checkout: PathBuf },

    /// The `files` are relative to the checkout. Git may ignore them.
    #[error("untracked files in {} would be overwritten: {}", .checkout.display(), list(.files))]
    UntrackedFiles {
        checkout: PathBuf,
        files: Vec<PathBuf>,
    },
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
/// It fails if nothing has arrived yet, if Git cannot write one of the files, or if somebody
/// else keeps it from doing so for two seconds. Nothing has changed then either. Before
/// that, it waits for as long as a merge or the creation of a Worktree takes in this
/// repository.
pub fn fast_forward(repo: &Path, branch: &str) -> anyhow::Result<FastForward> {
    // A Finalizer moves the same branch, in the same checkout.
    let _turn = take_turn(repo)?;
    let mut attempt = 1;
    loop {
        let step = match Step::find(repo, branch)? {
            Ok(step) => step,
            Err(outcome) => return Ok(outcome),
        };
        step.rehearse()?;
        match step.take() {
            Ok(()) => return Ok(FastForward::Advanced(step.commits)),
            // If the human has just done something here, the next look tells what.
            Err(_) if attempt < ATTEMPTS => thread::sleep(PAUSE),
            Err(error) => return Err(error),
        }
        attempt += 1;
    }
}

/// What [`fast_forward`] would come to now, without doing it. This waits for nobody.
pub fn look(repo: &Path, branch: &str) -> anyhow::Result<FastForward> {
    let step = Step::find(repo, branch)?;
    Ok(step.map_or_else(
        |outcome| outcome,
        |step| FastForward::Advanced(step.commits),
    ))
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
    /// The files that `new` has and `old` has not.
    added: Vec<PathBuf>,
    /// The checkouts on the branch. Git allows several if one insists.
    checkouts: Vec<PathBuf>,
    /// What every command here needs that writes something, so that no hook runs.
    settings: Vec<String>,
}

impl Step {
    /// Only looks. The inner error is what to answer if there is no step to take.
    fn find(repo: &Path, branch: &str) -> anyhow::Result<Result<Self, FastForward>> {
        let arrived = Destination::Branch(branch).reference();
        let new = rev_parse(repo, &arrived)
            .with_context(|| format!("nothing has arrived for the branch {branch} yet"))?;
        let stayed = |reason, behind| Ok(Err(FastForward::Stayed { reason, behind }));

        // The name can stand for another branch, which is then the one that is checked out.
        let name = format!("refs/heads/{branch}");
        let name = ["rev-parse", "--verify", "--symbolic-full-name", &name];
        let reference = git(repo, &name).map(|name| line_of(&name));
        // It is empty for something like `main~1`.
        let reference = reference.ok().filter(|name| !name.is_empty());
        let found = reference.and_then(|name| Some((rev_parse(repo, &name)?, name)));
        let Some((old, reference)) = found else {
            return stayed(Reason::NoBranch, count(repo, &[&new])?);
        };
        if old == new {
            return Ok(Err(FastForward::Unchanged));
        }
        let behind = count(repo, &[&new, &format!("^{old}")])?;

        let worktrees = worktrees(repo)?;
        for worktree in &worktrees {
            if worktree.is_unfinished(&reference)? {
                let checkout = worktree.path.clone();
                return stayed(Reason::Unfinished { checkout }, behind);
            }
        }
        let ahead = count(repo, &[&old, &format!("^{new}")])?;
        if ahead > 0 {
            let own = own_commits(repo, &old, &new, &arrived)?;
            let reason = if own < ahead {
                Reason::Rewritten { own }
            } else {
                Reason::OwnCommits(own)
            };
            return stayed(reason, behind);
        }
        let checkouts = on_branch(worktrees, &reference);
        for checkout in &checkouts {
            if has_changes(checkout)? {
                let checkout = checkout.clone();
                return stayed(Reason::UncommittedChanges { checkout }, behind);
            }
        }
        let added = [
            "diff-tree",
            "-r",
            "-z",
            "--name-only",
            "--no-renames",
            "--diff-filter=A",
            &old,
            &new,
        ];
        let added = git(repo, &read_only(&added))?;
        let added = paths(&added);
        for checkout in &checkouts {
            let files = in_the_way(checkout, &added)?;
            if !files.is_empty() {
                let checkout = checkout.clone();
                return stayed(Reason::UntrackedFiles { checkout, files }, behind);
            }
        }
        let mut settings = without_hooks(checkouts.first().map_or(repo, |it| it.as_path()));
        // This can be a hook as well.
        settings.extend(["-c", "core.fsmonitor=false"].map(str::to_string));
        Ok(Ok(Self {
            settings,
            repo: repo.to_path_buf(),
            reference,
            old,
            new,
            commits: behind,
            added,
            checkouts,
        }))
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
    fn write_files(&self, checkout: &Path, from: &str, to: &str) -> Command {
        let read = ["read-tree", "-m", "-u", "--no-recurse-submodules", from, to];
        self.command(checkout, &read)
    }

    /// Write the files that are new to an empty directory, to see whether that works.
    ///
    /// A filter can fail in the middle, such as that of Git LFS when it cannot get a file.
    /// In the checkout, Git would leave behind what it has written until then.
    fn rehearse(&self) -> anyhow::Result<()> {
        for checkout in &self.checkouts {
            let directory = directory_in(&objects_of(&self.repo)?)?;
            let files = directory.path().join("files");
            fs::create_dir(&files).with_context(|| format!("create {}", files.display()))?;
            let begin = self.command(checkout, &["read-tree", &self.old]);
            for command in [begin, self.write_files(checkout, &self.old, &self.new)] {
                let mut command = command;
                command.env("GIT_INDEX_FILE", directory.path().join("index"));
                run(command.env("GIT_WORK_TREE", &files))?;
            }
        }
        Ok(())
    }

    /// Do it, or leave everything as it is.
    ///
    /// `git merge --ff-only` moves the branch last. A commit that the human makes just before
    /// that would contain the new files as if they were theirs, and one that they make while
    /// the files are written would leave a checkout that does not fit its branch. So here
    /// nobody can move the branch from before the first file until after the last one: Git
    /// refuses their commit, and what they have staged stays staged.
    fn take(&self) -> anyhow::Result<()> {
        for checkout in &self.checkouts {
            // Otherwise Git takes a file that was only touched for one with changes.
            let refresh = ["update-index", "-q", "--ignore-submodules", "--refresh"];
            run(&mut self.command(checkout, &refresh))?;
        }
        let undo = |checkouts: &[PathBuf]| {
            for checkout in checkouts {
                // If this fails, the human has changed one of the files in the meantime.
                let _ = run(&mut self.write_files(checkout, &self.new, &self.old));
            }
        };

        let branch = HeldBranch::take(self)?;
        if on_branch(worktrees(&self.repo)?, &self.reference) != self.checkouts {
            return Err(anyhow!("somebody is switching to {} now", self.reference));
        }
        for (written, checkout) in self.checkouts.iter().enumerate() {
            // Git does not refuse to overwrite files that it ignores, so look once more.
            let outcome = in_the_way(checkout, &self.added).and_then(|files| {
                if !files.is_empty() {
                    return Err(anyhow!("{} would be overwritten", list(&files)));
                }
                run(&mut self.write_files(checkout, &self.old, &self.new))
            });
            if let Err(error) = outcome {
                undo(&self.checkouts[..written]);
                return Err(error);
            }
        }
        branch.release().inspect_err(|_| undo(&self.checkouts))
    }
}

/// A branch that no other Git process can move until this is dropped. It is still at the
/// old commit then, unless [`HeldBranch::release`] has moved it.
struct HeldBranch {
    /// `git update-ref --stdin`. It gives everything up when its input ends early, so
    /// nothing stays locked if this process is killed.
    git: Child,
    answers: BufReader<ChildStdout>,
}

impl HeldBranch {
    /// Fails if the branch is not at the old commit any more.
    fn take(step: &Step) -> anyhow::Result<Self> {
        // In a checkout that is on the branch, Git also writes the log of its HEAD, and
        // nobody can switch it to another branch until then.
        let place = step.checkouts.first().unwrap_or(&step.repo);
        let update = [
            "update-ref",
            "-m",
            "fast-forwarded through the hub",
            "--stdin",
        ];
        let mut update = step.command(place, &update);
        update.stdin(Stdio::piped()).stdout(Stdio::piped());
        update.stderr(Stdio::piped());
        let mut git = process::spawn(&mut update).context("run git update-ref")?;
        let answers = git.stdout.take().context("git update-ref has no output")?;
        let answers = BufReader::new(answers);
        let mut held = Self { git, answers };
        let Step {
            reference,
            old,
            new,
            ..
        } = step;
        let prepare = format!("start\nupdate {reference} {new} {old}\nprepare\n");
        held.ask(&prepare, "prepare: ok")?;
        Ok(held)
    }

    /// Move the branch to the new commit.
    fn release(mut self) -> anyhow::Result<()> {
        self.ask("commit\n", "commit: ok")
    }

    fn ask(&mut self, request: &str, answer: &str) -> anyhow::Result<()> {
        if let Some(input) = &mut self.git.stdin {
            // If Git has ended, what it says about that follows below.
            let _ = input.write_all(request.as_bytes());
        }
        for line in self.answers.by_ref().lines() {
            if line.context("read from git update-ref")? == answer {
                return Ok(());
            }
        }
        let mut reason = String::new();
        if let Some(mut errors) = self.git.stderr.take() {
            errors.read_to_string(&mut reason).unwrap_or_default();
        }
        Err(anyhow!("git update-ref failed: {}", reason.trim()))
    }
}

impl Drop for HeldBranch {
    fn drop(&mut self) {
        // This closes its input first.
        let _ = self.git.wait();
    }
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

/// How many commits of `old` have never been in what `arrived` from the Main Machine, where
/// `new` is there now. Git forgets after a while what was there before a rewrite, at first
/// after 30 days. From then on they count as well.
fn own_commits(repo: &Path, old: &str, new: &str, arrived: &str) -> anyhow::Result<usize> {
    let log = git(repo, &["rev-list", "--walk-reflogs", arrived])?;
    let earlier = String::from_utf8_lossy(&log);
    let earlier = earlier.lines().chain([new]).map(|it| format!("^{it}"));
    let earlier: Vec<String> = earlier.collect();
    let mut commits = vec!["--ignore-missing", old];
    commits.extend(earlier.iter().map(String::as_str));
    count(repo, &commits)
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
    worktrees.retain(|it| it.path.is_dir() || (it.is_locked && it.branch.is_some()));
    Ok(worktrees)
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
        if worktree.branch.is_none() && worktree.is_unfinished(reference)? {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Worktree {
    /// Whether something is going on here that will end with a commit on the branch.
    fn is_unfinished(&self, reference: &str) -> anyhow::Result<bool> {
        let is_on_branch = self.branch.as_deref() == Some(reference);
        if self.branch.is_some() && !is_on_branch {
            return Ok(false);
        }
        let directory = git(&self.path, &["rev-parse", "--absolute-git-dir"])?;
        let directory = directory.strip_suffix(b"\n").unwrap_or(&directory);
        let directory = Path::new(OsStr::from_bytes(directory));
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
            return Ok(states.iter().any(|name| directory.join(name).exists()));
        }
        // The branches that a rebase moves at its end. The last one is there for
        // `--update-refs`.
        let branches = [
            "rebase-merge/head-name",
            "rebase-apply/head-name",
            "rebase-merge/update-refs",
        ];
        Ok(branches.iter().any(|name| {
            let branches = fs::read_to_string(directory.join(name)).unwrap_or_default();
            branches.lines().any(|line| line == reference)
        }))
    }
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

/// What Git does not track in `checkout`, but would have to make room for the `added` files.
fn in_the_way(checkout: &Path, added: &[PathBuf]) -> anyhow::Result<Vec<PathBuf>> {
    let taken = added.iter().filter_map(|path| taken_place(checkout, path));
    let taken: Vec<&Path> = BTreeSet::from_iter(taken).into_iter().collect();
    let mut files = Vec::new();
    // Most of the time there is nothing to ask. There is a limit for the arguments.
    for places in taken.chunks(500) {
        // Without a further option, this also lists what Git ignores.
        let mut others = command(checkout, &read_only(&["ls-files", "--others", "-z", "--"]));
        others.args(places.iter().map(|place| {
            // On a disk where `a` and `A` are the same file, it can have the other name.
            let mut pattern = OsString::from(":(literal,icase)");
            pattern.push(place);
            pattern
        }));
        files.extend(paths(&run(&mut others)?));
    }
    Ok(files)
}

/// Where something is that stands in the way of `path`, or belongs to a file that goes away:
/// at `path` itself, or at a directory on the way there that is none.
fn taken_place<'a>(checkout: &Path, path: &'a Path) -> Option<&'a Path> {
    let on_the_way: Vec<&Path> = path.ancestors().collect();
    // From the outside to the inside. The last ancestor of a relative path is empty.
    for place in on_the_way.into_iter().rev().skip(1) {
        let found = checkout.join(place).symlink_metadata().ok()?;
        if place == path || !found.is_dir() {
            return Some(place);
        }
    }
    None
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

    use std::sync::Barrier;
    use std::time::UNIX_EPOCH;

    use crate::service::bundle::tests::{commit, everything_in, git, identify, path};
    use crate::service::bundle::{Bundle, pack, receive};
    use crate::test_script::write_script;

    /// The Main Machine, and another one whose `main` is to follow the one there.
    struct Machines {
        dir: tempfile::TempDir,
        main_machine: PathBuf,
        here: PathBuf,
        first: String,
    }

    impl Machines {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            // Git resolves links in the paths that it lists.
            let root = dir.path().canonicalize().expect("path");
            let [main_machine, here] = ["main-machine", "here"].map(|name| root.join(name));
            git(&root, &["init", "-q", "-b", "main", path(&main_machine)]);
            identify(&main_machine);
            fs::write(main_machine.join(".gitignore"), "*.log\n").expect("write");
            git(&main_machine, &["add", ".gitignore"]);
            commit(&main_machine, "goes");
            let first = commit(&main_machine, "first");
            git(&root, &["clone", "-q", path(&main_machine), path(&here)]);
            identify(&here);
            Self {
                dir,
                main_machine,
                here,
                first,
            }
        }

        fn file(&self, name: &str) -> PathBuf {
            self.main_machine.with_file_name(name)
        }

        /// Pass on what `main` has on the Main Machine.
        fn send(&self) -> String {
            let file = self.file("bundle");
            let theirs = [self.first.clone()];
            let packed = pack(&self.main_machine, "main", &theirs, &file).expect("pack");
            let bundle = packed.sha256.as_deref().map(|sha256| Bundle {
                file: &file,
                sha256,
            });
            let to = Destination::Branch("main");
            receive(&self.here, bundle, &packed.commit, to).expect("receive");
            packed.commit
        }

        /// Two commits on the Main Machine that change, add, move and delete files.
        fn merge_there(&self) -> String {
            let there = &self.main_machine;
            fs::write(there.join("first"), "changed there").expect("write");
            fs::create_dir(there.join("directory")).expect("mkdir");
            fs::write(there.join("directory/[new].log"), "new there").expect("write");
            write_script(there.join("script"), "#!/bin/sh\n");
            git(there, &["add", "--force", "."]);
            git(there, &["commit", "-q", "-m", "second"]);
            git(there, &["rm", "-q", "goes"]);
            commit(there, "third");
            self.send()
        }

        /// A checkout of `main` here in another directory. The main one is on `mine` then.
        fn worktree(&self) -> PathBuf {
            let worktree = self.file("worktree");
            git(&self.here, &["switch", "-q", "-c", "mine"]);
            git(
                &self.here,
                &["worktree", "add", "-q", path(&worktree), "main"],
            );
            worktree
        }

        /// The checkout of `main` here.
        fn checkout(&self, in_worktree: bool) -> PathBuf {
            if in_worktree {
                self.worktree()
            } else {
                self.here.clone()
            }
        }

        fn follow(&self) -> FastForward {
            fast_forward(&self.here, "main").expect("fast-forward")
        }
    }

    fn at(repo: &Path, reference: &str) -> String {
        git(repo, &["rev-parse", "--verify", reference])
    }

    fn status(checkout: &Path) -> String {
        git(
            checkout,
            &["status", "--porcelain", "--untracked-files=all"],
        )
    }

    /// What a checkout contains for the human: every file, what is staged, and where it is.
    fn state(checkout: &Path) -> impl PartialEq + std::fmt::Debug + use<> {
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
    fn assert_stays(machines: &Machines, checkout: &Path, reason: &Reason, behind: usize) {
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
        for (index, (name, begin)) in begun.into_iter().enumerate() {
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

            step.take().expect_err("the branch has moved");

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

            step.take().expect_err(name);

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
        write_script(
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
        step.take().expect_err("the file is in the way");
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
            write_script(hooks.join(hook), &refuse);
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
        stays(Reason::UncommittedChanges { checkout });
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
    fn a_long_list_of_files_is_cut() {
        let files: Vec<PathBuf> = (1..=7).map(|it| PathBuf::from(format!("f{it}"))).collect();
        assert_eq!(list(&files[..5]), "f1, f2, f3, f4, f5");
        assert_eq!(list(&files), "f1, f2, f3, f4, f5 and 2 more");
    }
}
