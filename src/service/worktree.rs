use std::ffi::OsStr;
use std::fs::{File, TryLockError};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

use anyhow::anyhow;

use super::dod::is_clean;
use super::file_lock::FileLock;
use super::finalize::{git, rev_parse, shell_quote};
use super::refusal::Refusal;
use crate::config::WorkspaceMode;
use crate::domain::{Board, Item, Message, Status};
use crate::process;

/// How long to wait for the worktrees that others create. Several may be before this one,
/// and in a large repository each takes a while.
pub(super) const CREATION_LIMIT: Duration = Duration::from_secs(600);

/// Keep everybody else, also other processes, from creating a worktree of the repository
/// until the lock is dropped, or removing one. [`Refusal::WorktreesBusy`] if somebody still
/// does after `limit`.
///
/// `git worktree add` looks into every worktree there is. It fails if another one is only
/// half created, and whoever is started at that moment has done nothing wrong.
///
/// `None` if there is nothing to lock. What keeps Git from saying where the repository is
/// also keeps Herdr from creating a worktree, and says it better.
pub(super) fn hold_worktrees(repo: &Path, limit: Duration) -> Result<Option<FileLock>, Refusal> {
    let Ok(output) = git(repo, &["rev-parse", "--git-common-dir"]) else {
        return Ok(None);
    };
    // Relative to the directory that Git ran in.
    let path = output.strip_suffix(b"\n").unwrap_or(&output);
    let Ok(directory) = File::open(repo.join(OsStr::from_bytes(path))) else {
        return Ok(None);
    };
    match FileLock::exclusive_within(directory, limit) {
        Ok(lock) => Ok(Some(lock)),
        Err(TryLockError::WouldBlock) => Err(Refusal::WorktreesBusy {
            repo: repo.display().to_string(),
        }),
        // Not every file system has locks.
        Err(TryLockError::Error(_)) => Ok(None),
    }
}

/// Best-effort warning when an item enters Review with uncommitted changes in
/// its worktree.
///
/// Only `worktree` mode has a per-item branch that the reviewer diff and the
/// finalizer merge can see; `shared` and `per-item` both work in the board's
/// checkout, so a dirty tree cannot be attributed to one item. Returns `None`
/// for other modes, other targets, or when the checkout is clean/unavailable.
///
/// This never blocks a move. It exists so a finalize gate cannot silently merge
/// a branch that is missing the implementation's uncommitted work.
pub fn uncommitted_review_warning(
    board: &Board,
    item: &Item,
    target: Status,
    mode: WorkspaceMode,
) -> Option<Message> {
    if mode != WorkspaceMode::Worktree || target != Status::Review {
        return None;
    }
    let repo = board.repo_root.as_deref().map(Path::new)?;
    if !repo.is_dir() {
        return None;
    }

    let branch = super::start::worktree_branch(board, item);
    let worktree = branch_worktree(repo, &branch)?;
    worktree.uncommitted(&item.key).ok()?
}

/// The linked worktree that a branch is checked out in.
pub(super) struct BranchWorktree(PathBuf);

pub(super) fn branch_worktree(repo: &Path, branch: &str) -> Option<BranchWorktree> {
    find_worktree_path(&worktree_listing(repo)?, branch).map(BranchWorktree)
}

impl BranchWorktree {
    pub fn path(&self) -> &Path {
        &self.0
    }

    /// What to tell whoever reports the item `key` while this holds more than commits. `None`
    /// if it does not.
    pub fn uncommitted(&self, key: &str) -> anyhow::Result<Option<Message>> {
        let Self(path) = self;
        Ok((!is_clean(path)?).then(|| super::warnings::uncommitted_review(key, path)))
    }
}

/// The linked worktree checkout of an item's branch, if one exists.
pub fn item_worktree_path(board: &Board, item: &Item) -> Option<PathBuf> {
    let repo = board.repo_root.as_deref().map(Path::new)?;
    let branch = super::start::worktree_branch(board, item);
    find_worktree_path(&worktree_listing(repo)?, &branch)
}

/// Where the branch of an item is checked out.
pub(super) enum BranchCheckout {
    Worktree(PathBuf),
    Main,
    /// Nowhere, but the branch exists. The command checks it out in a worktree again.
    Missing {
        reopen: String,
    },
    /// There is no such branch.
    NoBranch,
}

pub(super) fn branch_checkout(repo: &Path, branch: &str) -> BranchCheckout {
    let listing = worktree_listing(repo).unwrap_or_default();
    checkout_in(&listing, repo, branch, || local_branch_exists(repo, branch))
}

/// [`branch_checkout`] for whoever has the `listing` of the worktrees already, and says whether
/// the branch `exists`.
pub(super) fn checkout_in(
    listing: &str,
    repo: &Path,
    branch: &str,
    exists: impl FnOnce() -> bool,
) -> BranchCheckout {
    let listed = find_worktree_path(listing, branch);
    if let Some(path) = listed.clone().filter(|path| path.is_dir()) {
        return BranchCheckout::Worktree(path);
    }
    if main_checkout_branch(listing).as_deref() == Some(branch) {
        return BranchCheckout::Main;
    }
    if !exists() {
        return BranchCheckout::NoBranch;
    }
    BranchCheckout::Missing {
        reopen: reopen_command(repo, branch, listed.as_deref()),
    }
}

/// `deleted` is where Git still has the worktree on record, if somebody has only deleted the
/// directory. Herdr would create the new one in the same place, and Git refuses that.
fn reopen_command(repo: &Path, branch: &str, deleted: Option<&Path>) -> String {
    let quoted = |path: &Path| shell_quote(&path.to_string_lossy());
    let (repo, branch) = (quoted(repo), shell_quote(branch));
    match deleted {
        Some(path) => {
            let path = quoted(path);
            format!("git -C {repo} worktree add --force {path} {branch}")
        }
        None => format!("herdr worktree create --cwd {repo} --branch {branch} --no-focus"),
    }
}

/// The commit that the item's branch is at.
pub(super) fn branch_tip(board: &Board, item: &Item) -> Option<String> {
    let repo = board.repo_root.as_deref().map(Path::new)?;
    let branch = super::start::worktree_branch(board, item);
    rev_parse(repo, &format!("refs/heads/{branch}"))
}

/// The Base Branch of an item about to start on the worktree branch `branch`.
///
/// While that branch exists, a restart continues the work on it, so the base
/// recorded by the first start still holds. Otherwise the branch is cut anew,
/// from the `configured` base (see [`crate::config::Config::base_branch_for`]) or
/// else from the one the main checkout is on.
pub(super) fn base_branch_for_start(
    repo: &Path,
    item: &Item,
    branch: &str,
    configured: Option<&str>,
) -> anyhow::Result<String> {
    if let Some(recorded) = &item.base_branch
        && local_branch_exists(repo, branch)
    {
        if !local_branch_exists(repo, recorded) {
            return Err(Refusal::BaseBranchGone {
                key: item.key.clone(),
                base: recorded.clone(),
                branch: branch.to_string(),
            }
            .into());
        }
        return Ok(recorded.clone());
    }
    let base = configured_or_current_branch(repo, configured)?;
    if !local_branch_exists(repo, &base) {
        let repo = repo.display().to_string();
        return Err(Refusal::BaseBranchMissing { base, repo }.into());
    }
    Ok(base)
}

/// The commit that the worktree branch of an item about to start is cut from, if somebody
/// `wanted` one instead of the tip of the Base Branch.
///
/// Without a `branch` the agent would work on whatever is checked out. A branch that exists
/// is continued, so then it does not matter whether the repository has the commit.
pub(super) fn commit_for_start(
    repo: &Path,
    item: &Item,
    branch: Option<&str>,
    wanted: Option<&str>,
) -> anyhow::Result<Option<String>> {
    let Some(wanted) = wanted else {
        return Ok(None);
    };
    let key = &item.key;
    let branch = branch
        .ok_or_else(|| anyhow!("{key} has no worktree that could start from commit {wanted}"))?;
    let commit = rev_parse(repo, wanted);
    if commit.is_none() && !local_branch_exists(repo, branch) {
        let repo = repo.display();
        return Err(anyhow!(
            "{key} cannot start from commit {wanted}: {repo} does not have it"
        ));
    }
    Ok(commit)
}

/// The Base Branch of an item whose work already is on its worktree branch.
///
/// Items started by a version that did not record it get what a start would
/// use now.
pub(super) fn started_base_branch(
    repo: &Path,
    item: &Item,
    configured: Option<&str>,
) -> anyhow::Result<String> {
    started_base_branch_or(repo, item, configured, || current_branch(repo))
}

/// [`started_base_branch`] for whoever knows the `current` branch of the main checkout already.
pub(super) fn started_base_branch_or(
    repo: &Path,
    item: &Item,
    configured: Option<&str>,
    current: impl FnOnce() -> Option<String>,
) -> anyhow::Result<String> {
    match &item.base_branch {
        Some(recorded) => Ok(recorded.clone()),
        None => configured_branch_or(repo, configured, current),
    }
}

pub(super) fn configured_or_current_branch(
    repo: &Path,
    configured: Option<&str>,
) -> anyhow::Result<String> {
    configured_branch_or(repo, configured, || current_branch(repo))
}

fn configured_branch_or(
    repo: &Path,
    configured: Option<&str>,
    current: impl FnOnce() -> Option<String>,
) -> anyhow::Result<String> {
    if let Some(configured) = configured {
        return Ok(configured.to_string());
    }
    let no_branch = || Refusal::NoBaseBranch {
        repo: repo.display().to_string(),
    };
    Ok(current().ok_or_else(no_branch)?)
}

fn current_branch(repo: &Path) -> Option<String> {
    main_checkout_branch(&worktree_listing(repo)?)
}

pub(super) fn local_branch_exists(repo: &Path, branch: &str) -> bool {
    process::output(
        Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["rev-parse", "--verify", "--quiet"])
            .arg(format!("refs/heads/{branch}^{{commit}}")),
    )
    .is_ok_and(|output| output.status.success())
}

/// What `git worktree list` says, or `None` if Git failed.
pub(super) fn worktree_listing(repo: &Path) -> Option<String> {
    let list = || {
        let output = git(repo, &["worktree", "list", "--porcelain"]).ok()?;
        Some(String::from_utf8_lossy(&output).into_owned())
    };
    list().or_else(|| {
        // This also fails at a worktree that somebody is creating at the very moment,
        // see `hold_worktrees`. It is not worth waiting until that is done.
        thread::sleep(Duration::from_millis(50));
        list()
    })
}

/// Find the path of the linked worktree checked out on `branch`.
///
/// `git worktree list` always lists the main checkout first, so skip that block:
/// the item's branch belongs to a linked worktree, and a branch checked out in
/// the source checkout is not this item's workspace.
fn find_worktree_path(listing: &str, branch: &str) -> Option<PathBuf> {
    let expected = format!("refs/heads/{branch}");
    let mut current: Option<PathBuf> = None;
    let mut main_checkout = true;

    for line in listing.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            current = (!main_checkout).then(|| PathBuf::from(path.trim()));
        } else if let Some(name) = line.strip_prefix("branch ") {
            if current.is_some() && name.trim() == expected {
                return current;
            }
        } else if line.trim().is_empty() {
            // The first block is the main checkout; every later block is linked.
            main_checkout = false;
            current = None;
        }
    }
    None
}

/// The main checkout of the repository that `checkout`, a top directory, belongs to.
///
/// `None` in a submodule: there Git lists the directory with its history instead of
/// a checkout.
pub(super) fn main_checkout(checkout: &Path) -> Option<PathBuf> {
    let listing = worktree_listing(checkout)?;
    let listed: Vec<&Path> = listing
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .map(Path::new)
        .collect();
    let checkout = std::fs::canonicalize(checkout).ok()?;
    listed
        .iter()
        .any(|path| std::fs::canonicalize(path).is_ok_and(|path| path == checkout))
        .then(|| listed[0].to_path_buf())
}

/// The branch of the main checkout, which `git worktree list` puts first.
/// `None` when its HEAD is detached.
pub(super) fn main_checkout_branch(listing: &str) -> Option<String> {
    listing
        .lines()
        .take_while(|line| !line.trim().is_empty())
        .find_map(|line| line.strip_prefix("branch refs/heads/"))
        .map(|name| name.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_linked_worktree_and_skips_the_main_checkout() {
        let listing = "\
worktree /repo
HEAD 1111111
branch refs/heads/main

worktree /repo/.worktrees/s-12
HEAD 2222222
branch refs/heads/scrum/demo/s-12

";
        assert_eq!(
            find_worktree_path(listing, "scrum/demo/s-12"),
            Some(PathBuf::from("/repo/.worktrees/s-12"))
        );
        // The main checkout is never reported as an item worktree.
        assert_eq!(find_worktree_path(listing, "main"), None);
        assert_eq!(find_worktree_path(listing, "missing"), None);
    }

    #[test]
    fn ignores_non_matching_and_detached_entries() {
        let listing = "\
worktree /repo
HEAD 1111111
branch refs/heads/main

worktree /repo/.worktrees/other
HEAD 2222222
branch refs/heads/scrum/demo/other

worktree /repo/.worktrees/detached
HEAD 3333333
detached

";
        assert_eq!(find_worktree_path(listing, "scrum/demo/s-12"), None);
    }

    #[test]
    fn all_checkouts_of_a_repository_share_one_lock() {
        let dir = tempfile::tempdir().expect("tempdir");
        let [repo, other] = ["repo", "other"].map(|name| dir.path().join(name));
        for repo in [&repo, &other] {
            std::fs::create_dir(repo).expect("mkdir");
            git(repo, &["init", "-q"]);
            git(repo, &["config", "user.email", "test@example.com"]);
            git(repo, &["config", "user.name", "Test"]);
            git(repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
        }
        let worktree = dir.path().join("wt");
        let path = worktree.display().to_string();
        git(&repo, &["worktree", "add", "-q", "-b", "work", &path]);

        let hold = |repo: &Path| hold_worktrees(repo, Duration::ZERO);
        let held = hold(&repo).expect("free").expect("a lock");
        for checkout in [&repo, &worktree] {
            let busy = Refusal::WorktreesBusy {
                repo: checkout.display().to_string(),
            };
            assert_eq!(hold(checkout).expect_err("taken"), busy);
        }
        assert!(hold(&other).expect("free").is_some(), "another repository");
        drop(held);
        assert!(hold(&worktree).expect("free").is_some());

        assert!(hold(dir.path()).expect("no repository").is_none());
    }

    #[test]
    fn finds_and_checks_a_linked_worktree() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).expect("mkdir");
        git(&repo, &["init", "-q"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        git(&repo, &["config", "user.name", "Test"]);
        std::fs::write(repo.join("tracked.txt"), "one\n").expect("write");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "init"]);

        let worktree = dir.path().join("wt");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "scrum/demo/s-12",
                worktree.to_str().expect("utf8"),
            ],
        );
        let state = branch_worktree(&repo, "scrum/demo/s-12").expect("a worktree");
        assert_eq!(state.uncommitted("S-12").expect("status"), None);
        assert_eq!(
            std::fs::canonicalize(&state.0).expect("canonical state"),
            std::fs::canonicalize(&worktree).expect("canonical worktree")
        );

        std::fs::write(worktree.join("untracked.txt"), "two\n").expect("write");
        let warning = state
            .uncommitted("S-12")
            .expect("status")
            .expect("a warning");
        let warning = warning.to_string();
        assert!(warning.starts_with("S-12 worktree has uncommitted changes ("));
        assert!(
            branch_worktree(&repo, "main").is_none(),
            "the main checkout"
        );
    }

    #[test]
    fn a_submodule_has_no_main_checkout_elsewhere() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dir = std::fs::canonicalize(dir.path()).expect("canonical");
        let [library, app] = ["library", "app"].map(|name| dir.join(name));
        for repo in [&library, &app] {
            std::fs::create_dir(repo).expect("mkdir");
            git(repo, &["init", "-q"]);
            git(repo, &["config", "user.email", "test@example.com"]);
            git(repo, &["config", "user.name", "Test"]);
            git(repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
        }
        let url = library.to_str().expect("utf8");
        let add = ["submodule", "--quiet", "add", url, "library"];
        git(
            &app,
            &[&["-c", "protocol.file.allow=always"], &add[..]].concat(),
        );

        assert_eq!(main_checkout(&app.join("library")), None);
        assert_eq!(main_checkout(&app), Some(app));
    }

    #[test]
    fn the_current_branch_is_that_of_the_main_checkout() {
        let listing = "\
worktree /repo
HEAD 1111111
branch refs/heads/feat/login

worktree /repo/.worktrees/s-12
HEAD 2222222
branch refs/heads/scrum/demo/s-12

";
        assert_eq!(main_checkout_branch(listing).as_deref(), Some("feat/login"));
        let detached = listing.replacen("branch refs/heads/feat/login", "detached", 1);
        assert_eq!(main_checkout_branch(&detached), None);
    }

    #[test]
    fn a_recorded_base_holds_for_as_long_as_the_items_branch_exists() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path();
        git(repo, &["init", "-q", "-b", "main"]);
        git(repo, &["config", "user.email", "test@example.com"]);
        git(repo, &["config", "user.name", "Test"]);
        git(repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
        git(repo, &["branch", "develop"]);
        git(repo, &["branch", "scrum/demo/s-1"]);
        let mut store = crate::store::Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", Some(repo))
            .expect("board");
        let new = crate::domain::NewItem {
            kind: crate::domain::ItemKind::Task,
            title: "task".to_string(),
            description: None,
            acceptance: None,
            priority: 3,
            points: None,
            difficulty: None,
            labels: Vec::new(),
            external_ref: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            goal_item: false,
            machine: None,
        };
        let mut item = store.create_item(board.id, &new, None).expect("item");
        let start = |item: &Item| {
            base_branch_for_start(repo, item, "scrum/demo/s-1", Some("develop"))
                .map_err(|error| error.to_string())
        };

        // Started by a version that recorded nothing.
        assert_eq!(start(&item).as_deref(), Ok("develop"));
        let started = |configured| started_base_branch(repo, &item, configured).expect("base");
        assert_eq!(started(Some("develop")), "develop");
        assert_eq!(started(None), "main");

        item.base_branch = Some("old".to_string());
        let error = start(&item).expect_err("the base is gone");
        assert!(error.contains("started from old"), "{error}");

        git(repo, &["branch", "old"]);
        assert_eq!(start(&item).as_deref(), Ok("old"));

        git(repo, &["branch", "-q", "-D", "scrum/demo/s-1"]);
        assert_eq!(start(&item).as_deref(), Ok("develop"));
    }

    fn git(repo: &Path, args: &[&str]) {
        let status =
            process::status(Command::new("git").arg("-C").arg(repo).args(args)).expect("run git");
        assert!(status.success(), "git {args:?} failed");
    }
}
