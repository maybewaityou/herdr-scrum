//! Commits on their way from one Machine to another, in a Bundle: a file of
//! `git bundle create` that holds only what the other Machine lacks.
//!
//! [`pack`] writes it and [`receive`] takes the commits out of it. Neither changes a branch,
//! a checkout or an index, and what fails leaves no file behind. How the file gets to the
//! other Machine, and what happens with the commits there, is up to the caller. The protocol
//! of the Hub says what the messages about it contain.

use std::fs::{self, File, TryLockError};
use std::io::{self, BufRead, BufReader, Read};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, SystemTime};

use anyhow::{Context, anyhow};
use ring::digest;
use tempfile::TempDir;

use super::file_lock::FileLock;
use super::finalize::{branch_is_merged, rev_parse};
use super::received_commits;
use crate::process;

/// What a message says about the commits that come with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packed {
    /// Where the branch is.
    pub commit: String,
    /// The SHA-256 of the Bundle. `None` if the other Machine has all commits: then there is
    /// no file.
    pub sha256: Option<String>,
}

/// Write what `branch` has and the other Machine lacks to the file `to`.
pub fn pack(repo: &Path, branch: &str, theirs: &[String], to: &Path) -> anyhow::Result<Packed> {
    pack_reference(repo, &format!("refs/heads/{branch}"), theirs, to)
}

/// The same with all that the other Machine lacks of the branch `base`, which it has to merge.
/// Returns where that is as well.
///
/// The Bundle still says only where `branch` is, because earlier versions take no other. If the
/// other Machine has all of that branch, Git leaves it out, and the Bundle says where `base` is.
pub fn pack_with_base(
    repo: &Path,
    branch: &str,
    base: &str,
    theirs: &[String],
    to: &Path,
) -> anyhow::Result<(Packed, String)> {
    let [branch, base] = [branch, base].map(|name| format!("refs/heads/{name}"));
    let (head, base_commit) = (tip(repo, &branch)?, tip(repo, &base)?);
    let without = without(theirs);
    if is_lacking(repo, &head, &without)? {
        let packed = write(repo, &[&branch, &base_commit], &without, to)?;
        return Ok((packed, base_commit));
    }
    if is_lacking(repo, &base_commit, &without)? {
        let Packed { commit, sha256 } = write(repo, &[&base], &without, to)?;
        let commit_of_item = Packed {
            commit: head,
            sha256,
        };
        return Ok((commit_of_item, commit));
    }
    let nothing = Packed {
        commit: head,
        sha256: None,
    };
    Ok((nothing, base_commit))
}

/// The same as [`pack`] for any `reference`, by its full name.
///
/// `theirs` are commits that the other Machine has. Those that this repository does not know
/// say nothing about what is missing there, so they are left out.
pub fn pack_reference(
    repo: &Path,
    reference: &str,
    theirs: &[String],
    to: &Path,
) -> anyhow::Result<Packed> {
    let commit = tip(repo, reference)?;
    let without = without(theirs);
    if !is_lacking(repo, &commit, &without)? {
        return Ok(Packed {
            commit,
            sha256: None,
        });
    }
    write(repo, &[reference], &without, to)
}

fn tip(repo: &Path, reference: &str) -> anyhow::Result<String> {
    let output = git(repo, &["show-ref", "--verify", "--hash", reference])?;
    Ok(line_of(&output))
}

/// The arguments with which Git leaves out what `theirs` contain.
fn without(theirs: &[String]) -> Vec<String> {
    // Anything else could be an option, or the name of a branch here. The id of another object
    // than a commit counts as unknown too: without that, Git would leave out the object.
    let theirs = theirs.iter().filter(|commit| is_commit_id(commit));
    theirs.map(|id| format!("^{id}^{{commit}}")).collect()
}

/// Whether there is anything to pack for `commit`. Git refuses to make an empty Bundle, but says
/// so only in the language of the user.
fn is_lacking(repo: &Path, commit: &str, without: &[String]) -> anyhow::Result<bool> {
    let mut list = vec!["rev-list", "--max-count=1", "--ignore-missing", commit];
    list.extend(without.iter().map(String::as_str));
    Ok(!git(repo, &list)?.is_empty())
}

/// Write a Bundle with everything that `what` contains. The first of these has to be a reference,
/// and the others commits: a Bundle only says where references are.
fn write(repo: &Path, what: &[&str], without: &[String], to: &Path) -> anyhow::Result<Packed> {
    let directory = to.parent().context("a Bundle needs a file name")?;
    let file = tempfile::NamedTempFile::new_in(directory)
        .with_context(|| format!("create a file in {}", directory.display()))?;
    let mut create = vec!["bundle", "create", "-", "--ignore-missing"];
    create.extend(what);
    create.extend(without.iter().map(String::as_str));
    let mut create = command(repo, &create);
    create
        .stdin(Stdio::null())
        .stdout(file.reopen()?)
        .stderr(Stdio::piped());
    let output = process::spawn(&mut create).and_then(|child| child.wait_with_output());
    finished(&create, output)?;

    // An agent may have committed since the branch was looked up.
    let header = Header::read(file.path())?.context("Git has not written a Bundle")?;
    let commit = header.brings.into_iter().next();
    let packed = Packed {
        commit: commit.context("Git has written a Bundle without a branch")?,
        sha256: Some(sha256_of(file.path())?),
    };
    file.persist(to)
        .with_context(|| format!("write {}", to.display()))?;
    Ok(packed)
}

/// A file that has arrived from another Machine.
#[derive(Debug, Clone, Copy)]
pub struct Bundle<'a> {
    pub file: &'a Path,
    /// What the message says that its SHA-256 is.
    pub sha256: &'a str,
}

/// Where received commits are kept. It is never a branch, so the work of nobody changes, and
/// it does not matter whether the branch is checked out: Git does not fetch into one that is.
#[derive(Debug, Clone, Copy)]
pub enum Destination<'a> {
    /// What the Main Machine has on the branch with this name.
    Branch(&'a str),
    /// What another Machine has done for the item with this key, or what the Main Machine has
    /// returned for Rework.
    Item(&'a str),
    /// The same for a Dispatch that has ended before that came.
    Late { key: &'a str, dispatch: &'a str },
    /// How far another Machine has come with the item with this key. There can be a new one every
    /// few minutes, and nothing keeps those before it.
    Saved(&'a str),
}

impl Destination<'_> {
    pub fn reference(&self) -> String {
        match self {
            Self::Branch(name) => format!("refs/remotes/hub/{name}"),
            Self::Item(key) => format!("refs/scrum/incoming/{}", key.to_ascii_lowercase()),
            Self::Late { key, dispatch } => {
                // The beginning of its number tells it from the others. It has come from
                // elsewhere, so nothing but letters and digits gets into the name.
                let digits = dispatch.chars().filter(char::is_ascii_alphanumeric);
                let number: String = digits.take(8).collect();
                format!("{}-{number}", Self::Item(key).reference())
            }
            Self::Saved(key) => format!("refs/scrum/saved/{}", key.to_ascii_lowercase()),
        }
    }
}

/// What received commits have changed at their [`Destination`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// Nothing was there yet.
    Created,
    /// The same commit was there already.
    Unchanged,
    /// The new commit contains what was there.
    Advanced,
    /// The new commit does not contain the one that was there, `before`: the history was
    /// rewritten.
    Rewritten { before: String },
}

/// Why nothing was received. The [`Destination`] is as it was then.
#[derive(Debug, thiserror::Error)]
pub enum BundleError {
    #[error("the file has changed on its way: its SHA-256 is {found}, not {expected}")]
    Damaged { expected: String, found: String },

    #[error("the file is not a Git bundle")]
    NotABundle,

    #[error("the bundle contains {found}, but its message says {expected}")]
    OtherCommit { expected: String, found: String },

    /// The other Machine has to pack again, and leave out only what is here.
    #[error("this repository lacks {}", .0.join(", "))]
    MissingCommits(Vec<String>),

    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

/// Take `commit` out of `bundle` and keep it at `to`. Without a Bundle, the commit has to be
/// here already.
pub fn receive(
    repo: &Path,
    bundle: Option<Bundle<'_>>,
    commit: &str,
    to: Destination<'_>,
) -> Result<Change, BundleError> {
    take_out(repo, bundle, commit, Keep::AsPack)?;
    Ok(point(repo, to, commit)?)
}

/// How the objects of a Bundle are added to the repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Keep {
    AsPack,
    /// One by one, and only those that are not there yet, unless they are very many. This is for
    /// a Bundle that has much in common with the one before it: Git becomes slow with many packs.
    AsObjects,
}

/// The first half of [`receive`]: add `commit` to the repository, where nothing refers to it yet.
pub(super) fn take_out(
    repo: &Path,
    bundle: Option<Bundle<'_>>,
    commit: &str,
    keep: Keep,
) -> Result<(), BundleError> {
    take_out_all(repo, bundle, &[commit], keep)
}

/// The same for several commits. The Bundle says of one of them that it brings that, and can have
/// the others as well.
///
/// If [`BundleError::MissingCommits`] says that the Bundle builds on commits that are not here,
/// more can turn out to be missing once these are.
pub(super) fn take_out_all(
    repo: &Path,
    bundle: Option<Bundle<'_>>,
    commits: &[&str],
    keep: Keep,
) -> Result<(), BundleError> {
    let header = match bundle {
        Some(bundle) => Some((bundle, bundle.checked(commits)?)),
        None => None,
    };
    // This also fails if `repo` is not a repository. After that, a commit that Git cannot
    // read is one that is missing.
    let objects = objects_of(repo)?;

    let mut missing = lacking(repo, commits)?;
    if let (false, Some((bundle, header))) = (missing.is_empty(), header) {
        let needs: Vec<&str> = header.needs.iter().map(String::as_str).collect();
        let needs = lacking(repo, &needs)?;
        if !needs.is_empty() {
            return Err(BundleError::MissingCommits(needs));
        }
        for commit in &header.brings {
            unpack(repo, &objects, bundle.file, commit, keep)?;
        }
        // Unpacking has made sure of what it brings.
        let others = missing
            .iter()
            .filter(|commit| !header.brings.contains(commit));
        let others: Vec<&str> = others.map(String::as_str).collect();
        missing = lacking(repo, &others)?;
    }
    if !missing.is_empty() {
        return Err(BundleError::MissingCommits(missing));
    }
    Ok(())
}

/// Those of the `commits` that are not here.
fn lacking(repo: &Path, commits: &[&str]) -> anyhow::Result<Vec<String>> {
    let mut lacking = Vec::new();
    for commit in commits {
        if !has(repo, commit)? {
            lacking.push(commit.to_string());
        }
    }
    Ok(lacking)
}

impl Bundle<'_> {
    /// Whether it is what the message says, as far as this can be told without a repository: it
    /// brings one of the `commits`.
    fn checked(&self, commits: &[&str]) -> Result<Header, BundleError> {
        let context = || format!("read {}", self.file.display());
        let found = sha256_of(self.file).with_context(context)?;
        if found != self.sha256 {
            return Err(BundleError::Damaged {
                expected: self.sha256.to_string(),
                found,
            });
        }
        let header = Header::read(self.file).with_context(context)?;
        let header = header.ok_or(BundleError::NotABundle)?;
        if !matches!(&header.brings[..], [one] if commits.contains(&one.as_str())) {
            return Err(BundleError::OtherCommit {
                expected: commits.join(" or "),
                found: header.brings.join(", "),
            });
        }
        Ok(header)
    }
}

/// What a Bundle says about itself before the objects begin, see `gitformat-bundle(5)`.
#[derive(Debug, PartialEq, Eq)]
struct Header {
    /// The commits that it builds on.
    needs: Vec<String>,
    /// The commits that its branches are at.
    brings: Vec<String>,
}

impl Header {
    /// `None` if the file is not a Bundle.
    fn read(file: &Path) -> io::Result<Option<Self>> {
        let mut lines = BufReader::new(File::open(file)?).split(b'\n');
        let first = lines.next().transpose()?;
        if !matches!(
            first.as_deref(),
            Some(b"# v2 git bundle" | b"# v3 git bundle")
        ) {
            return Ok(None);
        }
        let mut header = Self {
            needs: Vec::new(),
            brings: Vec::new(),
        };
        for line in lines {
            let line = line?;
            let (commits, line) = match line.first() {
                None => return Ok(Some(header)),
                // A capability, such as the hash that the repository uses.
                Some(b'@') => continue,
                Some(b'-') => (&mut header.needs, &line[1..]),
                Some(_) => (&mut header.brings, &line[..]),
            };
            // The first line of the message or the name of the branch follows.
            let id = line.split(|byte| *byte == b' ').next().unwrap_or_default();
            let id = String::from_utf8_lossy(id).into_owned();
            if !is_commit_id(&id) {
                return Ok(None);
            }
            commits.push(id);
        }
        Ok(None)
    }
}

/// Add the objects in `file` to the repository, but only once all that `commit` consists of
/// is there.
///
/// Git would leave its temporary files among the objects if it failed, also with `git fetch`.
/// So it unpacks into a directory of its own first, as it does itself for a push.
fn unpack(
    repo: &Path,
    objects: &Path,
    file: &Path,
    commit: &str,
    keep: Keep,
) -> anyhow::Result<()> {
    let context = || format!("unpack a Bundle in {}", objects.display());
    let own = directory_in(objects)?;
    fs::create_dir(own.path().join("info")).with_context(context)?;
    // Where the objects are that the Bundle builds on, relative to `own`.
    fs::write(own.path().join("info/alternates"), "..\n").with_context(context)?;

    let file = std::path::absolute(file).with_context(context)?;
    let mut unbundle = command(repo, &["bundle", "unbundle"]);
    unbundle.arg(file);
    for mut command in [unbundle, command(repo, &completeness(commit))] {
        command.env("GIT_OBJECT_DIRECTORY", own.path());
        own.share_with(&mut command);
        let output = process::output(&mut command);
        finished(&command, output)?;
    }

    let mut packs = fs::read_dir(own.path().join("pack"))
        .and_then(|entries| {
            entries
                .map(|entry| entry.map(|it| it.path()))
                .collect::<io::Result<Vec<PathBuf>>>()
        })
        .with_context(context)?;
    if keep == Keep::AsObjects {
        let mut left = Vec::new();
        for pack in packs {
            let is_pack = pack.extension().is_some_and(|it| it == "pack");
            if !is_pack || objects_in(&pack).with_context(context)? > MANY_OBJECTS {
                left.push(pack);
                continue;
            }
            let mut unpack = command(repo, &["unpack-objects", "-q"]);
            unpack.stdin(File::open(&pack).with_context(context)?);
            unpack.stdout(Stdio::null()).stderr(Stdio::piped());
            let output = process::spawn(&mut unpack).and_then(|child| child.wait_with_output());
            finished(&unpack, output)?;
        }
        if !left
            .iter()
            .any(|path| path.extension().is_some_and(|it| it == "pack"))
        {
            // What is left only describes the packs.
            return Ok(());
        }
        packs = left;
    }
    // Git uses a pack as soon as it sees its index, so that has to come last.
    packs.sort_by_key(|path| path.extension().is_some_and(|it| it == "idx"));
    let target = objects.join("pack");
    fs::create_dir_all(&target).with_context(context)?;
    for from in packs {
        let name = from.file_name().context("a pack without a name")?;
        fs::rename(&from, target.join(name)).with_context(context)?;
    }
    Ok(())
}

/// A pack with more objects than this stays one.
const MANY_OBJECTS: u32 = 2000;

/// How many objects a pack says that it has, see `gitformat-pack(5)`.
fn objects_in(pack: &Path) -> io::Result<u32> {
    let mut header = [0; 12];
    File::open(pack)?.read_exact(&mut header)?;
    let [.., a, b, c, d] = header;
    Ok(u32::from_be_bytes([a, b, c, d]))
}

/// Where the repository keeps its objects, as an absolute path.
pub(super) fn objects_of(repo: &Path) -> anyhow::Result<PathBuf> {
    let objects = git(repo, &["rev-parse", "--git-path", "objects"])?;
    std::path::absolute(repo.join(line_of(&objects))).context("find the objects")
}

/// What marks a temporary directory that a process is still using.
const IN_USE: &str = "scrum-in-use";

/// The beginning of the name of a temporary directory of this program.
const PREFIX: &str = "tmp_objdir-scrum-";

/// How old a temporary directory without a lock that a process holds has to be before it is
/// removed. A process of this program has a moment between making the directory and locking it,
/// and an older version of it had no lock at all.
const OLD_ENOUGH: Duration = Duration::from_secs(24 * 60 * 60);

/// `text` with the random part of the names of the temporary directories that [`directory_in`]
/// makes. A Git error can name one, and it is different from one attempt to the next. Putting
/// text through this twice gives the same as once.
pub(super) fn without_temporary_paths(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(PREFIX) {
        out.push_str(&rest[..at]);
        out.push_str(PREFIX);
        out.push('*');
        rest = &rest[at + PREFIX.len()..];
        if let Some(named) = rest.strip_prefix('*') {
            // The `*` of an earlier call.
            rest = named;
        } else {
            let end = rest
                .find(|c: char| !c.is_ascii_alphanumeric())
                .unwrap_or(rest.len());
            rest = &rest[end..];
        }
    }
    out.push_str(rest);
    out
}

/// A temporary directory next to the `objects`, with a lock that says that a process uses it.
/// If the process is killed, the lock goes away and the next attempt to follow can remove the
/// directory, also if `git gc` has not done so yet.
#[derive(Debug)]
pub(super) struct Temporary {
    dir: TempDir,
    lock: FileLock,
}

impl Temporary {
    pub(super) fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Keep the directory in use also by the child process of `command` if this process is
    /// killed while it runs.
    pub(super) fn share_with(&self, command: &mut Command) {
        let fd = self.lock.raw_fd();
        // SAFETY: between fork and exec only async-signal-safe functions may be called. `fcntl`
        // is, and turning its error into an `io::Error` allocates nothing.
        unsafe {
            command.pre_exec(move || {
                let fd = std::os::fd::BorrowedFd::borrow_raw(fd);
                rustix::io::fcntl_setfd(fd, rustix::io::FdFlags::empty())?;
                Ok(())
            });
        }
    }
}

/// A temporary directory next to the `objects`, see [`Temporary`].
pub(super) fn directory_in(objects: &Path) -> anyhow::Result<Temporary> {
    let dir = tempfile::Builder::new()
        .prefix(PREFIX)
        .tempdir_in(objects)
        .with_context(|| format!("create a directory in {}", objects.display()))?;
    let file = dir.path().join(IN_USE);
    let lock = File::create(&file).with_context(|| format!("create {}", file.display()))?;
    let lock = FileLock::try_exclusive(lock)
        .map_err(io::Error::from)
        .with_context(|| format!("lock {}", file.display()))?;
    Ok(Temporary { dir, lock })
}

/// Remove the temporary directories in `objects` that no process uses any more. Those that are
/// still in use, those that are too new to tell, and everything that this program did not make,
/// stay.
pub(super) fn remove_unused_directories(objects: &Path) {
    let entries = fs::read_dir(objects).into_iter().flatten().flatten();
    for entry in entries {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.starts_with(PREFIX) {
            continue;
        }
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let mark = path.join(IN_USE);
        let file = match File::options().read(true).write(true).open(&mark) {
            Ok(file) => Some(file),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(_) => continue,
        };
        let _held = match file.map(FileLock::try_exclusive) {
            Some(Ok(lock)) => Some(lock),
            Some(Err(TryLockError::WouldBlock)) | Some(Err(TryLockError::Error(_))) => continue,
            None => None,
        };
        if !is_old(&path) {
            continue;
        }
        let _ = fs::remove_dir_all(&path);
    }
}

/// Whether `path` has not been changed for at least [`OLD_ENOUGH`].
fn is_old(path: &Path) -> bool {
    let modified = path.metadata().and_then(|found| found.modified());
    let Ok(modified) = modified else {
        return false;
    };
    SystemTime::now()
        .duration_since(modified)
        .is_ok_and(|age| age >= OLD_ENOUGH)
}

/// Whether the commit is here, with everything that it consists of and its whole history.
pub(super) fn has(repo: &Path, commit: &str) -> anyhow::Result<bool> {
    if !is_commit_id(commit) {
        return Ok(false);
    }
    let output = process::output(&mut command(repo, &completeness(commit)));
    Ok(output.context("run git rev-list")?.status.success())
}

/// The arguments with which Git fails if something of `commit` is missing. What belongs to a
/// branch counts as complete, so this does not go through the whole history.
fn completeness(commit: &str) -> [&str; 6] {
    ["rev-list", "--objects", "--quiet", commit, "--not", "--all"]
}

/// The second half of [`receive`]: have `to` refer to `commit`.
pub(super) fn point(repo: &Path, to: Destination<'_>, commit: &str) -> anyhow::Result<Change> {
    let reference = to.reference();
    let change = match rev_parse(repo, &reference) {
        None => Change::Created,
        Some(before) if before == commit => return Ok(Change::Unchanged),
        Some(before) if branch_is_merged(repo, &before, commit)? => Change::Advanced,
        Some(before) => {
            // Git forgets it after a while, and nobody could tell the commits any more from
            // those of the human.
            if let Destination::Branch(branch) = to {
                received_commits::keep(repo, branch, &before)?;
            }
            Change::Rewritten { before }
        }
    };

    let settings = without_hooks(repo);
    let mut args: Vec<&str> = settings.iter().map(String::as_str).collect();
    match to {
        // With a log, everything that was ever saved would stay in the repository for months.
        Destination::Saved(_) => {
            args.extend(["-c", "core.logAllRefUpdates=false", "update-ref"]);
        }
        // The log tells later which commits have come from the other Machine, and the user may
        // have turned it off.
        _ => args.extend(["update-ref", "--create-reflog"]),
    }
    // Not through a symbolic reference, which could lead to a branch.
    args.extend(["--no-deref", "-m", "received through the hub"]);
    args.extend([reference.as_str(), commit]);
    git(repo, &args)?;
    Ok(change)
}

/// Have nothing refer any more to what was received at `at`. It does nothing if nothing does.
pub(super) fn forget(repo: &Path, at: Destination<'_>) -> anyhow::Result<()> {
    let reference = at.reference();
    let settings = without_hooks(repo);
    let mut args: Vec<&str> = settings.iter().map(String::as_str).collect();
    args.extend(["update-ref", "--no-deref", "-d", &reference]);
    git(repo, &args)?;
    Ok(())
}

/// The arguments that keep Git from running the hooks of the user, one of which could refuse
/// what it is asked to do. They come before the command.
pub(super) fn without_hooks(repo: &Path) -> Vec<String> {
    let mut settings = vec!["core.hooksPath=/dev/null".to_string()];
    // Those that are defined in the settings, which Git 2.54 introduced, can only be turned
    // off one by one.
    let hooks = ["config", "--null", "--name-only", "--get-regexp"];
    // It also fails if there are none.
    let hooks = git(repo, &[&hooks[..], &[r"^hook\..*\.event$"]].concat()).unwrap_or_default();
    settings.extend(
        String::from_utf8_lossy(&hooks)
            .split('\0')
            .filter_map(|name| Some(format!("{}.enabled=false", name.strip_suffix(".event")?))),
    );
    let with_option = |setting| ["-c".to_string(), setting];
    settings.into_iter().flat_map(with_option).collect()
}

fn sha256_of(file: &Path) -> io::Result<String> {
    let mut file = File::open(file)?;
    let mut hash = digest::Context::new(&digest::SHA256);
    let mut part = [0; 16 * 1024];
    loop {
        match file.read(&mut part)? {
            0 => break,
            length => hash.update(&part[..length]),
        }
    }
    Ok(hex(&hash.finish()))
}

pub(super) fn sha256(bytes: &[u8]) -> String {
    hex(&digest::digest(&digest::SHA256, bytes))
}

fn hex(hash: &digest::Digest) -> String {
    hash.as_ref().iter().map(|it| format!("{it:02x}")).collect()
}

/// Whether `text` is the full id of a commit, in a repository that uses SHA-1 or SHA-256.
pub(super) fn is_commit_id(text: &str) -> bool {
    let is_digit = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    matches!(text.len(), 40 | 64) && text.bytes().all(is_digit)
}

pub(super) fn line_of(output: &[u8]) -> String {
    String::from_utf8_lossy(output)
        .trim_end_matches('\n')
        .to_string()
}

/// Git, without the replacements of commits that only this repository knows.
pub(super) fn command(repo: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command.arg("--no-replace-objects").arg("-C").arg(repo);
    command.args(args);
    command
}

pub(super) fn git(repo: &Path, args: &[&str]) -> anyhow::Result<Vec<u8>> {
    let mut command = command(repo, args);
    let output = process::output(&mut command);
    finished(&command, output)
}

pub(super) fn finished(command: &Command, output: io::Result<Output>) -> anyhow::Result<Vec<u8>> {
    let name = || {
        let args = command.get_args().map(|arg| arg.to_string_lossy());
        format!("git {}", args.collect::<Vec<_>>().join(" "))
    };
    let output = output.with_context(|| format!("run {}", name()))?;
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!("{} failed: {}", name(), reason.trim()));
    }
    Ok(output.stdout)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    use std::collections::BTreeMap;
    use std::io::Write;

    use crate::test_fake::write_fake;

    /// Two Machines with a clone each of a repository with one commit, and a directory for
    /// the files that pass between them.
    struct Machines {
        _dir: tempfile::TempDir,
        here: PathBuf,
        there: PathBuf,
        files: PathBuf,
        first: String,
    }

    impl Machines {
        fn new() -> Self {
            Self::with_hash("sha1")
        }

        fn with_hash(hash: &str) -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            let [here, there, files] = ["here", "there", "files"].map(|name| dir.path().join(name));
            fs::create_dir(&files).expect("mkdir");
            fs::create_dir(&here).expect("mkdir");
            git(
                &here,
                &["init", "-q", "-b", "main", "--object-format", hash],
            );
            identify(&here);
            let first = commit(&here, "first");
            let clone = ["clone", "-q", path(&here), path(&there)];
            git(dir.path(), &clone);
            identify(&there);
            Self {
                _dir: dir,
                here,
                there,
                files,
                first,
            }
        }

        fn file(&self, name: &str) -> PathBuf {
            self.files.join(name)
        }

        /// Pack `main` here, and expect that there is something to send.
        fn pack(&self, theirs: &[&str], name: &str) -> Sent {
            let packed = pack_for(&self.here, "main", theirs, &self.file(name));
            Sent {
                file: self.file(name),
                sha256: packed.sha256.expect("something new"),
                commit: packed.commit,
            }
        }
    }

    struct Sent {
        file: PathBuf,
        sha256: String,
        commit: String,
    }

    impl Sent {
        /// `bytes` in place of a Bundle, with a message that says the same about the commit.
        /// The SHA-256 fits, as if the file had been like this from the beginning.
        fn with_content(&self, bytes: &[u8], name: &str) -> Self {
            let file = self.file.with_file_name(name);
            fs::write(&file, bytes).expect("write");
            Self {
                sha256: sha256_of(&file).expect("hash"),
                commit: self.commit.clone(),
                file,
            }
        }

        fn bundle(&self) -> Bundle<'_> {
            Bundle {
                file: &self.file,
                sha256: &self.sha256,
            }
        }

        fn receive(&self, repo: &Path, to: Destination<'_>) -> Result<Change, BundleError> {
            receive(repo, Some(self.bundle()), &self.commit, to)
        }
    }

    const MAIN: Destination<'_> = Destination::Branch("main");
    const ITEM: Destination<'_> = Destination::Item("S-12");

    fn pack_for(repo: &Path, branch: &str, theirs: &[&str], to: &Path) -> Packed {
        let theirs: Vec<String> = theirs.iter().map(ToString::to_string).collect();
        pack(repo, branch, &theirs, to).expect("pack")
    }

    pub(in crate::service) fn path(path: &Path) -> &str {
        path.to_str().expect("utf8")
    }

    /// Runs `command` in `sh` in `repo`, as an agent copies it from a brief.
    pub(in crate::service) fn shell(repo: &Path, command: &str) {
        let mut sh = Command::new("sh");
        sh.args(["-c", command]).current_dir(repo);
        let output = process::output(&mut sh).expect("run sh");
        assert!(
            output.status.success(),
            "{command}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// A repository on `main` with one commit and the branches `branches`, which all start there.
    pub(in crate::service) fn branches(branches: &[&str]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path().join("repo");
        fs::create_dir(&repo).expect("mkdir");
        git(&repo, &["init", "-q", "-b", "main"]);
        identify(&repo);
        commit(&repo, "initial");
        for branch in branches {
            git(&repo, &["branch", branch]);
        }
        (dir, repo)
    }

    /// Shadows the function that the module uses, which tests are not to depend on.
    pub(in crate::service) fn git(repo: &Path, args: &[&str]) -> String {
        let output = process::output(Command::new("git").arg("-C").arg(repo).args(args));
        let output = output.expect("run git");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "git {args:?} failed: {error}");
        line_of(&output.stdout)
    }

    /// Settings with which whoever runs in `repo` can commit. Git also need not look after every
    /// commit whether there is something to tidy up, which these repositories are too small for.
    pub(in crate::service) fn identify(repo: &Path) {
        let settings = "[user]\n\temail = test@example.com\n\tname = Test\n\
                        [commit]\n\tgpgSign = false\n\
                        [maintenance]\n\tauto = false\n";
        // Git would need a process for each of them.
        let config = fs::File::options()
            .append(true)
            .open(repo.join(".git/config"));
        let written = config.and_then(|mut config| config.write_all(settings.as_bytes()));
        written.expect("write the settings");
    }

    /// Commit a new file called `name`.
    pub(in crate::service) fn commit(repo: &Path, name: &str) -> String {
        fs::write(repo.join(name), name.repeat(100)).expect("write");
        git(repo, &["add", name]);
        git(repo, &["commit", "-q", "-m", name]);
        git(repo, &["rev-parse", "HEAD"])
    }

    fn at(repo: &Path, reference: &str) -> String {
        git(repo, &["rev-parse", reference])
    }

    /// Every file in `dir`, also those of Git, with its content.
    pub(in crate::service) fn everything_in(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut files = BTreeMap::new();
        let mut directories = vec![dir.to_path_buf()];
        while let Some(directory) = directories.pop() {
            for entry in fs::read_dir(&directory).expect("directory") {
                let path = entry.expect("entry").path();
                if path.is_dir() {
                    directories.push(path.clone());
                    files.insert(path, Vec::new());
                } else {
                    let content = fs::read(&path).expect("read");
                    files.insert(path, content);
                }
            }
        }
        files
    }

    /// The commits in the packs of `repo`. A new clone of a small repository has none.
    fn packed_commits(repo: &Path) -> Vec<String> {
        let mut commits = Vec::new();
        for entry in fs::read_dir(repo.join(".git/objects/pack")).expect("packs") {
            let pack = entry.expect("entry").path();
            if pack.extension().is_some_and(|it| it == "idx") {
                let listing = git(repo, &["verify-pack", "-v", path(&pack)]);
                let ids = listing
                    .lines()
                    .filter_map(|line| line.split_once(" commit "));
                commits.extend(ids.map(|(id, _)| id.to_string()));
            }
        }
        commits.sort();
        commits
    }

    fn sorted<const N: usize>(mut commits: [String; N]) -> [String; N] {
        commits.sort();
        commits
    }

    /// Something staged, something changed and something new.
    fn leave_work_undone(checkout: &Path) {
        fs::write(checkout.join("staged"), "staged").expect("write");
        git(checkout, &["add", "staged"]);
        fs::write(checkout.join("first"), "changed").expect("write");
        fs::write(checkout.join("untracked"), "untracked").expect("write");
    }

    #[test]
    fn only_missing_commits_are_sent_and_the_same_ones_arrive() {
        let machines = Machines::new();
        let there = &machines.there;
        let second = commit(&machines.here, "second");
        let third = commit(&machines.here, "third");

        let sent = machines.pack(&[&machines.first], "one");
        assert_eq!(sent.commit, third);
        let change = sent.receive(there, MAIN).expect("receive");

        assert_eq!(change, Change::Created);
        assert_eq!(at(there, "refs/remotes/hub/main"), third);
        assert_eq!(
            packed_commits(there),
            sorted([second.clone(), third.clone()])
        );
        let content = git(there, &["show", "refs/remotes/hub/main:third"]);
        assert_eq!(content, "third".repeat(100));

        let fourth = commit(&machines.here, "fourth");
        let sent = machines.pack(&[&third], "two");
        let header = Header::read(&sent.file).expect("read").expect("a bundle");
        assert_eq!(header.needs, [third.as_str()]);
        let change = sent.receive(there, MAIN).expect("receive");

        assert_eq!(change, Change::Advanced);
        assert_eq!(at(there, "refs/remotes/hub/main"), fourth);
        let all = sorted([second, third, fourth]);
        assert_eq!(packed_commits(there), all);

        // The same message once more.
        let before = everything_in(there);
        let change = sent.receive(there, MAIN).expect("receive");
        assert_eq!(change, Change::Unchanged);
        assert!(everything_in(there) == before, "something was written");

        git(there, &["fsck", "--strict"]);
    }

    #[test]
    fn a_report_goes_from_the_other_machine_to_a_place_of_its_item() {
        let machines = Machines::new();
        let (main_machine, other) = (&machines.here, &machines.there);
        git(other, &["checkout", "-q", "-b", "scrum/demo/s-12"]);
        let done = commit(other, "done");
        let file = machines.file("report");

        let packed = pack_for(other, "scrum/demo/s-12", &[&machines.first], &file);
        let sent = Sent {
            file,
            sha256: packed.sha256.expect("something new"),
            commit: packed.commit,
        };
        sent.receive(main_machine, ITEM).expect("receive");

        assert_eq!(at(main_machine, "refs/scrum/incoming/s-12"), done);
        assert_eq!(git(main_machine, &["branch", "--all"]), "* main");
    }

    #[test]
    fn without_new_commits_there_is_no_file() {
        let machines = Machines::new();
        let (here, there) = (&machines.here, &machines.there);
        let second = commit(here, "second");
        let nothing = |commit: &str| Packed {
            commit: commit.to_string(),
            sha256: None,
        };
        let file = machines.file("none");
        assert_eq!(pack_for(here, "main", &[&second], &file), nothing(&second));
        // They have more than the branch.
        git(here, &["branch", "old", &machines.first]);
        let packed = pack_for(here, "old", &[&second], &file);
        assert_eq!(packed, nothing(&machines.first));
        assert!(everything_in(&machines.files).is_empty());

        // The message has a commit all the same.
        let change = receive(there, None, &machines.first, MAIN).expect("receive");
        assert_eq!(change, Change::Created);
        assert_eq!(at(there, "refs/remotes/hub/main"), machines.first);

        let before = everything_in(there);
        for not_here in [second.as_str(), "main", "--all", ""] {
            let error = receive(there, None, not_here, MAIN).expect_err("not here");
            assert!(
                matches!(&error, BundleError::MissingCommits(missing) if missing == &[not_here]),
                "{error}"
            );
        }
        assert!(everything_in(there) == before, "something was written");
    }

    #[test]
    fn a_machine_that_lacks_what_the_commits_build_on_says_which() {
        let machines = Machines::new();
        let there = &machines.there;
        let second = commit(&machines.here, "second");
        let third = commit(&machines.here, "third");
        let before = everything_in(there);

        let sent = machines.pack(&[&second], "too-little");
        let error = sent.receive(there, MAIN).expect_err("second is missing");

        assert!(
            matches!(&error, BundleError::MissingCommits(missing) if missing == &[second.as_str()]),
            "{error}"
        );
        assert_eq!(error.to_string(), format!("this repository lacks {second}"));
        assert!(everything_in(there) == before, "something was written");

        let sent = machines.pack(&[&machines.first], "enough");
        sent.receive(there, MAIN).expect("receive");
        assert_eq!(at(there, "refs/remotes/hub/main"), third);
    }

    /// Pack the branch `item` with what they lack of `main`.
    fn pack_both(machines: &Machines, theirs: &[&str], name: &str) -> (Packed, String, PathBuf) {
        let file = machines.file(name);
        let theirs: Vec<String> = theirs.iter().map(ToString::to_string).collect();
        let packed = pack_with_base(&machines.here, "item", "main", &theirs, &file);
        let (packed, base) = packed.expect("pack");
        (packed, base, file)
    }

    fn take_both(repo: &Path, packed: &Packed, base: &str, file: &Path) -> Result<(), BundleError> {
        let sha256 = packed.sha256.as_deref();
        let bundle = sha256.map(|sha256| Bundle { file, sha256 });
        take_out_all(repo, bundle, &[&packed.commit, base], Keep::AsPack)
    }

    #[test]
    fn what_has_to_be_merged_comes_with_the_branch() {
        let machines = Machines::new();
        let (here, there) = (&machines.here, &machines.there);
        let first = machines.first.as_str();
        git(here, &["checkout", "-q", "-b", "item"]);
        let done = commit(here, "done");
        git(here, &["checkout", "-q", "main"]);
        let newest = commit(here, "newest");

        let (packed, base, file) = pack_both(&machines, &[first], "both");
        assert_eq!((&packed.commit, &base), (&done, &newest));
        // An earlier version takes only a file that says where the branch is, and nothing else.
        let header = Header::read(&file).expect("read").expect("a bundle");
        assert_eq!(header.brings, [done.as_str()]);
        let old = Sent {
            sha256: packed.sha256.clone().expect("something new"),
            commit: packed.commit.clone(),
            file: file.clone(),
        };
        let earlier = machines.file("earlier");
        git(&machines.files, &["clone", "-q", path(there), "earlier"]);
        old.receive(&earlier, ITEM).expect("receive");
        assert_eq!(at(&earlier, "refs/scrum/incoming/s-12"), done);

        take_both(there, &packed, &base, &file).expect("take out");
        for commit in [&done, &newest] {
            assert!(has(there, commit).expect("look"), "{commit}");
        }
        git(there, &["fsck", "--strict"]);
    }

    #[test]
    fn what_has_to_be_merged_comes_alone_if_the_branch_is_there() {
        let machines = Machines::new();
        let (here, there) = (&machines.here, &machines.there);
        git(here, &["branch", "item"]);
        let newest = commit(here, "newest");

        let (packed, base, file) = pack_both(&machines, &[&machines.first], "base");
        assert_eq!((&packed.commit, &base), (&machines.first, &newest));
        let header = Header::read(&file).expect("read").expect("a bundle");
        assert_eq!(header.brings, [newest.as_str()]);
        take_both(there, &packed, &base, &file).expect("take out");
        assert!(has(there, &newest).expect("look"));

        // They have the branch as well as what it has to be merged with.
        let (packed, base, file) = pack_both(&machines, &[&newest], "nothing");
        assert_eq!((&packed.commit, &base), (&machines.first, &newest));
        assert_eq!(packed.sha256, None);
        assert!(!file.exists());
        take_both(there, &packed, &base, &file).expect("nothing to take out");
    }

    #[test]
    fn everything_that_is_needed_and_not_there_is_named() {
        let machines = Machines::new();
        let (here, there) = (&machines.here, &machines.there);
        git(here, &["checkout", "-q", "-b", "item"]);
        let done = commit(here, "done");
        git(here, &["checkout", "-q", "main"]);
        let newest = commit(here, "newest");
        let missing = |result: Result<(), BundleError>| match result {
            Err(BundleError::MissingCommits(missing)) => missing,
            other => panic!("{other:?}"),
        };

        let nothing = Packed {
            commit: done.clone(),
            sha256: None,
        };
        let file = machines.file("item");
        let lacks = missing(take_both(there, &nothing, &newest, &file));
        assert_eq!(lacks, [done.clone(), newest.clone()]);

        // The first message brings only the branch. What it brings stays.
        let packed = pack_for(here, "item", &[&machines.first], &file);
        let lacks = missing(take_both(there, &packed, &newest, &file));
        assert_eq!(lacks, [newest.as_str()]);
        assert!(has(there, &done).expect("look"));

        // A file that brings neither of the two is not for this message.
        let other = commit(here, "other");
        let sent = machines.pack(&[&newest], "other");
        let result = take_out_all(there, Some(sent.bundle()), &[&done, &newest], Keep::AsPack);
        match result {
            Err(BundleError::OtherCommit { expected, found }) => {
                assert_eq!(expected, format!("{done} or {newest}"));
                assert_eq!(found, other);
            }
            result => panic!("{result:?}"),
        }
    }

    #[test]
    fn a_rewritten_history_is_received_and_reported() {
        let machines = Machines::new();
        let (here, there) = (&machines.here, &machines.there);
        let old = commit(here, "old");
        let sent = machines.pack(&[&machines.first], "one");
        sent.receive(there, MAIN).expect("receive");
        git(
            there,
            &["merge", "-q", "--ff-only", "refs/remotes/hub/main"],
        );

        git(here, &["reset", "-q", "--hard", &machines.first]);
        let new = commit(here, "new");
        let sent = machines.pack(&[&old], "two");
        let change = sent.receive(there, MAIN).expect("receive");

        let rewritten = |before: &str| Change::Rewritten {
            before: before.to_string(),
        };
        assert_eq!(change, rewritten(&old));
        assert_eq!(at(there, "refs/remotes/hub/main"), new);
        assert_eq!(at(there, "main"), old, "the branch is the user's");
        assert_eq!(packed_commits(there), sorted([old, new.clone()]));

        // Back to a commit that the other Machine has: there is nothing to send.
        git(here, &["reset", "-q", "--hard", &machines.first]);
        let packed = pack_for(here, "main", &[&new], &machines.file("three"));
        assert_eq!(packed.sha256, None);
        let change = receive(there, None, &packed.commit, MAIN).expect("receive");
        assert_eq!(change, rewritten(&new));
        assert_eq!(at(there, "refs/remotes/hub/main"), machines.first);
    }

    #[test]
    fn commits_that_are_not_known_here_are_ignored() {
        let machines = Machines::new();
        let there = &machines.there;
        let theirs = commit(there, "theirs");
        let second = commit(&machines.here, "second");
        let blob = at(&machines.here, "main:second");

        // `main` is a branch here, and the last ones are no commits at all.
        let others = [&theirs, "main", "--all", "", "HEAD", &second[..12], &blob];
        for (known, needs) in [(None, None), (Some(&machines.first), Some(&machines.first))] {
            let mut reported = others.to_vec();
            reported.extend(known.map(String::as_str));
            let sent = machines.pack(&reported, "bundle");
            let header = Header::read(&sent.file).expect("read").expect("a bundle");
            assert_eq!(header.needs, Vec::from_iter(needs.cloned()));

            sent.receive(there, MAIN).expect("receive");
            assert_eq!(at(there, "refs/remotes/hub/main"), second);
            git(there, &["update-ref", "-d", "refs/remotes/hub/main"]);
        }
        assert_eq!(at(there, "main"), theirs);
    }

    #[test]
    fn a_file_that_has_changed_on_its_way_is_refused() {
        let machines = Machines::new();
        let there = &machines.there;
        commit(&machines.here, "second");
        let sent = machines.pack(&[&machines.first], "bundle");
        leave_work_undone(there);
        let before = everything_in(there);
        let intact = fs::read(&sent.file).expect("read");

        let refused = |content: &[u8]| {
            fs::write(&sent.file, content).expect("write");
            let error = sent.receive(there, MAIN).expect_err("damaged");
            assert!(matches!(error, BundleError::Damaged { .. }), "{error}");
        };
        for changed in 0..intact.len() {
            let mut content = intact.clone();
            content[changed] ^= 1;
            refused(&content);
        }
        for length in 0..intact.len() {
            refused(&intact[..length]);
        }
        refused(&[&intact[..], b"!"].concat());

        assert!(everything_in(there) == before, "something was written");
        assert_eq!(everything_in(&machines.files).len(), 1);
        fs::write(&sent.file, &intact).expect("write");
        sent.receive(there, MAIN).expect("receive");
    }

    /// Here Git notices it, and would leave a file among the objects.
    #[test]
    fn a_file_that_was_wrong_from_the_beginning_leaves_nothing_behind() {
        let machines = Machines::new();
        let there = &machines.there;
        commit(&machines.here, "second");
        let sent = machines.pack(&[&machines.first], "bundle");
        let intact = fs::read(&sent.file).expect("read");
        let pack = intact.windows(4).position(|it| it == b"PACK");
        let pack = pack.expect("the objects");
        leave_work_undone(there);
        let before = everything_in(there);

        let refused = |content: &[u8]| {
            let wrong = sent.with_content(content, "wrong");
            let error = wrong.receive(there, MAIN).expect_err("wrong");
            assert!(everything_in(there) == before, "{error} left something");
            error
        };
        for length in [0, 5, pack - 1] {
            let error = refused(&intact[..length]);
            assert!(matches!(error, BundleError::NotABundle), "{error}");
        }
        for length in [pack, pack + 4, pack + 20, intact.len() - 1] {
            let error = refused(&intact[..length]);
            assert!(matches!(error, BundleError::Failed(_)), "{error}");
        }
        for changed in [pack, pack + 7, (pack + intact.len()) / 2, intact.len() - 1] {
            let mut content = intact.clone();
            content[changed] ^= 1;
            let error = refused(&content);
            assert!(matches!(error, BundleError::Failed(_)), "{error}");
        }

        // The pack is fine, but does not contain what its commit consists of.
        let tree = at(&machines.here, "main^{tree}");
        let without_tree = machines.file("without-tree");
        let script = format!(
            "{{ head -c {pack} \"$1\"; git -C \"$2\" rev-parse main | \
             git -C \"$2\" pack-objects -q --stdout; }} >\"$3\"",
        );
        let mut command = Command::new("sh");
        command.args(["-c", &script, "sh"]);
        command.args([&sent.file, &machines.here, &without_tree]);
        assert!(process::status(&mut command).expect("run").success());
        let error = refused(&fs::read(&without_tree).expect("read"));
        assert!(error.to_string().contains(&tree), "{error}");
    }

    #[test]
    fn another_commit_than_the_message_says_is_refused() {
        let machines = Machines::new();
        let there = &machines.there;
        let second = commit(&machines.here, "second");
        let sent = machines.pack(&[&machines.first], "bundle");
        receive(there, None, &machines.first, MAIN).expect("receive");
        leave_work_undone(there);
        let before = everything_in(there);

        // It is here, but it is not what the Bundle contains.
        for said in [machines.first.as_str(), "main", ""] {
            let error = receive(there, Some(sent.bundle()), said, MAIN).expect_err("another");
            let BundleError::OtherCommit { expected, found } = &error else {
                panic!("{error}");
            };
            assert_eq!((expected.as_str(), found), (said, &second));
        }

        assert!(everything_in(there) == before, "something was written");
    }

    #[test]
    fn a_failure_at_the_very_end_can_be_repeated() {
        let machines = Machines::new();
        let there = &machines.there;
        let second = commit(&machines.here, "second");
        let sent = machines.pack(&[&machines.first], "bundle");
        receive(there, None, &machines.first, MAIN).expect("receive");
        let work = |repo: &Path| {
            (
                git(repo, &["for-each-ref"]),
                fs::read(repo.join(".git/index")),
            )
        };
        let (references, index) = work(there);
        // Somebody else is changing it.
        let lock = there.join(".git/refs/remotes/hub/main.lock");
        fs::write(&lock, "").expect("lock");

        let error = sent.receive(there, MAIN).expect_err("locked");

        assert!(matches!(error, BundleError::Failed(_)), "{error}");
        let (references_after, index_after) = work(there);
        assert_eq!(references_after, references);
        assert_eq!(index_after.expect("index"), index.expect("index"));
        let objects = fs::read_dir(there.join(".git/objects")).expect("objects");
        for entry in objects.map(|entry| entry.expect("entry").file_name()) {
            assert!(!path(entry.as_ref()).starts_with("tmp_"), "{entry:?}");
        }

        fs::remove_file(&lock).expect("unlock");
        assert_eq!(
            sent.receive(there, MAIN).expect("receive"),
            Change::Advanced
        );
        assert_eq!(at(there, "refs/remotes/hub/main"), second);
        assert_eq!(packed_commits(there), [second]);
    }

    #[test]
    fn a_branch_that_is_checked_out_and_its_changes_stay_as_they_are() {
        let machines = Machines::new();
        let there = &machines.there;
        let worktree = machines.file("worktree");
        let add = ["worktree", "add", "-q", "-b", "scrum/demo/s-12"];
        git(there, &[&add[..], &[path(&worktree)]].concat());
        let checkouts = [there, &worktree];
        for checkout in checkouts {
            leave_work_undone(checkout);
        }
        let state = |checkout: &Path| {
            let index = git(checkout, &["ls-files", "--stage"]);
            let status = git(checkout, &["status", "--porcelain", "--branch"]);
            let head = at(checkout, "HEAD");
            let changed = fs::read(checkout.join("first")).expect("read");
            (index, status, head, changed)
        };
        let before = checkouts.map(|checkout| state(checkout));
        let second = commit(&machines.here, "second");
        git(&machines.here, &["branch", "scrum/demo/s-12"]);

        // Each branch, from each checkout.
        for (branch, to) in [("main", MAIN), ("scrum/demo/s-12", ITEM)] {
            let file = machines.file("bundle");
            let packed = pack_for(&machines.here, branch, &[&machines.first], &file);
            let sent = Sent {
                file,
                sha256: packed.sha256.expect("something new"),
                commit: packed.commit,
            };
            for checkout in checkouts {
                let change = sent.receive(checkout, to).expect("receive");
                assert_eq!(change, Change::Created);
                assert_eq!(at(there, &to.reference()), second);
                git(there, &["update-ref", "-d", &to.reference()]);
            }
        }

        assert_eq!(checkouts.map(|checkout| state(checkout)), before);
    }

    /// The settings of a repository count as much as those of the user, which a test cannot
    /// change for this process alone.
    #[test]
    fn the_settings_of_the_user_make_no_difference() {
        let machines = Machines::new();
        let (here, there) = (&machines.here, &machines.there);
        let hooks = machines.file("hooks");
        fs::create_dir(&hooks).expect("mkdir");
        let ran = machines.file("a-hook-ran");
        let refuse = format!("#!/bin/sh\ntouch '{}'\nexit 1\n", ran.display());
        for hook in ["reference-transaction", "post-index-change", "pre-auto-gc"] {
            write_fake(hooks.join(hook), &refuse);
        }
        let hook = path(&hooks.join("reference-transaction")).to_string();
        // A signature that nobody can check any more.
        commit(here, "second");
        let unsigned = git(here, &["cat-file", "commit", "HEAD"]);
        let signature = "\ngpgsig -----BEGIN SSH SIGNATURE-----\n nonsense\n \
                         -----END SSH SIGNATURE-----\n\n";
        let signed = machines.file("signed");
        fs::write(&signed, unsigned.replacen("\n\n", signature, 1)).expect("write");
        let signed = git(here, &["hash-object", "-t", "commit", "-w", path(&signed)]);
        git(here, &["reset", "-q", "--hard", &signed]);
        // For Git, the commit has no parent now.
        git(here, &["replace", "--graft", &signed]);
        git(there, &["tag", "mine"]);
        git(there, &["update-ref", "refs/remotes/hub/other", "HEAD"]);
        for repo in [here, there] {
            for (name, value) in [
                ("commit.gpgSign", "true"),
                ("tag.gpgSign", "true"),
                ("gpg.program", "false"),
                ("log.showSignature", "true"),
                ("color.ui", "always"),
                ("core.abbrev", "4"),
                ("core.logAllRefUpdates", "always"),
                ("core.hooksPath", path(&hooks)),
                // Git knows these since 2.54.
                ("hook.strict.event", "reference-transaction"),
                ("hook.strict.command", &hook),
                ("fetch.prune", "true"),
                ("fetch.pruneTags", "true"),
                ("remote.hub.url", "/nowhere"),
                ("remote.hub.prune", "true"),
                ("transfer.fsckObjects", "true"),
                ("protocol.allow", "never"),
                ("url.https://example.invalid/.insteadOf", "/"),
            ] {
                git(repo, &["config", name, value]);
            }
        }
        let references = |repo: &Path| {
            let format = "--format=%(objectname) %(refname)";
            let list = git(repo, &["for-each-ref", format]);
            list.lines().map(str::to_string).collect::<Vec<_>>()
        };
        let mut expected = references(there);

        let sent = machines.pack(&[&machines.first], "bundle");
        let header = Header::read(&sent.file).expect("read").expect("a bundle");
        assert_eq!(header.needs, [machines.first.as_str()]);
        for to in [MAIN, ITEM] {
            assert_eq!(sent.receive(there, to).expect("receive"), Change::Created);
            expected.push(format!("{signed} {}", to.reference()));
        }

        expected.sort_by_key(|line| line.split(' ').nth(1).map(str::to_string));
        assert_eq!(references(there), expected);
        assert!(!ran.exists(), "a hook has run");
        let arrived = git(there, &["cat-file", "commit", &sent.commit]);
        assert!(arrived.contains("BEGIN SSH SIGNATURE"), "{arrived}");
    }

    #[test]
    fn a_repository_that_uses_sha256_works_as_well() {
        let machines = Machines::with_hash("sha256");
        let second = commit(&machines.here, "second");
        assert_eq!(second.len(), 64);
        let sent = machines.pack(&[&machines.first], "bundle");
        sent.receive(&machines.there, ITEM).expect("receive");
        assert_eq!(at(&machines.there, &ITEM.reference()), second);
    }

    #[test]
    fn what_cannot_be_packed_leaves_no_file() {
        let machines = Machines::new();
        let here = &machines.here;
        let before = everything_in(here);
        let file = machines.file("bundle");
        // The last one means a commit, but it is no branch.
        for branch in ["gone", "main~0"] {
            let error = pack(here, branch, &[], &file).expect_err("no such branch");
            assert!(error.to_string().contains(branch), "{error}");
        }
        let error = pack(&machines.files, "main", &[], &file).expect_err("no repository");
        assert!(error.to_string().contains("git"), "{error}");
        assert!(everything_in(&machines.files).is_empty());

        // An object that belongs to the branch is gone.
        let blob = at(here, "main:first");
        let object = here.join(".git/objects").join(&blob[..2]).join(&blob[2..]);
        let content = fs::read(&object).expect("read");
        fs::remove_file(&object).expect("remove");
        pack(here, "main", &[], &file).expect_err("incomplete");
        assert!(everything_in(&machines.files).is_empty());
        fs::write(&object, content).expect("write");
        assert!(everything_in(here) == before, "something was written");

        pack(here, "main", &[], &machines.file("no/directory")).expect_err("no directory");
        pack(here, "main", &[], &file).expect("pack");
    }

    #[test]
    fn a_repository_that_does_not_exist_lacks_no_commits() {
        let machines = Machines::new();
        let error = receive(&machines.files, None, &machines.first, MAIN).expect_err("none");
        assert!(matches!(error, BundleError::Failed(_)), "{error}");
    }

    #[test]
    fn temporary_directory_names_are_left_out_once() {
        let text = "fatal: /code/demo/.git/objects/tmp_objdir-scrum-Ab12Cd/files/third: smudge \
                    filter failed";
        let once = without_temporary_paths(text);
        assert_eq!(
            once,
            "fatal: /code/demo/.git/objects/tmp_objdir-scrum-*/files/third: smudge filter failed"
        );
        assert_eq!(without_temporary_paths(&once), once);
        assert_eq!(
            without_temporary_paths("tmp_objdir-scrum-Ab12Cd"),
            "tmp_objdir-scrum-*"
        );
        assert_eq!(
            without_temporary_paths("tmp_objdir-scrum-*"),
            "tmp_objdir-scrum-*"
        );
    }

    #[test]
    fn the_hash_of_a_file_is_that_of_its_whole_content() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("file");
        // Both are examples in FIPS 180-2. The second one is longer than what is read at once.
        for (content, hash) in [
            (
                "abc".to_string(),
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
            (
                "a".repeat(1_000_000),
                "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0",
            ),
        ] {
            fs::write(&file, content).expect("write");
            assert_eq!(sha256_of(&file).expect("hash"), hash);
        }
    }
}
