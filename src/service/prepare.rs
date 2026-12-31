//! The Preparation of an item's worktree, before its Developer Agent starts.
//!
//! A new worktree lacks everything Git ignores, such as `.env` and
//! `node_modules`. The files that `.worktreeinclude` names are copied from the
//! source checkout, then the board's setup command runs.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, File, TryLockError};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow};

use super::file_lock::FileLock;
use super::finalize::git;
use super::refusal::Refusal;
use super::shell;
use super::warnings;
use crate::config::SetupSettings;
use crate::domain::Message;
use crate::process;

/// Names the files to copy, in the syntax of `.gitignore`.
const INCLUDE_FILE: &str = ".worktreeinclude";

/// Where the Preparation is. Nothing is reported if there is nothing to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreparationStep {
    /// Copying this many files.
    CopyFiles(usize),
    /// Running this command.
    Setup(String),
    /// The worktree is ready, and the agent starts next.
    Done,
}

impl fmt::Display for PreparationStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CopyFiles(count) => write!(f, "copying ignored files ({count})"),
            Self::Setup(command) => write!(f, "running `{command}`"),
            Self::Done => write!(f, "worktree is ready, starting the agent"),
        }
    }
}

/// A worktree that is ready for its agent.
#[derive(Debug, Default)]
pub(super) struct Prepared {
    pub warning: Option<Message>,
    /// Keeps other starts out of the worktree until it is dropped.
    _claim: Option<FileLock>,
}

/// Prepare `worktree`, or fail at the first step that does not work.
///
/// Every start runs all of it again, so a start that failed can simply be
/// repeated.
pub(super) fn prepare(
    repo: &Path,
    worktree: &Path,
    setup: &SetupSettings,
    report: &mut dyn FnMut(PreparationStep),
) -> anyhow::Result<Prepared> {
    let source = git_path(repo, "--show-toplevel")?;
    let include = source.join(INCLUDE_FILE).is_file();
    if !include && setup.command.is_none() {
        return Ok(Prepared::default());
    }

    let claim = claim(worktree)?;
    let mut warning = None;
    if include {
        let files = files_to_copy(&source, worktree)?;
        if !files.copy.is_empty() {
            report(PreparationStep::CopyFiles(files.copy.len()));
            copy_files(&source, worktree, &files.copy, setup.timeout)?;
        }
        warning = not_copied_warning(worktree, &files.not_ignored);
    }
    if let Some(command) = &setup.command {
        report(PreparationStep::Setup(command.clone()));
        run_setup(command, worktree, setup.timeout)?;
    }
    report(PreparationStep::Done);
    Ok(Prepared {
        warning,
        _claim: Some(claim),
    })
}

/// Lock the worktree, or fail if another process is starting the same item.
fn claim(worktree: &Path) -> anyhow::Result<FileLock> {
    let directory = git_path(worktree, "--absolute-git-dir")?;
    let locked = File::open(&directory)
        .map_err(TryLockError::Error)
        .and_then(FileLock::try_exclusive);
    match locked {
        Ok(lock) => Ok(lock),
        Err(TryLockError::WouldBlock) => Err(Refusal::BeingPrepared {
            worktree: worktree.display().to_string(),
        }
        .into()),
        Err(TryLockError::Error(error)) => {
            Err(error).with_context(|| format!("lock {}", directory.display()))
        }
    }
}

/// The path that `git rev-parse <option>` prints.
fn git_path(checkout: &Path, option: &str) -> anyhow::Result<PathBuf> {
    let output = git(checkout, &["rev-parse", option])?;
    let path = output.strip_suffix(b"\n").unwrap_or(&output);
    Ok(PathBuf::from(OsStr::from_bytes(path)))
}

/// Paths relative to the root of both checkouts.
#[derive(Debug, Default, PartialEq, Eq)]
struct IncludedFiles {
    copy: Vec<PathBuf>,
    /// Ignored in the source checkout, but not on the item's branch.
    not_ignored: Vec<PathBuf>,
}

/// The files that match the include file, are ignored by Git and do not exist
/// in the worktree yet.
///
/// A file that the item's branch does not ignore is left out: it would show up
/// as untracked there, and an agent could commit the secrets in it.
fn files_to_copy(source: &Path, worktree: &Path) -> anyhow::Result<IncludedFiles> {
    let listed = git(
        source,
        &[
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            &format!("--exclude-from={INCLUDE_FILE}"),
        ],
    )?;
    let missing = split_paths(&listed)
        // Git does not look into other repositories, which include worktrees
        // inside this one. It lists them as a directory.
        .filter(|path| !path.as_os_str().as_bytes().ends_with(b"/"))
        .filter(|path| is_free(worktree, path))
        .collect::<Vec<_>>();
    let ignored = ignored_files(source, &missing)?;
    let copy = ignored_files(worktree, &ignored)?;

    let safe: HashSet<&PathBuf> = copy.iter().collect();
    let not_ignored = ignored
        .iter()
        .filter(|path| !safe.contains(path))
        .cloned()
        .collect();
    Ok(IncludedFiles { copy, not_ignored })
}

pub(super) fn split_paths(output: &[u8]) -> impl Iterator<Item = PathBuf> {
    output
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| PathBuf::from(OsStr::from_bytes(path)))
}

/// Whether `path` can be created in `root` without touching what is there.
///
/// A file or link in place of one of its directories is in the way as well.
pub(super) fn is_free(root: &Path, path: &Path) -> bool {
    let mut current = root.to_path_buf();
    for component in path.components() {
        current.push(component);
        match current.symlink_metadata() {
            Err(_) => return true,
            Ok(found) if !found.is_dir() => return false,
            Ok(_) => {}
        }
    }
    false
}

/// Those of `paths` that Git ignores in `checkout`, in the same order. They do
/// not have to exist there.
fn ignored_files(checkout: &Path, paths: &[PathBuf]) -> anyhow::Result<Vec<PathBuf>> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let mut input = Vec::new();
    for path in paths {
        input.extend_from_slice(path.as_os_str().as_bytes());
        input.push(0);
    }
    let run = || -> io::Result<std::process::Output> {
        let mut child = process::spawn(
            Command::new("git")
                .arg("-C")
                .arg(checkout)
                .args(["check-ignore", "-z", "--stdin"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        )?;
        let stdin = child.stdin.take();
        // Git answers while it reads, so both have to happen at once.
        std::thread::scope(|scope| {
            scope.spawn(|| {
                // Git says itself why it stopped reading.
                let _ = stdin.map(|mut stdin| stdin.write_all(&input));
            });
            child.wait_with_output()
        })
    };
    let output =
        run().with_context(|| format!("run git check-ignore in {}", checkout.display()))?;
    // 1 means that none of them is ignored.
    if !matches!(output.status.code(), Some(0 | 1)) {
        return Err(anyhow!(
            "git check-ignore failed in {}: {}",
            checkout.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(split_paths(&output.stdout).collect())
}

fn copy_files(
    source: &Path,
    worktree: &Path,
    files: &[PathBuf],
    timeout: Duration,
) -> anyhow::Result<()> {
    let started = Instant::now();
    for file in files {
        if started.elapsed() >= timeout {
            return Err(anyhow!(
                "copying the files in {INCLUDE_FILE} timed out after {}s",
                timeout.as_secs()
            ));
        }
        let from = source.join(file);
        match copy_file(&from, &worktree.join(file)) {
            // Something in the source checkout deleted it in the meantime.
            Err(_) if from.symlink_metadata().is_err() => {}
            outcome => {
                outcome.with_context(|| format!("copy {} into the worktree", from.display()))?
            }
        }
    }
    Ok(())
}

/// Copy a file or a symbolic link to a path where nothing exists yet.
///
/// The file gets its name last. If this is interrupted, the next start would
/// otherwise take half a file for an existing one and keep it.
fn copy_file(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    if from.symlink_metadata()?.is_symlink() {
        return std::os::unix::fs::symlink(fs::read_link(from)?, to);
    }
    let mut name = to.file_name().unwrap_or_default().to_os_string();
    name.push(".herdr-scrum-partial");
    let partial = to.with_file_name(name);
    let _ = fs::remove_file(&partial);
    fs::copy(from, &partial)
        .and_then(|_| fs::rename(&partial, to))
        .inspect_err(|_| {
            let _ = fs::remove_file(&partial);
        })
}

fn not_copied_warning(worktree: &Path, files: &[PathBuf]) -> Option<Message> {
    const SHOWN: usize = 3;
    if files.is_empty() {
        return None;
    }
    let mut names: Vec<String> = files
        .iter()
        .take(SHOWN)
        .map(|file| file.display().to_string())
        .collect();
    if files.len() > SHOWN {
        names.push(format!("{} more", files.len() - SHOWN));
    }
    Some(warnings::not_copied(
        &worktree.display().to_string(),
        &names.join(", "),
    ))
}

fn run_setup(command: &str, worktree: &Path, timeout: Duration) -> anyhow::Result<()> {
    let run = shell::run(command, worktree, timeout, &mut io::sink())
        .with_context(|| format!("run `{command}` in {}", worktree.display()))?;
    let problem = match run.status {
        Some(status) if status.success() => return Ok(()),
        Some(status) => format!("failed ({status})"),
        None => format!("timed out after {}s", timeout.as_secs()),
    };
    let mut message = format!("`{command}` {problem}");
    if !run.output.is_empty() {
        message.push_str(":\n");
        message.push_str(&run.output);
    }
    Err(anyhow!(message))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(60);

    /// A checkout on `main` that ignores `.env*` and `node_modules/`, and an
    /// empty worktree cut from it.
    fn checkouts() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("repo");
        let worktree = dir.path().join("wt");
        fs::create_dir(&source).expect("mkdir");
        run_git(&source, &["init", "-q", "-b", "main"]);
        write(&source, ".gitignore", ".env*\nnode_modules/\nvendor/\n");
        run_git(&source, &["add", "."]);
        run_git(&source, &["commit", "-qm", "init"]);
        let path = worktree.to_str().expect("utf8");
        run_git(&source, &["worktree", "add", "-q", "-b", "item", path]);
        (dir, source, worktree)
    }

    fn run_git(checkout: &Path, args: &[&str]) {
        let identity = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
        git(checkout, &[&identity, args].concat()).expect("git");
    }

    fn write(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(path, text).expect("write");
    }

    fn read(root: &Path, path: &str) -> String {
        fs::read_to_string(root.join(path)).unwrap_or_else(|error| format!("{path}: {error}"))
    }

    fn setup(command: &str) -> SetupSettings {
        SetupSettings {
            command: Some(command.to_string()),
            timeout: LONG,
        }
    }

    /// Prepare the worktree and return the steps that were reported.
    fn steps(
        source: &Path,
        worktree: &Path,
        setup: &SetupSettings,
    ) -> anyhow::Result<(Vec<PreparationStep>, Prepared)> {
        let mut steps = Vec::new();
        let prepared = prepare(source, worktree, setup, &mut |step| steps.push(step))?;
        Ok((steps, prepared))
    }

    #[test]
    fn copies_what_is_both_included_and_ignored() {
        let (_dir, source, worktree) = checkouts();
        write(&source, ".env", "secret");
        write(&source, ".env.example", "not wanted");
        write(&source, "app/.env", "nested");
        write(&source, "notes.txt", "untracked, but not ignored");
        write(&source, "node_modules/.bin/tool.js", "run");
        write(&source, "node_modules/other.js", "included as well");
        write(&source, "vendor/lib.js", "ignored, but not included");
        write(
            &source,
            INCLUDE_FILE,
            "# local files\n.env*\n!.env.example\nnode_modules/\nnotes.txt\n",
        );

        let default = SetupSettings::default();
        let (reported, prepared) = steps(&source, &worktree, &default).expect("prepare");

        assert_eq!(
            reported,
            [PreparationStep::CopyFiles(4), PreparationStep::Done]
        );
        assert_eq!(prepared.warning, None);
        assert_eq!(read(&worktree, ".env"), "secret");
        assert_eq!(read(&worktree, "app/.env"), "nested");
        assert_eq!(read(&worktree, "node_modules/.bin/tool.js"), "run");
        for absent in [".env.example", "notes.txt", "vendor", INCLUDE_FILE] {
            assert!(!worktree.join(absent).exists(), "{absent}");
        }
        let status = git(&worktree, &["status", "--porcelain"]).expect("status");
        assert!(status.is_empty(), "the worktree has to stay clean");
    }

    #[test]
    fn copies_links_as_links_and_keeps_the_mode() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let (_dir, source, worktree) = checkouts();
        write(&source, INCLUDE_FILE, "node_modules/\n");
        write(&source, "node_modules/pkg/cli.js", "run");
        let script = source.join("node_modules/pkg/cli.js");
        fs::set_permissions(&script, fs::Permissions::from_mode(0o555)).expect("chmod");
        symlink("pkg", source.join("node_modules/alias")).expect("link to a directory");
        symlink("nowhere", source.join("node_modules/broken")).expect("broken link");

        steps(&source, &worktree, &SetupSettings::default()).expect("prepare");

        let link = |name: &str| fs::read_link(worktree.join("node_modules").join(name));
        assert_eq!(link("alias").expect("link"), Path::new("pkg"));
        assert_eq!(link("broken").expect("link"), Path::new("nowhere"));
        let copied = worktree.join("node_modules/pkg/cli.js");
        let mode = fs::metadata(copied).expect("copied").permissions().mode();
        assert_eq!(mode & 0o777, 0o555);
    }

    #[test]
    fn leaves_everything_in_the_worktree_as_it_is() {
        let (_dir, source, worktree) = checkouts();
        write(&source, INCLUDE_FILE, ".env*\nnode_modules/\nvendor/\n");
        for path in [".env", ".env.local", "node_modules/a.js", "vendor/b.js"] {
            write(&source, path, "from the source");
        }
        write(&worktree, ".env", "edited");
        // Neither a file nor a link may be taken for the directory.
        write(&worktree, "node_modules", "a file");
        let elsewhere = tempfile::tempdir().expect("tempdir");
        std::os::unix::fs::symlink(elsewhere.path(), worktree.join("vendor")).expect("link");

        let default = SetupSettings::default();
        let (reported, _prepared) = steps(&source, &worktree, &default).expect("prepare");

        assert_eq!(reported[0], PreparationStep::CopyFiles(1));
        assert_eq!(read(&worktree, ".env"), "edited");
        assert_eq!(read(&worktree, ".env.local"), "from the source");
        assert_eq!(read(&worktree, "node_modules"), "a file");
        assert!(!elsewhere.path().join("b.js").exists());
    }

    #[test]
    fn a_file_the_branch_does_not_ignore_is_named_instead_of_copied() {
        let (_dir, source, worktree) = checkouts();
        write(&source, ".gitignore", ".env*\nlocal/\n");
        for path in [".env", "local/a", "local/b", "local/c", "local/d"] {
            write(&source, path, "secret");
        }
        write(&source, INCLUDE_FILE, ".env\nlocal/\n");

        let default = SetupSettings::default();
        let (_, prepared) = steps(&source, &worktree, &default).expect("prepare");

        assert_eq!(read(&worktree, ".env"), "secret");
        assert!(!worktree.join("local").exists());
        let warning = prepared.warning.expect("warning").to_string();
        assert!(
            warning.ends_with(": local/a, local/b, local/c, 1 more"),
            "{warning}"
        );
    }

    /// `*` must not copy a worktree into itself.
    #[test]
    fn other_repositories_are_not_copied() {
        let (_dir, source, _) = checkouts();
        write(&source, ".gitignore", ".env\n.worktrees/\n");
        write(&source, INCLUDE_FILE, "*\n");
        write(&source, ".env", "secret");
        let worktree = source.join(".worktrees/inside");
        let path = worktree.to_str().expect("utf8");
        run_git(&source, &["worktree", "add", "-q", "-b", "inside", path]);
        write(&worktree, ".gitignore", ".env\n.worktrees/\n");

        let default = SetupSettings::default();
        let (reported, _prepared) = steps(&source, &worktree, &default).expect("prepare");

        assert_eq!(reported[0], PreparationStep::CopyFiles(1));
        assert_eq!(read(&worktree, ".env"), "secret");
    }

    /// Enough output to fill the pipes to and from Git.
    #[test]
    fn many_files_are_copied_and_a_leftover_is_replaced() {
        let (_dir, source, worktree) = checkouts();
        write(&source, INCLUDE_FILE, "node_modules/\n");
        let name = |number: usize| format!("node_modules/{}/{number}.js", "long".repeat(20));
        for number in 0..3000 {
            write(&source, &name(number), "x");
        }
        // What a start that was killed in the middle of a file leaves behind.
        let partial = format!("{}.herdr-scrum-partial", name(7));
        write(&worktree, &partial, "ha");

        let default = SetupSettings::default();
        let (reported, _prepared) = steps(&source, &worktree, &default).expect("prepare");

        assert_eq!(reported[0], PreparationStep::CopyFiles(3000));
        assert_eq!(read(&worktree, &name(7)), "x");
        assert_eq!(read(&worktree, &name(2999)), "x");
        assert!(!worktree.join(partial).exists());
    }

    #[test]
    fn copying_is_limited_in_time_too() {
        let (_dir, source, worktree) = checkouts();
        write(&source, INCLUDE_FILE, ".env\n");
        write(&source, ".env", "secret");
        let setup = SetupSettings {
            command: None,
            timeout: Duration::ZERO,
        };
        let error = steps(&source, &worktree, &setup).expect_err("no time");
        assert!(error.to_string().contains("timed out"), "{error}");
    }

    #[test]
    fn the_setup_runs_last_and_in_the_worktree() {
        let (_dir, source, worktree) = checkouts();
        write(&source, INCLUDE_FILE, ".env\n");
        write(&source, ".env", "secret");
        let command = "cat .env > seen; git branch --show-current >> seen";

        let (reported, _prepared) = steps(&source, &worktree, &setup(command)).expect("prepare");

        assert_eq!(read(&worktree, "seen"), "secretitem\n");
        assert_eq!(
            reported,
            [
                PreparationStep::CopyFiles(1),
                PreparationStep::Setup(command.to_string()),
                PreparationStep::Done
            ]
        );
    }

    #[test]
    fn a_failed_setup_says_what_it_printed() {
        let (_dir, source, worktree) = checkouts();
        let error = steps(&source, &worktree, &setup("echo no network >&2; exit 7"))
            .expect_err("setup fails")
            .to_string();
        assert!(error.contains("failed (exit status: 7)"), "{error}");
        assert!(error.ends_with(":\nno network"), "{error}");
    }

    #[test]
    fn only_one_start_at_a_time_prepares_a_worktree() {
        let (_dir, source, worktree) = checkouts();
        let first = steps(&source, &worktree, &setup("true")).expect("first");
        let error = steps(&source, &worktree, &setup("touch ran")).expect_err("second");
        assert!(error.to_string().contains("another start"), "{error}");
        assert!(!worktree.join("ran").exists());

        drop(first);
        steps(&source, &worktree, &setup("touch ran")).expect("after the first");
        assert!(worktree.join("ran").exists());
    }

    #[test]
    fn without_anything_to_prepare_nothing_is_reported() {
        let (_dir, source, worktree) = checkouts();
        let default = SetupSettings::default();
        let (reported, prepared) = steps(&source, &worktree, &default).expect("prepare");
        assert!(reported.is_empty());
        assert!(prepared._claim.is_none(), "other starts are not kept out");
    }
}
