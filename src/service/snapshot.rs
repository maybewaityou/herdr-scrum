//! A worktree as it is at one moment, as commits: at startup into the repository itself, for
//! Earlier Work, and while an agent works into a repository of its own that goes into a Bundle.
//!
//! Nothing that the agent could notice is touched: neither its branch, nor what it has staged, nor
//! its files, and no hook of the repository runs. Git writes to an index of its own, and, while an
//! agent works, also to a repository of its own, which only borrows what the real ones have and is
//! gone afterwards. So not even an object or a reference is left in the repository then.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use anyhow::{Context, anyhow, bail};
use jiff::Timestamp;

use super::bundle::{
    Packed, Temporary, command, directory_in, finished, git, line_of, objects_of, pack,
    without_hooks,
};
use super::held_index::copy_index;
use crate::process;

/// Git has to look at every file in a large repository. If it takes longer than this, something is
/// wrong, such as a filter that waits for a server.
const LIMIT: Duration = Duration::from_secs(5 * 60);

/// If the files that are not committed are larger than this together, they are not even read:
/// compressed, they would still be too large for a message.
const LARGEST_CHANGES: u64 = 256 * 1024 * 1024;

/// The branch in the repository of a snapshot, and in its Bundle. It is never one of the user's.
const BRANCH: &str = "progress";

/// Settings for Git that takes a snapshot, besides those that keep hooks from running.
const SETTINGS: [&str; 8] = [
    // It would ask a process that watches the files for the real index.
    "-c",
    "core.fsmonitor=false",
    // The index is a copy of its own, without a shared part next to it.
    "-c",
    "core.splitIndex=false",
    // A file that Git would only warn about is part of the work as well.
    "-c",
    "core.safecrlf=false",
    "-c",
    "advice.addEmbeddedRepo=false",
];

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
    /// The files belong to a commit that is not the one of the branch.
    #[error("a rebase of its branch is not finished")]
    InRebase,
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

/// A repository of its own that has all objects of another one, and forgets what is added to it.
pub(super) struct Snapshot {
    own: Temporary,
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
        let shallow = git_path(repo, "shallow")?;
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
        let index = self.index();
        let objects = self.objects();
        let message = format!("{about}: what was not committed at {now}");
        let date = format!("@{} +0000", now.as_second());
        take(&Making {
            worktree,
            tip,
            index: &index,
            objects: Some(&objects),
            message: &message,
            date: &date,
            largest: Some(LARGEST_CHANGES),
            limit: Some(LIMIT),
            allow_missing: true,
        })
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

/// How a snapshot of what is not committed in a worktree is made.
struct Making<'a> {
    /// The worktree that is looked at.
    worktree: &'a Path,
    /// The commit that the snapshot is on top of.
    tip: &'a str,
    /// Where Git writes the index, a copy of the one of the worktree.
    index: &'a Path,
    /// Where Git writes the objects, if not into the repository of the worktree.
    objects: Option<&'a Path>,
    /// The message of the commit.
    message: &'a str,
    /// The date of the commit, as Git writes it: `@<seconds> +0000`.
    date: &'a str,
    /// If the files that are not committed are larger than this together, they are not read.
    largest: Option<u64>,
    /// How long `git add` may take.
    limit: Option<Duration>,
    /// Whether a file that Git could not read may stay out of the commit.
    allow_missing: bool,
}

/// The changes that nobody has committed in `worktree`, as a commit in the repository itself, on
/// top of what is checked out there. New files are in it, those that Git ignores are not. `None` if
/// there is nothing else than that.
///
/// The worktree, its index and its branch stay as they are. The same files give the same commit.
pub(super) fn in_repository(worktree: &Path) -> anyhow::Result<Option<String>> {
    let head = line_of(&git(worktree, &["rev-parse", "--verify", "HEAD"])?);
    let directory = tempfile::tempdir().context("create a directory for an index")?;
    let index = directory.path().join("index");
    let date = git(worktree, &["show", "--no-patch", "--format=%ct", &head])?;
    let date = format!("@{} +0000", line_of(&date).trim());
    let changes = take(&Making {
        worktree,
        tip: &head,
        index: &index,
        objects: None,
        message: "Changes that are not committed yet",
        date: &date,
        largest: None,
        limit: None,
        allow_missing: false,
    })?;
    Ok(changes.map(|changes| changes.commit))
}

/// Take what is not committed in the worktree of `making`, on top of its tip, as a commit. New
/// files are in it, those that Git ignores are not. `None` if there is nothing else than the tip.
fn take(making: &Making) -> Result<Option<Changes>, NoChanges> {
    borrow_index(making.worktree, making.index)?;
    let own = git_settings(making.worktree);
    let settings: Vec<&str> = own.iter().map(String::as_str).collect();
    let git = SnapshotGit { making };
    if let Some(largest) = making.largest {
        let size = size_of_changes(&git, &settings)?;
        if size > largest {
            return Err(NoChanges::TooLarge(size));
        }
    }

    let mut add_args = settings.clone();
    add_args.extend(["add", "--all", "--ignore-errors"]);
    let mut add = git.command(&add_args);
    let output = match making.limit {
        Some(limit) => {
            let output = process::output_within(&mut add, limit).context("run git add")?;
            match output {
                Some(output) => output,
                None => {
                    return Err(anyhow!("git add took more than {} s", limit.as_secs()).into());
                }
            }
        }
        None => process::output(&mut add).context("run git add")?,
    };
    // It has added the others. A file may also be gone because the agent has just removed it.
    let missing = (output.status.code() == Some(1)).then(|| {
        let error = String::from_utf8_lossy(&output.stderr);
        error.lines().next().unwrap_or_default().trim().to_string()
    });
    if missing.is_none() {
        finished(&add, Ok(output))?;
    }
    if let Some(missing) = &missing
        && !making.allow_missing
    {
        return Err(anyhow!("a file could not be read: {missing}").into());
    }

    let with_settings = |args: &[&str]| {
        let mut all = settings.clone();
        all.extend_from_slice(args);
        git.run(&all)
    };
    let tree = with_settings(&["write-tree"])?;
    let tip = making.tip;
    let spec = format!("{tip}^{{tree}}");
    if tree == with_settings(&["rev-parse", &spec])? {
        return Ok(None);
    }
    let mut commit = git.command(&[
        "commit-tree",
        "--no-gpg-sign",
        "-p",
        tip,
        "-m",
        making.message,
        &tree,
    ]);
    // Whether this computer has a name for commits does not matter, because this is none of the
    // agent's.
    for who in ["AUTHOR", "COMMITTER"] {
        commit.env(format!("GIT_{who}_NAME"), "herdr-scrum");
        commit.env(format!("GIT_{who}_EMAIL"), "herdr-scrum@localhost");
        commit.env(format!("GIT_{who}_DATE"), making.date);
    }
    let output = process::output(&mut commit);
    Ok(Some(Changes {
        commit: line_of(&finished(&commit, output)?),
        tree,
        missing,
    }))
}

/// Settings for Git that reads or writes the index of a snapshot: no hooks, no watcher, no split
/// index, and no complaints about line endings or embedded repositories.
fn git_settings(worktree: &Path) -> Vec<String> {
    let mut settings = without_hooks(worktree);
    settings.extend(SETTINGS.iter().map(|setting| setting.to_string()));
    settings
}

/// Git in the worktree of a snapshot, with the index of the snapshot and, if it has them, its
/// objects.
struct SnapshotGit<'a> {
    making: &'a Making<'a>,
}

impl SnapshotGit<'_> {
    fn command(&self, args: &[&str]) -> Command {
        let mut command = command(self.making.worktree, args);
        command.env("GIT_INDEX_FILE", self.making.index);
        if let Some(objects) = self.making.objects {
            command.env("GIT_OBJECT_DIRECTORY", objects);
        }
        command.env("GIT_OPTIONAL_LOCKS", "0");
        command
    }

    fn run(&self, args: &[&str]) -> anyhow::Result<String> {
        let mut command = self.command(args);
        let output = process::output(&mut command);
        Ok(line_of(&finished(&command, output)?))
    }
}

/// Begin with what the index of `worktree` knows about its files, so that Git only reads those
/// that have changed. It also has those that are ignored but were added all the same.
///
/// The copy keeps the date of the index, so that a file that changed in the same second is not
/// taken for one that is unchanged.
fn borrow_index(worktree: &Path, to: &Path) -> anyhow::Result<()> {
    let theirs = git_path(worktree, "index")?;
    match copy_index(&theirs, to) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(error).with_context(|| format!("copy {}", theirs.display()))
        }
        _ => Ok(()),
    }
}

fn size_of_changes(git: &SnapshotGit, settings: &[&str]) -> anyhow::Result<u64> {
    let list = [
        "ls-files",
        "--others",
        "--modified",
        "--exclude-standard",
        "-z",
    ];
    let mut command = git.command(&[settings, &list[..]].concat());
    let output = process::output(&mut command);
    let files = finished(&command, output)?;
    let paths = files
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty());
    let sizes = paths.filter_map(|path| {
        let path = git.making.worktree.join(OsStr::from_bytes(path));
        let file = path.symlink_metadata().ok()?;
        file.is_file().then_some(file.len())
    });
    Ok(sizes.sum())
}

/// Where Git has the file `name` of its own for `worktree`.
pub(super) fn git_path(worktree: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let path = git(worktree, &["rev-parse", "--git-path", name])?;
    let path = path.strip_suffix(b"\n").unwrap_or(&path);
    // Relative to the directory that Git ran in.
    Ok(worktree.join(OsStr::from_bytes(path)))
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

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::BTreeMap;
    use std::os::unix::fs::{PermissionsExt, symlink};

    use crate::service::bundle::tests::{commit, everything_in, identify};
    use crate::service::bundle::{Bundle, Keep, take_out};
    use crate::test_fake::write_fake;
    use tempfile::TempDir;

    const TIP: &str = "scrum/demo/s-1";

    /// A repository, the worktree of an agent, and a clone on another computer.
    struct Places {
        dir: TempDir,
        repo: PathBuf,
        worktree: PathBuf,
        there: PathBuf,
        base: String,
    }

    fn run(repo: &Path, args: &[&str]) -> String {
        let output = git(repo, args).unwrap_or_else(|error| panic!("{error:#}"));
        line_of(&output)
    }

    fn now() -> Timestamp {
        "2026-12-28T08:30:00Z".parse().expect("a time")
    }

    impl Places {
        fn new() -> Self {
            Self::with_hash("sha1")
        }

        fn with_hash(hash: &str) -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            let place = |name: &str| dir.path().join(name);
            let [repo, worktree, there] = ["repo", "worktree", "there"].map(place);
            fs::create_dir(&repo).expect("mkdir");
            run(
                &repo,
                &["init", "-q", "-b", "main", "--object-format", hash],
            );
            identify(&repo);
            fs::write(repo.join(".gitignore"), "*.log\n").expect("write");
            run(&repo, &["add", ".gitignore"]);
            for name in ["kept", "changed", "removed"] {
                commit(&repo, name);
            }
            let base = commit(&repo, "staged");
            let clone = ["clone", "-q", text(&repo), text(&there)];
            run(dir.path(), &clone);
            let add = ["worktree", "add", "-q", "-b", TIP, text(&worktree)];
            run(&repo, &add);
            Self {
                dir,
                repo,
                worktree,
                there,
                base,
            }
        }

        fn write(&self, name: &str, content: &str) {
            fs::write(self.worktree.join(name), content).expect("write");
        }

        fn tip(&self) -> String {
            run(&self.worktree, &["rev-parse", "HEAD"])
        }

        fn changes(&self, snapshot: &Snapshot) -> Result<Option<Changes>, NoChanges> {
            snapshot.changes(&self.worktree, &self.tip(), "S-1", now())
        }

        /// What there is to say about the worktree now.
        fn look(&self) -> Option<Changes> {
            let snapshot = Snapshot::new(&self.repo).expect("a repository");
            self.changes(&snapshot).expect("look")
        }

        /// The files of `commit` in the other clone, once it has got them.
        fn arrive(&self, snapshot: &Snapshot, commit: &str) -> BTreeMap<String, String> {
            let file = self.dir.path().join("bundle");
            let packed = snapshot.pack(commit, &self.base, &file).expect("pack");
            let sha256 = packed.sha256.expect("something new");
            let bundle = Bundle {
                file: &file,
                sha256: &sha256,
            };
            take_out(&self.there, Some(bundle), commit, Keep::AsObjects).expect("take out");
            let list = ["ls-tree", "-r", "-z", "--name-only", commit];
            let list = run(&self.there, &list);
            let content = |name: &str| run(&self.there, &["show", &format!("{commit}:{name}")]);
            let names = list.split_terminator('\0');
            names
                .map(|name| (name.to_string(), content(name)))
                .collect()
        }
    }

    fn text(path: &Path) -> &str {
        path.to_str().expect("UTF-8")
    }

    #[test]
    fn everything_that_is_not_committed_arrives_and_the_agent_notices_nothing() {
        let places = Places::new();
        commit(&places.worktree, "committed");
        places.write("changed", "changed");
        places.write("staged", "staged first");
        run(&places.worktree, &["add", "staged"]);
        places.write("staged", "then changed again");
        fs::remove_file(places.worktree.join("removed")).expect("remove");
        places.write("new", "new");
        places.write("run.sh", "#!/bin/sh\n");
        let run_sh = places.worktree.join("run.sh");
        fs::set_permissions(run_sh, fs::Permissions::from_mode(0o755)).expect("chmod");
        symlink("new", places.worktree.join("link")).expect("link");
        places.write("debug.log", "ignored");
        // Git writes this name in another way.
        let odd = "\u{8bf4}\u{660e} \"1\"\n.md";
        places.write(odd, "odd");
        // Every hook that Git could run for any of this.
        let ran = places.dir.path().join("ran");
        for hook in [
            "pre-commit",
            "prepare-commit-msg",
            "commit-msg",
            "post-commit",
            "post-index-change",
            "reference-transaction",
        ] {
            let note = format!("#!/bin/sh\necho {hook} >> '{}'\n", ran.display());
            write_fake(places.repo.join(".git/hooks").join(hook), &note);
        }
        let before = [&places.repo, &places.worktree].map(|dir| everything_in(dir));

        let snapshot = Snapshot::new(&places.repo).expect("a repository");
        let changes = places.changes(&snapshot).expect("look");
        let changes = changes.expect("something is not committed");
        let files = places.arrive(&snapshot, &changes.commit);
        drop(snapshot);

        let after = [&places.repo, &places.worktree].map(|dir| everything_in(dir));
        assert!(before == after, "something has changed");
        assert!(!ran.exists(), "{}", fs::read_to_string(&ran).expect("ran"));
        assert_eq!(changes.missing, None);
        assert!(!files.contains_key("debug.log") && !files.contains_key("removed"));
        for (name, content) in [
            ("changed", "changed"),
            ("staged", "then changed again"),
            ("new", "new"),
            ("link", "new"),
            (odd, "odd"),
        ] {
            assert_eq!(files[name], content, "{name}");
        }
        assert_eq!(files["kept"], "kept".repeat(100));
        assert_eq!(files["committed"], "committed".repeat(100));
        let mode = run(&places.there, &["ls-tree", &changes.commit, "run.sh"]);
        assert!(mode.starts_with("100755 "), "{mode}");

        // It is on top of what is committed, which came with it.
        let format = ["log", "-1", "--format=%P|%s|%an <%ae>|%cI", &changes.commit];
        let expected = format!(
            "{}|S-1: what was not committed at 2026-12-28T08:30:00Z|\
             herdr-scrum <herdr-scrum@localhost>|2026-12-28T08:30:00Z",
            places.tip()
        );
        assert_eq!(run(&places.there, &format).replace("+00:00", "Z"), expected);
    }

    #[test]
    fn if_everything_is_committed_there_is_nothing_to_say() {
        let places = Places::new();
        assert_eq!(places.look(), None);
        places.write("debug.log", "ignored");
        // The same content once more, so that Git has to read it.
        places.write("kept", &"kept".repeat(100));
        assert_eq!(places.look(), None);

        // It is only staged.
        places.write("new", "new");
        run(&places.worktree, &["add", "new"]);
        let staged = places.look().expect("staged");
        // The same files are recognized, however they got there.
        run(&places.worktree, &["reset", "-q"]);
        assert_eq!(places.look().expect("not staged"), staged);
        places.write("new", "newer");
        assert_ne!(places.look().expect("changed").tree, staged.tree);

        run(&places.worktree, &["add", "new"]);
        run(&places.worktree, &["commit", "-q", "-m", "new"]);
        assert_eq!(places.look(), None);
    }

    #[test]
    fn a_computer_without_a_name_for_commits_can_do_it_too() {
        let places = Places::new();
        for (key, value) in [
            ("user.name", ""),
            ("user.email", ""),
            ("user.useConfigOnly", "true"),
            ("commit.gpgSign", "true"),
            ("gpg.program", "/usr/bin/false"),
        ] {
            run(&places.repo, &["config", key, value]);
        }
        let nothing = ["commit", "-q", "--allow-empty", "--no-gpg-sign", "-m", "x"];
        let mut commit = command(&places.worktree, &nothing);
        // Any other Git that a test starts gets these.
        for who in ["AUTHOR", "COMMITTER"] {
            commit.env_remove(format!("GIT_{who}_NAME"));
            commit.env_remove(format!("GIT_{who}_EMAIL"));
        }
        let output = process::output(&mut commit);
        let refused = finished(&commit, output).expect_err("nobody commits");
        assert!(refused.to_string().contains("ident"), "{refused:#}");

        places.write("new", "new");
        assert!(places.look().is_some());
    }

    #[test]
    fn other_kinds_of_repositories_work_as_well() {
        let sha256 = Places::with_hash("sha256");
        sha256.write("new", "new");
        let snapshot = Snapshot::new(&sha256.repo).expect("a repository");
        let changes = sha256.changes(&snapshot).expect("look").expect("changes");
        assert_eq!(sha256.arrive(&snapshot, &changes.commit)["new"], "new");

        // A clone without the older commits.
        let mut shallow = Places::new();
        let path = shallow.dir.path().join("shallow");
        let from = format!("file://{}", shallow.repo.display());
        let clone = ["clone", "-q", "--depth", "1", &from, text(&path)];
        run(shallow.dir.path(), &clone);
        identify(&path);
        (shallow.repo, shallow.worktree) = (path.clone(), path);
        shallow.write("new", "new");
        let snapshot = Snapshot::new(&shallow.repo).expect("a repository");
        let changes = shallow.changes(&snapshot).expect("look").expect("changes");
        assert_eq!(shallow.arrive(&snapshot, &changes.commit)["new"], "new");
    }

    /// It would fill the disk and the connection, only to be too large in the end.
    #[test]
    fn what_is_far_too_large_is_not_even_read() {
        let places = Places::new();
        let video = File::create(places.worktree.join("video")).expect("create");
        // It takes no room on the disk.
        video.set_len(300 * 1024 * 1024).expect("a large file");
        let snapshot = Snapshot::new(&places.repo).expect("a repository");
        let why = places.changes(&snapshot).expect_err("too large");
        assert_eq!(
            why.to_string(),
            "300 MB of files are not committed; is there one that belongs into `.gitignore`?"
        );
    }

    #[test]
    fn a_file_that_cannot_be_read_does_not_keep_back_the_others() {
        let places = Places::new();
        places.write("new", "new");
        places.write("secret", "secret");
        let secret = places.worktree.join("secret");
        fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).expect("chmod");
        if fs::read(&secret).is_ok() {
            // The tests run as root.
            return;
        }
        let snapshot = Snapshot::new(&places.repo).expect("a repository");
        let changes = places.changes(&snapshot).expect("look").expect("changes");
        let missing = changes.missing.as_deref().expect("one is missing");
        assert!(missing.contains("secret"), "{missing}");
        let files = places.arrive(&snapshot, &changes.commit);
        assert!(files.contains_key("new") && !files.contains_key("secret"));
    }
}
