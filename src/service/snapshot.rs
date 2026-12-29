//! A worktree as it is at one moment, as commits that can go to another computer, while an agent
//! goes on working in it.
//!
//! Nothing that the agent could notice is touched: neither its branch, nor what it has staged, nor
//! its files, and no hook of the repository runs. Git writes to an index and to a repository of
//! their own, which only borrow what the real ones have, and are gone afterwards. So not even an
//! object or a reference is left in the repository.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use anyhow::{Context, anyhow, bail};
use jiff::Timestamp;
use tempfile::TempDir;

use super::bundle::{
    Packed, command, directory_in, finished, git, line_of, objects_of, pack, without_hooks,
};
use crate::process;

/// Git has to look at every file in a large repository. If it takes longer than this, something is
/// wrong, such as a filter that waits for a server.
const LIMIT: Duration = Duration::from_secs(5 * 60);

/// If the files that are not committed are larger than this together, they are not even read:
/// compressed, they would still be too large for a message.
const LARGEST_CHANGES: u64 = 256 * 1024 * 1024;

/// The branch in the repository of a snapshot, and in its Bundle. It is never one of the user's.
const BRANCH: &str = "progress";

/// What is not committed in a worktree, as a commit on top of the one that its branch is at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Changes {
    pub commit: String,
    /// The files in it. Another commit of the same files has the same tree.
    pub tree: String,
    /// What Git could not read, and why.
    pub missing: Option<String>,
}

/// Why there are no [`Changes`] although something is not committed.
#[derive(Debug, thiserror::Error)]
pub(super) enum NoChanges {
    #[error("{} MB of files are not committed; is there one that belongs into `.gitignore`?", .0.div_ceil(1024 * 1024))]
    TooLarge(u64),
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

/// A repository of its own that has all objects of another one, and forgets what is added to it.
pub(super) struct Snapshot {
    own: TempDir,
}

impl Snapshot {
    pub fn new(repo: &Path) -> anyhow::Result<Self> {
        let objects = objects_of(repo)?;
        // Next to the objects, so that `git gc` removes it if this process is killed.
        let own = directory_in(&objects)?;
        let new = Self { own };
        let git = new.directory();
        let context = || format!("create a repository in {}", git.display());
        fs::create_dir_all(git.join("refs/heads")).with_context(context)?;
        fs::create_dir_all(new.objects().join("info")).with_context(context)?;
        // Relative to the directory of the objects, which is in the one that it borrows from.
        fs::write(new.objects().join("info/alternates"), "../../..\n").with_context(context)?;
        fs::write(git.join("HEAD"), format!("ref: refs/heads/{BRANCH}\n")).with_context(context)?;
        // Where the history ends if the repository does not have all of it.
        let shallow = file_of_git(repo, "shallow")?;
        copy_if_any(&shallow, &git.join("shallow"))?;
        Ok(new)
    }

    fn directory(&self) -> PathBuf {
        self.own.path().join(".git")
    }

    fn objects(&self) -> PathBuf {
        self.directory().join("objects")
    }

    fn index(&self) -> PathBuf {
        self.own.path().join("index")
    }

    /// What is not committed in `worktree`, whose branch is at `tip`, `now`. That includes new
    /// files, but not those that Git ignores. `None` if there is nothing.
    pub fn changes(
        &self,
        worktree: &Path,
        tip: &str,
        about: &str,
        now: Timestamp,
    ) -> Result<Option<Changes>, NoChanges> {
        self.borrow_index(worktree)?;
        let size = self.size_of_changes(worktree)?;
        if size > LARGEST_CHANGES {
            return Err(NoChanges::TooLarge(size));
        }

        let settings = without_hooks(worktree);
        let mut add: Vec<&str> = settings.iter().map(String::as_str).collect();
        for setting in [
            // It would ask a process that watches the files for the real index.
            "core.fsmonitor=false",
            "core.splitIndex=false",
            // A file that Git would only warn about is part of the work as well.
            "core.safecrlf=false",
            "advice.addEmbeddedRepo=false",
        ] {
            add.extend(["-c", setting]);
        }
        add.extend(["add", "--all", "--ignore-errors"]);
        let mut add = self.command(worktree, &add);
        let output = process::output_within(&mut add, LIMIT).context("run git add")?;
        let Some(output) = output else {
            return Err(anyhow!("git add took more than {} s", LIMIT.as_secs()).into());
        };
        // It has added the others. A file may also be gone because the agent has just removed it.
        let missing = (output.status.code() == Some(1)).then(|| {
            let error = String::from_utf8_lossy(&output.stderr);
            error.lines().next().unwrap_or_default().trim().to_string()
        });
        if missing.is_none() {
            finished(&add, Ok(output))?;
        }

        let tree = self.run(worktree, &["write-tree"])?;
        if tree == self.run(worktree, &["rev-parse", &format!("{tip}^{{tree}}")])? {
            return Ok(None);
        }
        let text = format!("{about}: what was not committed at {now}");
        let mut commit = self.command(
            worktree,
            &[
                "commit-tree",
                "--no-gpg-sign",
                "-p",
                tip,
                "-m",
                &text,
                &tree,
            ],
        );
        // Whether this computer has a name for commits does not matter, because this is none of
        // the agent's.
        for who in ["AUTHOR", "COMMITTER"] {
            commit.env(format!("GIT_{who}_NAME"), "herdr-scrum");
            commit.env(format!("GIT_{who}_EMAIL"), "herdr-scrum@localhost");
            commit.env(
                format!("GIT_{who}_DATE"),
                format!("@{} +0000", now.as_second()),
            );
        }
        let output = process::output(&mut commit);
        Ok(Some(Changes {
            commit: line_of(&finished(&commit, output)?),
            tree,
            missing,
        }))
    }

    /// Begin with what the index of the worktree knows about its files, so that Git only reads
    /// those that have changed. It also has those that are ignored but were added all the same.
    fn borrow_index(&self, worktree: &Path) -> anyhow::Result<()> {
        let theirs = file_of_git(worktree, "index")?;
        let ours = self.index();
        if let Some(modified) = copy_if_any(&theirs, &ours)? {
            // Git takes a file that was written after the index for one that may have changed.
            let index = File::options().write(true).open(&ours);
            let set = index.and_then(|index| index.set_modified(modified));
            set.with_context(|| format!("write {}", ours.display()))?;
        }
        Ok(())
    }

    fn size_of_changes(&self, worktree: &Path) -> anyhow::Result<u64> {
        let list = [
            "ls-files",
            "--others",
            "--modified",
            "--exclude-standard",
            "-z",
        ];
        let mut list = self.command(
            worktree,
            &[&["-c", "core.fsmonitor=false"], &list[..]].concat(),
        );
        let output = process::output(&mut list);
        let files = finished(&list, output)?;
        let paths = files
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty());
        let sizes = paths.filter_map(|path| {
            let path = worktree.join(OsStr::from_bytes(path));
            let file = path.symlink_metadata().ok()?;
            file.is_file().then(|| file.len())
        });
        Ok(sizes.sum())
    }

    /// Git in a worktree of the real repository, with the index and the objects of this one.
    fn command(&self, worktree: &Path, args: &[&str]) -> Command {
        let mut command = command(worktree, args);
        command.env("GIT_INDEX_FILE", self.index());
        command.env("GIT_OBJECT_DIRECTORY", self.objects());
        command.env("GIT_OPTIONAL_LOCKS", "0");
        command
    }

    fn run(&self, worktree: &Path, args: &[&str]) -> anyhow::Result<String> {
        let mut command = self.command(worktree, args);
        let output = process::output(&mut command);
        Ok(line_of(&finished(&command, output)?))
    }

    /// Write everything up to `commit` that the commit `since` does not have to the file `to`.
    pub fn pack(&self, commit: &str, since: &str, to: &Path) -> anyhow::Result<Packed> {
        let branch = self.directory().join("refs/heads").join(BRANCH);
        fs::write(&branch, format!("{commit}\n"))
            .with_context(|| format!("write {}", branch.display()))?;
        let config = match commit.len() {
            64 => "[core]\n\trepositoryformatversion = 1\n[extensions]\n\tobjectformat = sha256\n",
            _ => "[core]\n\trepositoryformatversion = 0\n",
        };
        let path = self.directory().join("config");
        fs::write(&path, config).with_context(|| format!("write {}", path.display()))?;
        let packed = pack(self.own.path(), BRANCH, &[since.to_string()], to)?;
        if packed.commit != commit {
            bail!("Git has packed {} instead of {commit}", packed.commit);
        }
        Ok(packed)
    }
}

/// A file that Git keeps for `checkout`, whether or not there is one.
fn file_of_git(checkout: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let path = git(checkout, &["rev-parse", "--git-path", name])?;
    Ok(checkout.join(line_of(&path)))
}

/// Copy a file that need not exist, and return when it was last written.
fn copy_if_any(from: &Path, to: &Path) -> anyhow::Result<Option<SystemTime>> {
    let copy = || -> io::Result<SystemTime> {
        // The time of this very file: another one may take its place at any moment.
        let mut source = File::open(from)?;
        let modified = source.metadata()?.modified()?;
        io::copy(&mut source, &mut File::create(to)?)?;
        Ok(modified)
    };
    match copy() {
        Ok(modified) => Ok(Some(modified)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("copy {}", from.display())),
    }
}
