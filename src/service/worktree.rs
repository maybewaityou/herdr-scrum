//! The branch of an item and the worktree that it is checked out in, and which Base Branch the item
//! starts from.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{File, TryLockError};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

use anyhow::{Context, anyhow};

use super::badges::item_workspace_mode;
use super::dod::is_clean;
use super::file_lock::FileLock;
use super::finalize::{branch_is_merged, git, local_branch, rev_parse, same_path, shell_quote};
use super::refusal::Refusal;
use crate::config::{Config, WorkspaceMode, herdr_worktrees};
use crate::domain::{Board, Item, Message, Status};
use crate::process;
use crate::store::{Store, StoreError};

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

/// Whether the item's branch exists and holds commits that its Base Branch lacks. The work is
/// still on the branch, so it is not in the main checkout, even when the board's
/// `workspace_mode` has changed since the item was started.
pub(super) fn branch_has_unmerged_commits(
    board: &Board,
    item: &Item,
    configured_base: Option<&str>,
) -> bool {
    let Some(repo) = board.repo_root.as_deref().map(Path::new) else {
        return false;
    };
    if !repo.is_dir() {
        return false;
    }
    let branch = super::start::worktree_branch(board, item);
    if !local_branch_exists(repo, &branch) {
        return false;
    }
    let Ok(base) = started_base_branch(repo, item, &branch, configured_base) else {
        // Without a Base Branch nobody can tell that the commits are merged; keep them in view.
        return true;
    };
    if base == branch {
        return true;
    }
    let head = format!("refs/heads/{branch}");
    // Git resolves the Base Branch by whatever name it has: a local branch, a remote-tracking
    // branch or a tag. If it cannot, the work counts as not merged, so nothing is deleted.
    match branch_is_merged(repo, &head, &base) {
        Ok(merged) => !merged,
        Err(_) => true,
    }
}

/// The workspace mode that leads to the work already done on `item`, which is
/// not always the `configured` one of the board: that may have changed since.
pub(super) fn mode_of_the_work(
    store: &Store,
    board: &Board,
    item: &Item,
    configured: WorkspaceMode,
    configured_base: Option<&str>,
) -> WorkspaceMode {
    if item_worktree_path(board, item).is_some()
        || branch_has_unmerged_commits(board, item, configured_base)
    {
        return WorkspaceMode::Worktree;
    }
    item_workspace_mode(store, item, configured.for_item(item))
}

/// [`mode_of_the_work`] with the workspace mode and Base Branch of `board` that `config` names.
pub(crate) fn mode_of_the_work_in(
    store: &Store,
    board: &Board,
    config: &Config,
    item: &Item,
) -> WorkspaceMode {
    let base = config.base_branch_for(&board.slug);
    mode_of_the_work(
        store,
        board,
        item,
        config.workspace_mode_for(&board.slug),
        base.as_deref(),
    )
}

/// The workspace mode that each of `items` has when its work is not on its branch: the
/// configured one, or the shared workspace that its link says; see [`item_workspace_mode`].
/// This is the last resort of [`super::tips::Tips::mode_of_the_work`].
pub(crate) fn modes_without_the_branch(
    store: &Store,
    board: &Board,
    config: &Config,
    items: &[Item],
) -> HashMap<i64, WorkspaceMode> {
    items
        .iter()
        .map(|item| {
            let configured = config.workspace_mode_of(board, item);
            let mode = item_workspace_mode(store, item, configured);
            (item.id, mode)
        })
        .collect()
}

/// Where the branch of an item is checked out, or what stands in the way.
pub(super) enum BranchCheckout {
    Worktree(PathBuf),
    Main,
    /// Git still has the worktree of the branch on record at `path`, but its directory was
    /// deleted. `locked` holds the lock's reason, if Git keeps it locked; an empty reason
    /// means that it is locked without one.
    Deleted {
        path: PathBuf,
        locked: Option<String>,
    },
    /// The worktree that the board has created exists, but another branch or a detached HEAD is
    /// checked out in it. Nothing was changed; `switch` brings the branch back there.
    Elsewhere {
        switch: String,
    },
    /// Nowhere, but the branch exists. The command checks it out in a worktree again.
    Missing {
        reopen: String,
    },
    /// There is no such branch.
    NoBranch,
}

/// Where the branch of the item with the worktree `own` is. If several checkouts have it, that
/// worktree counts.
pub(super) fn branch_checkout(repo: &Path, own: &OwnWorktree) -> BranchCheckout {
    let listing = worktree_listing(repo).unwrap_or_default();
    let exists = || local_branch_exists(repo, &own.branch);
    checkout_in(&listing, repo, &own.branch, Some(own), exists)
}

/// [`branch_checkout`] for whoever has the `listing` of the worktrees already, and says whether
/// the branch `exists`. Without `own`, one that is not on the branch is not found.
pub(super) fn checkout_in(
    listing: &str,
    repo: &Path,
    branch: &str,
    own: Option<&OwnWorktree>,
    exists: impl FnOnce() -> bool,
) -> BranchCheckout {
    let records = worktree_records(listing);
    let on_branch = || {
        let linked = records.iter().skip(1);
        linked.filter(|record| record.branch.as_deref() == Some(branch))
    };
    let is_own = |record: &&WorktreeRecord| own.is_some_and(|own| own.is_at(&record.path));
    if let Some(record) = on_branch().find(is_own).or_else(|| on_branch().next()) {
        if record.path.is_dir() {
            return BranchCheckout::Worktree(record.path.clone());
        }
        return BranchCheckout::Deleted {
            path: record.path.clone(),
            locked: record.locked.clone(),
        };
    }
    if records.first().and_then(|record| record.branch.as_deref()) == Some(branch) {
        return BranchCheckout::Main;
    }
    if !exists() {
        return BranchCheckout::NoBranch;
    }
    if let Some(switch) = own.and_then(|own| own.switch_back_in(&records)) {
        return BranchCheckout::Elsewhere { switch };
    }
    BranchCheckout::Missing {
        reopen: match own {
            // Herdr may create worktrees somewhere else by now than where the board recorded
            // this one, so the worktree of the board goes back to the place on record.
            Some(own) if own.recorded => own.restore(repo),
            _ => reopen_command(repo, branch),
        },
    }
}

/// The worktree that the board has created for an item, or would create. Every other checkout of
/// the branch belongs to somebody else: no agent changes anything in there, nothing is merged there,
/// and it is never removed.
pub(super) struct OwnWorktree {
    branch: String,
    /// Where it is, or where Herdr creates it.
    place: PathBuf,
    /// Whether `place` is where the board has created it, not where Herdr creates it now.
    recorded: bool,
    /// Whether that it was created there is on record, or at least that the board has started the
    /// item. Otherwise somebody else has made what is there.
    is_known: bool,
}

impl OwnWorktree {
    pub fn of(store: &Store, repo: &Path, item: &Item, branch: &str) -> Result<Self, StoreError> {
        let recorded = store.recorded_worktree(item.id)?;
        let is_recorded = recorded.is_some();
        // Older versions have only recorded these. A start that failed has the Base Branch, and an
        // item that came from its Main Machine has the branch.
        let is_known = is_recorded
            || item.base_branch.is_some()
            || item.branch.is_some()
            || store.was_started(item.id)?;
        Ok(Self {
            branch: branch.to_string(),
            place: recorded.unwrap_or_else(|| herdr_worktree(repo, branch)),
            recorded: is_recorded,
            is_known,
        })
    }

    pub fn is_at(&self, path: &Path) -> bool {
        self.is_known && same_path(&self.place, path)
    }

    /// Where the board has recorded the worktree, if it did. `None` in an item whose worktree
    /// only has the place where Herdr creates it now.
    pub fn recorded_place(&self) -> Option<&Path> {
        self.recorded.then_some(self.place.as_path())
    }

    /// Whether the board has started the item, as far as anybody knows.
    pub fn is_known(&self) -> bool {
        self.is_known
    }

    /// Refuse, without changing anything, when only a human may change the place where the item
    /// `key` is to be worked on: its worktree is on another branch or a detached HEAD, or is locked
    /// and its directory gone, or its branch is in a checkout of somebody else.
    pub fn guard(&self, repo: &Path, key: &str) -> Result<(), Refusal> {
        match branch_checkout(repo, self) {
            BranchCheckout::Elsewhere { switch } => Err(Refusal::WorktreeElsewhere {
                key: key.to_string(),
                switch,
            }),
            BranchCheckout::Deleted {
                path,
                locked: Some(reason),
            } => Err(Refusal::locked(repo, key, &path, reason)),
            BranchCheckout::Worktree(path) | BranchCheckout::Deleted { path, .. }
                if !self.is_at(&path) =>
            {
                Err(self.in_checkout_of_others(repo, key, &path))
            }
            _ => Ok(()),
        }
    }

    /// The same for a Reviewer, who only looks at the work. An item that the board has not started
    /// is reviewed where its human works on it, like its checks run there.
    pub fn guard_review(&self, repo: &Path, key: &str) -> Result<(), Refusal> {
        match self.guard(repo, key) {
            Err(Refusal::InCheckoutOfOthers { .. }) if !self.is_known => Ok(()),
            guarded => guarded,
        }
    }

    /// The refusal to work in the checkout of somebody else at `path`, which has the branch. Its
    /// directory may be gone.
    pub fn in_checkout_of_others(&self, repo: &Path, key: &str, path: &Path) -> Refusal {
        let free = match self.held_by_others(repo, None) {
            Some((_, free)) => free,
            None => self.restore_instead_of(repo, path),
        };
        Refusal::InCheckoutOfOthers {
            key: key.to_string(),
            branch: self.branch.clone(),
            place: path.display().to_string(),
            free,
        }
    }

    /// The first checkout of somebody else that has the branch, which may be the main one, and the
    /// command that gets it from there into the worktree of the board. `None` if nobody has it, or
    /// if it is in that worktree as well.
    ///
    /// Whoever had it keeps all files, also changed ones: a linked worktree stays at its commit
    /// without a branch, and the main checkout goes to `base` if it can. Nothing is brought back of
    /// an item that the board has not started yet; its start creates the worktree, and a checkout
    /// that is in the place of that moves away.
    pub fn held_by_others(&self, repo: &Path, base: Option<&str>) -> Option<(PathBuf, String)> {
        let records = worktree_records(&worktree_listing(repo)?);
        let is_on =
            |record: &WorktreeRecord, branch: &str| record.branch.as_deref() == Some(branch);
        let holders = || {
            let all = records.iter().enumerate();
            all.filter(|(_, record)| is_on(record, &self.branch) && record.path.is_dir())
        };
        let (_, first) = holders().next()?;
        if holders().any(|(_, record)| self.is_at(&record.path)) {
            return None;
        }
        let free_base = base.filter(|base| {
            local_branch_exists(repo, base) && !records.iter().any(|record| is_on(record, base))
        });
        let mut steps: Vec<String> = holders()
            .map(|(index, record)| {
                let path = shell_quote(&record.path.to_string_lossy());
                let to = match free_base.filter(|_| index == 0) {
                    Some(base) => shell_quote(base),
                    None => "--detach".to_string(),
                };
                format!("git -C {path} switch {to}")
            })
            .collect();
        if self.is_known {
            steps.push(self.restore_from(repo, &records));
        } else if let Some((_, record)) = holders().find(|(_, it)| same_path(&it.path, &self.place))
        {
            steps.push(move_away_command(repo, &record.path));
        }
        Some((first.path.clone(), steps.join(" && ")))
    }

    /// The command that brings the worktree back while no checkout has the branch.
    pub fn restore(&self, repo: &Path) -> String {
        let listing = worktree_listing(repo).unwrap_or_default();
        self.restore_from(repo, &worktree_records(&listing))
    }

    fn restore_from(&self, repo: &Path, records: &[WorktreeRecord]) -> String {
        let back = self.switch_back_in(records);
        // Herdr may have been told since to create them somewhere else.
        back.unwrap_or_else(|| recreate_command(repo, &self.place, &self.branch))
    }

    /// The command that switches the worktree back to the branch. `None` if it is gone.
    pub fn switch_back(&self, repo: &Path) -> Option<String> {
        self.switch_back_in(&worktree_records(&worktree_listing(repo)?))
    }

    fn switch_back_in(&self, records: &[WorktreeRecord]) -> Option<String> {
        let mut linked = records.iter().skip(1);
        let left = linked.find(|record| record.path.is_dir() && self.is_at(&record.path))?;
        let is_detached = left.branch.is_none();
        Some(switch_command(&left.path, &self.branch, is_detached))
    }

    /// The same if Git still has the branch on record for the checkout of somebody else at `gone`,
    /// whose directory was deleted.
    pub fn restore_instead_of(&self, repo: &Path, gone: &Path) -> String {
        let [at, path] = [repo, gone].map(|path| shell_quote(&path.to_string_lossy()));
        let remove = format!("git -C {at} worktree remove --force {path}");
        if !self.is_known {
            return remove;
        }
        format!("{remove} && {}", self.restore(repo))
    }

    /// The command with which a human merges the branch into `base`, in whatever checkout has that.
    pub fn merge_by_hand(&self, repo: &Path, base: &str) -> String {
        let records = worktree_records(&worktree_listing(repo).unwrap_or_default());
        let mut on_base = records
            .iter()
            .filter(|record| record.branch.as_deref() == Some(base) && record.path.is_dir());
        let (path, switch) = match on_base.next() {
            Some(record) => (record.path.as_path(), None),
            None => (repo, Some(base)),
        };
        let git = format!("git -C {}", shell_quote(&path.to_string_lossy()));
        let switch = switch.map(|base| format!("{git} switch {} && ", shell_quote(base)));
        let switch = switch.unwrap_or_default();
        format!(
            "{switch}{git} merge --no-edit {}",
            shell_quote(&self.branch)
        )
    }
}

/// One record of `git worktree list --porcelain`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WorktreeRecord {
    path: PathBuf,
    branch: Option<String>,
    /// `None` if it is not locked, `Some(reason)` if it is; the reason may be empty.
    locked: Option<String>,
}

fn worktree_records(listing: &str) -> Vec<WorktreeRecord> {
    let mut records = Vec::new();
    let mut current: Option<WorktreeRecord> = None;
    for line in listing.lines() {
        if line.trim().is_empty() {
            if let Some(record) = current.take() {
                records.push(record);
            }
            continue;
        }
        if let Some(path) = line.strip_prefix("worktree ") {
            if let Some(record) = current.take() {
                records.push(record);
            }
            current = Some(WorktreeRecord {
                path: PathBuf::from(path.trim()),
                branch: None,
                locked: None,
            });
            continue;
        }
        let Some(record) = current.as_mut() else {
            continue;
        };
        if let Some(name) = line.strip_prefix("branch ") {
            let name = name.trim();
            record.branch = Some(name.strip_prefix("refs/heads/").unwrap_or(name).to_string());
        } else if line == "detached" {
            record.branch = None;
        } else if line == "locked" {
            record.locked = Some(String::new());
        } else if let Some(reason) = line.strip_prefix("locked ") {
            record.locked = Some(reason.trim().to_string());
        }
    }
    if let Some(record) = current.take() {
        records.push(record);
    }
    records
}

/// Where Herdr creates the worktree of `branch` if nobody says where: in a directory for all
/// worktrees of the repository.
fn herdr_worktree(repo: &Path, branch: &str) -> PathBuf {
    let directory = git(repo, &["rev-parse", "--git-common-dir"]).ok();
    // Relative to the directory that Git ran in.
    let directory = directory.map(|output| {
        let path = output.strip_suffix(b"\n").unwrap_or(&output);
        repo.join(OsStr::from_bytes(path))
    });
    let named = match &directory {
        // That of a submodule is somewhere else, and has a name of its own.
        Some(path) if path.file_name() != Some(OsStr::new(".git")) => path,
        Some(path) => path.parent().unwrap_or(repo),
        None => repo,
    };
    let name = named.file_name().unwrap_or(OsStr::new("repo"));
    let all = herdr_worktrees().join(name);
    // Git names a worktree without symbolic links, also one whose directory is gone.
    let all = all.canonicalize().unwrap_or(all);
    all.join(branch_worktree_name(branch))
}

/// How Herdr names the directory of a worktree: the branch in lower case, with a `-` for whatever
/// is between its letters and digits.
fn branch_worktree_name(branch: &str) -> String {
    let words = branch.split(|c: char| !c.is_ascii_alphanumeric());
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    words.join("-").to_ascii_lowercase()
}

/// The command that gives the worktree at `path` another directory next to it, with all its files.
fn move_away_command(repo: &Path, path: &Path) -> String {
    let mut to = path.as_os_str().to_os_string();
    to.push("-mine");
    while Path::new(&to).exists() {
        to.push("-mine");
    }
    let [repo, from, to] =
        [repo.as_os_str(), path.as_os_str(), &to].map(|path| shell_quote(&path.to_string_lossy()));
    format!("git -C {repo} worktree move {from} {to}")
}

/// The command that switches the worktree at `path` back to `branch`.
///
/// `item finalize finish` merges on a detached HEAD. If it was killed right then, Git only switches
/// once that merge is called off. On a branch, a merge is somebody's own, and up to them.
pub(super) fn switch_command(path: &Path, branch: &str, is_detached: bool) -> String {
    let git = format!("git -C {}", shell_quote(&path.to_string_lossy()));
    let switch = format!("{git} switch {}", shell_quote(branch));
    if is_detached && rev_parse(path, "MERGE_HEAD").is_some() {
        return format!("{git} merge --abort && {switch}");
    }
    switch
}

/// The command that creates the worktree of `branch` again at `path`, where Git still has it on
/// record: see [`recreate_deleted_worktree`].
pub(super) fn recreate_command(repo: &Path, path: &Path, branch: &str) -> String {
    let [repo, path] = [repo, path].map(|path| shell_quote(&path.to_string_lossy()));
    let branch = shell_quote(branch);
    format!("git -C {repo} worktree add --force -- {path} {branch}")
}

/// The command that takes the lock off the worktree at `path`.
pub(super) fn unlock_command(repo: &Path, path: &Path) -> String {
    let (repo, path) = (repo.to_string_lossy(), path.to_string_lossy());
    format!(
        "git -C {} worktree unlock {}",
        shell_quote(&repo),
        shell_quote(&path)
    )
}

/// Create the worktree of `branch` again at `path` when the branch exists but no worktree
/// checks it out any more. The board recorded `path` for it, where the worktree belongs, even
/// if Herdr creates worktrees somewhere else by now.
pub(super) fn restore_missing_worktree(
    repo: &Path,
    branch: &str,
    path: &Path,
) -> anyhow::Result<()> {
    let path_text = path.to_string_lossy().into_owned();
    git(
        repo,
        &[
            "worktree",
            "add",
            "--force",
            "--",
            path_text.as_str(),
            branch,
        ],
    )
    .with_context(|| format!("restore the worktree of {branch} at {path_text}"))?;
    Ok(())
}

/// Create the worktree of `branch` again at `path`, where Git still has it on record and
/// its directory was deleted.
///
/// `git worktree add --force` clears only this worktree's registration, not those of
/// others, and Git still refuses a locked one. Returns what the human has to know: what
/// was not committed in it is gone with the directory.
pub(super) fn recreate_deleted_worktree(
    repo: &Path,
    branch: &str,
    path: &Path,
    key: &str,
    locked: Option<String>,
) -> anyhow::Result<Message> {
    if let Some(reason) = locked {
        return Err(Refusal::locked(repo, key, path, reason).into());
    }
    let path_text = path.to_string_lossy().into_owned();
    git(
        repo,
        &[
            "worktree",
            "add",
            "--force",
            "--",
            path_text.as_str(),
            branch,
        ],
    )
    .with_context(|| format!("recreate the worktree of {key} at {path_text}"))?;
    Ok(super::warnings::worktree_recreated(key, path))
}

/// See [`OwnWorktree::guard`].
pub(super) fn guard_worktree_place(
    store: &Store,
    repo: &Path,
    item: &Item,
    branch: &str,
) -> anyhow::Result<()> {
    Ok(OwnWorktree::of(store, repo, item, branch)?.guard(repo, &item.key)?)
}

/// The command that opens the worktree of `branch` again with Herdr, when the board has no place
/// of its own on record for it. Herdr creates the worktree in a directory that is named after
/// the branch; Git refuses to do that in a place that exists already.
fn reopen_command(repo: &Path, branch: &str) -> String {
    let (repo, branch) = (shell_quote(&repo.to_string_lossy()), shell_quote(branch));
    format!("herdr worktree create --cwd {repo} --branch {branch} --no-focus")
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
/// else from the one the main checkout is on. [`Refusal::OwnBaseBranch`] if that is `branch`.
/// Git must resolve the base: a local branch, a remote-tracking branch or a tag.
pub(super) fn base_branch_for_start(
    repo: &Path,
    item: &Item,
    branch: &str,
    configured: Option<&str>,
) -> anyhow::Result<String> {
    if let Some(recorded) = recorded_base_in_use(repo, item, branch) {
        if rev_parse(repo, recorded).is_none() {
            return Err(Refusal::BaseBranchGone {
                key: item.key.clone(),
                base: recorded.to_string(),
                branch: branch.to_string(),
            }
            .into());
        }
        return Ok(recorded.to_string());
    }
    let base = other_base_branch(repo, item, branch, configured, || current_branch(repo))?;
    if rev_parse(repo, &base).is_none() {
        let repo = repo.display().to_string();
        return Err(Refusal::BaseBranchMissing { base, repo }.into());
    }
    Ok(base)
}

/// The Base Branch recorded on `item`, while its branch `branch` still exists.
pub(super) fn recorded_base_in_use<'a>(
    repo: &Path,
    item: &'a Item,
    branch: &str,
) -> Option<&'a str> {
    recorded_base_branch(item, branch).filter(|_| local_branch_exists(repo, branch))
}

/// A local branch that the settings or the main checkout of `repo` name, other than `branch`.
pub(super) fn local_branch_to_follow(
    repo: &Path,
    configured: Option<&str>,
    branch: &str,
) -> Option<String> {
    let current = current_branch(repo);
    let names = configured.map(str::to_string).into_iter().chain(current);
    names
        .filter_map(|name| local_branch(repo, &name))
        .find(|local| local != branch)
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

/// The Base Branch of an item whose work already is on its worktree branch `branch`.
///
/// Items started by a version that did not record it get what a start would
/// use now.
pub(super) fn started_base_branch(
    repo: &Path,
    item: &Item,
    branch: &str,
    configured: Option<&str>,
) -> anyhow::Result<String> {
    started_base_branch_or(repo, item, branch, configured, || current_branch(repo))
}

/// [`started_base_branch`] for whoever knows the `current` branch of the main checkout already.
pub(super) fn started_base_branch_or(
    repo: &Path,
    item: &Item,
    branch: &str,
    configured: Option<&str>,
    current: impl FnOnce() -> Option<String>,
) -> anyhow::Result<String> {
    match recorded_base_branch(item, branch) {
        Some(recorded) => Ok(recorded.to_string()),
        None => other_base_branch(repo, item, branch, configured, current),
    }
}

/// The Base Branch on record. Older versions took down the `branch` of the item itself if the
/// main checkout was on it, which says nothing about where its work goes.
fn recorded_base_branch<'a>(item: &'a Item, branch: &str) -> Option<&'a str> {
    let recorded = item.base_branch.as_deref();
    recorded.filter(|recorded| *recorded != branch)
}

/// The Base Branch of an item that has none on record. It cannot be the `branch` of the item: that
/// has all commits of itself, and so the item would count as merged.
fn other_base_branch(
    repo: &Path,
    item: &Item,
    branch: &str,
    configured: Option<&str>,
    current: impl FnOnce() -> Option<String>,
) -> anyhow::Result<String> {
    let base = configured_branch_or(repo, configured, current)?;
    if base == branch {
        return Err(Refusal::OwnBaseBranch {
            key: item.key.clone(),
            branch: branch.to_string(),
            repo: repo.display().to_string(),
        }
        .into());
    }
    Ok(base)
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
            .args(["show-ref", "--verify", "--quiet"])
            .arg(format!("refs/heads/{branch}")),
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
pub(super) fn find_worktree_path(listing: &str, branch: &str) -> Option<PathBuf> {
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

    use crate::service::bundle::tests::identify;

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
            identify(repo);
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
        identify(&repo);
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
            identify(repo);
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
    fn a_revision_is_not_a_local_branch() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path();
        git(repo, &["init", "-q", "-b", "main"]);
        identify(repo);
        git(repo, &["commit", "-q", "--allow-empty", "-m", "one"]);
        git(repo, &["commit", "-q", "--allow-empty", "-m", "two"]);
        assert!(local_branch_exists(repo, "main"));
        for base in ["main~1", "main^{commit}"] {
            assert!(!local_branch_exists(repo, base), "{base}");
        }
    }

    /// The Base Branch is whatever Git resolves by that name: a local branch, a remote-tracking
    /// branch or a tag. Only a name that Git cannot resolve counts as not merged.
    #[test]
    fn the_base_branch_is_whatever_git_resolves() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonical");
        let repo = root.join("repo");
        repository(&repo);
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", Some(&repo))
            .expect("board");
        let new = crate::service::moves::tests::new_item("work");
        let item = store.create_item(board.id, &new, None).expect("item");
        let branch = crate::service::start::worktree_branch(&board, &item);
        let checkout = root.join("wt");
        git(
            &repo,
            &["worktree", "add", "-q", "-b", &branch, path(&checkout)],
        );
        std::fs::write(checkout.join("work.txt"), "work\n").expect("write");
        git(&checkout, &["add", "."]);
        git(&checkout, &["commit", "-q", "-m", "work"]);
        let work = rev_parse(&repo, &format!("refs/heads/{branch}")).expect("work commit");
        git(&repo, &["worktree", "remove", path(&checkout)]);

        git(&repo, &["branch", "release"]);
        git(&repo, &["update-ref", "refs/remotes/origin/main", "main"]);
        git(&repo, &["tag", "v1", "main"]);
        let with_base = |base: &str| Item {
            base_branch: Some(base.to_string()),
            ..item.clone()
        };
        for base in ["main", "release", "origin/main", "v1"] {
            assert!(
                branch_has_unmerged_commits(&board, &with_base(base), None),
                "{base} lacks the work"
            );
            assert_eq!(
                mode_of_the_work(
                    &store,
                    &board,
                    &with_base(base),
                    WorkspaceMode::Shared,
                    None
                ),
                WorkspaceMode::Worktree,
                "{base}"
            );
        }
        assert!(
            branch_has_unmerged_commits(&board, &with_base("no-such-base"), None),
            "a name Git cannot resolve counts as not merged"
        );
        assert_eq!(
            mode_of_the_work(
                &store,
                &board,
                &with_base("no-such-base"),
                WorkspaceMode::Shared,
                None
            ),
            WorkspaceMode::Worktree
        );

        // Once each of them has the work, Git sees it as merged.
        git(&repo, &["branch", "-f", "release", &work]);
        git(&repo, &["update-ref", "refs/remotes/origin/main", &work]);
        git(&repo, &["tag", "-f", "v1", &work]);
        git(&repo, &["update-ref", "refs/heads/main", &work]);
        for base in ["main", "release", "origin/main", "v1"] {
            assert!(
                !branch_has_unmerged_commits(&board, &with_base(base), None),
                "{base} has the work"
            );
            assert_eq!(
                mode_of_the_work(
                    &store,
                    &board,
                    &with_base(base),
                    WorkspaceMode::Shared,
                    None
                ),
                WorkspaceMode::Shared,
                "{base}"
            );
        }
    }

    #[test]
    fn a_recorded_base_holds_for_as_long_as_the_items_branch_exists() {
        const BRANCH: &str = "scrum/demo/s-1";
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path();
        git(repo, &["init", "-q", "-b", "main"]);
        identify(repo);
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
            base_branch_for_start(repo, item, BRANCH, Some("develop"))
                .map_err(|error| error.to_string())
        };

        // Started by a version that recorded nothing.
        assert_eq!(start(&item).as_deref(), Ok("develop"));
        let started = |item: &Item, configured| {
            started_base_branch(repo, item, BRANCH, configured).map_err(|error| error.to_string())
        };
        assert_eq!(started(&item, Some("develop")).as_deref(), Ok("develop"));
        assert_eq!(started(&item, None).as_deref(), Ok("main"));

        // The branch of the item itself is never the one that it is merged into.
        git(repo, &["switch", "-q", BRANCH]);
        let recorded = Item {
            base_branch: Some(BRANCH.to_string()),
            ..item.clone()
        };
        for item in [&item, &recorded] {
            assert_eq!(started(item, Some("develop")).as_deref(), Ok("develop"));
            for configured in [None, Some(BRANCH)] {
                let error = started(item, configured).expect_err("its own branch");
                assert!(error.contains("is its own branch"), "{error}");
                let error = base_branch_for_start(repo, item, BRANCH, configured);
                let error = error.expect_err("its own branch").to_string();
                assert!(error.contains("is its own branch"), "{error}");
            }
        }
        git(repo, &["switch", "-q", "main"]);

        item.base_branch = Some("old".to_string());
        let error = start(&item).expect_err("the base is gone");
        assert!(error.contains("started from old"), "{error}");

        git(repo, &["branch", "old"]);
        assert_eq!(start(&item).as_deref(), Ok("old"));

        git(repo, &["branch", "-q", "-D", "scrum/demo/s-1"]);
        assert_eq!(start(&item).as_deref(), Ok("develop"));
    }

    #[test]
    fn reads_which_worktrees_are_locked_and_on_which_branch() {
        let listing = "\
worktree /repo
HEAD 1111111
branch refs/heads/main

worktree /wt
HEAD 2222222
branch refs/heads/work
locked on usb

worktree /detached
HEAD 3333333
detached
locked

";
        let records = worktree_records(listing);
        assert_eq!(records.len(), 3);
        assert_eq!(records[0].branch.as_deref(), Some("main"));
        assert_eq!(records[0].locked, None);
        assert_eq!(records[1].branch.as_deref(), Some("work"));
        assert_eq!(records[1].locked.as_deref(), Some("on usb"));
        assert_eq!(records[2].branch, None);
        assert_eq!(records[2].locked.as_deref(), Some(""));
    }

    #[test]
    fn recreating_one_deleted_worktree_leaves_the_others_on_record() {
        let dir = tempfile::tempdir().expect("tempdir");
        // Git reports resolved paths; start from the resolved directory on systems where
        // the temporary directory has a symbolic link in its path.
        let root = std::fs::canonicalize(dir.path()).expect("canonical");
        let repo = root.join("repo");
        repository(&repo);
        let mine = root.join("scrum-demo-s-1");
        let other = root.join("other");
        git(
            &repo,
            &["worktree", "add", "-q", "-b", "scrum/demo/s-1", path(&mine)],
        );
        git(
            &repo,
            &["worktree", "add", "-q", "-b", "other", path(&other)],
        );
        std::fs::remove_dir_all(&mine).expect("delete mine");
        std::fs::remove_dir_all(&other).expect("delete other");

        let BranchCheckout::Deleted {
            path: listed,
            locked,
        } = branch_checkout(&repo, &own("scrum/demo/s-1", &mine))
        else {
            panic!("its worktree is on record");
        };
        assert_eq!(listed, mine);
        assert_eq!(locked, None);
        let warning = recreate_deleted_worktree(&repo, "scrum/demo/s-1", &listed, "S-1", locked)
            .expect("back");
        let warning = warning.to_string();
        assert!(
            warning.contains("S-1: the directory of its worktree"),
            "{warning}"
        );
        assert!(warning.contains("uncommitted changes"), "{warning}");
        assert!(warning.contains("are gone"), "{warning}");
        assert!(mine.is_dir());
        assert!(!other.exists(), "the other directory stays gone");

        let records = worktree_records(&worktree_listing(&repo).expect("listing"));
        let mine = records
            .iter()
            .find(|record| record.branch.as_deref() == Some("scrum/demo/s-1"));
        assert!(mine.is_some_and(|record| record.path.is_dir()));
        let other = records
            .iter()
            .find(|record| record.branch.as_deref() == Some("other"));
        assert!(other.is_some_and(|record| !record.path.is_dir() && record.locked.is_none()));
    }

    #[test]
    fn a_locked_deleted_worktree_stays_and_says_why() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonical");
        let repo = root.join("repo");
        repository(&repo);
        let worktree = root.join("scrum-demo-s-1");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "scrum/demo/s-1",
                path(&worktree),
            ],
        );
        std::fs::remove_dir_all(&worktree).expect("delete");
        git(
            &repo,
            &["worktree", "lock", "--reason", "on usb", path(&worktree)],
        );
        let BranchCheckout::Deleted {
            path: listed,
            locked,
        } = branch_checkout(&repo, &own("scrum/demo/s-1", &worktree))
        else {
            panic!("its worktree is on record");
        };
        assert_eq!(listed, worktree);
        assert_eq!(locked.as_deref(), Some("on usb"));
        let error = recreate_deleted_worktree(&repo, "scrum/demo/s-1", &listed, "S-1", locked)
            .expect_err("locked");
        let Refusal::WorktreeLocked {
            path: locked_path,
            reason,
            unlock,
            ..
        } = error.downcast_ref::<Refusal>().expect("a refusal").clone()
        else {
            panic!("locked");
        };
        assert_eq!(locked_path, worktree.display().to_string());
        assert_eq!(reason.as_deref(), Some("on usb"));
        assert!(unlock.contains("worktree unlock"), "{unlock}");
        assert!(error.to_string().contains("locked (on usb)"), "{error}");
        assert!(!worktree.exists());
        let records = worktree_records(&worktree_listing(&repo).expect("listing"));
        assert!(records.iter().any(|record| {
            record.branch.as_deref() == Some("scrum/demo/s-1")
                && record.locked.as_deref() == Some("on usb")
        }));

        // Without a reason the message says so in its own words.
        git(&repo, &["worktree", "unlock", path(&worktree)]);
        recreate_deleted_worktree(&repo, "scrum/demo/s-1", &listed, "S-1", None).expect("unlocked");
        std::fs::remove_dir_all(&worktree).expect("delete again");
        git(&repo, &["worktree", "lock", path(&worktree)]);
        let BranchCheckout::Deleted {
            path: listed,
            locked,
        } = branch_checkout(&repo, &own("scrum/demo/s-1", &worktree))
        else {
            panic!("its worktree is on record");
        };
        assert_eq!(locked.as_deref(), Some(""));
        let error = recreate_deleted_worktree(&repo, "scrum/demo/s-1", &listed, "S-1", locked)
            .expect_err("locked");
        assert!(
            error
                .to_string()
                .contains("is locked, so its registration stays"),
            "{error}"
        );
        assert!(!worktree.exists());
    }

    #[test]
    fn the_commands_quote_spaces_and_quotes() {
        let path = Path::new("/tmp/it's odd/scrum-demo-s-1");
        let quoted = "/tmp/it'\\''s odd/scrum-demo-s-1";
        assert_eq!(
            switch_command(path, "scrum/demo/s-1", true),
            format!("git -C '{quoted}' switch 'scrum/demo/s-1'")
        );
        assert_eq!(
            unlock_command(Path::new("/tmp/it's odd"), path),
            format!("git -C '/tmp/it'\\''s odd' worktree unlock '{quoted}'")
        );
        let repo = Path::new("/tmp/仓库 \"a\"");
        let place = Path::new("/tmp/it's \"旧\" 目录/scrum-demo-s-1");
        assert_eq!(
            recreate_command(repo, place, "scrum/demo/s-1"),
            "git -C '/tmp/仓库 \"a\"' worktree add --force -- \
             '/tmp/it'\\''s \"旧\" 目录/scrum-demo-s-1' 'scrum/demo/s-1'"
        );
    }

    /// The worktree of the item whose branch is `branch`, created by the board at `place`.
    fn own(branch: &str, place: &Path) -> OwnWorktree {
        OwnWorktree {
            branch: branch.to_string(),
            place: place.to_path_buf(),
            recorded: true,
            is_known: true,
        }
    }

    #[test]
    fn herdr_names_a_worktree_after_the_letters_and_digits_of_its_branch() {
        for (branch, name) in [
            ("scrum/demo/s-1", "scrum-demo-s-1"),
            ("scrum/my_app/s-1", "scrum-my-app-s-1"),
            ("Fix/it's--odd/", "fix-it-s-odd"),
        ] {
            assert_eq!(branch_worktree_name(branch), name);
        }
        let dir = tempfile::tempdir().expect("dir");
        let root = dir.path().canonicalize().expect("its real path");
        let [repo, linked] = ["demo", "linked"].map(|name| root.join(name));
        repository(&repo);
        git(
            &repo,
            &["worktree", "add", "-q", "-b", "mine", path(&linked)],
        );
        for checkout in [&repo, &linked] {
            let place = herdr_worktree(checkout, "scrum/demo/s-1");
            assert!(place.ends_with("demo/scrum-demo-s-1"), "{place:?}");
        }
    }

    /// An older version has not recorded which worktree it has created.
    #[test]
    fn the_worktree_of_an_old_item_is_where_herdr_creates_it_if_the_board_has_started_it() {
        let dir = tempfile::tempdir().expect("dir");
        let repo = dir.path().join("demo");
        repository(&repo);
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", Some(&repo));
        let board = board.expect("board");
        let new = crate::service::moves::tests::new_item("work");
        let item = store.create_item(board.id, &new, None).expect("item");
        let branch = "scrum/demo/s-1";
        let own = |store: &Store, item: &Item| OwnWorktree::of(store, &repo, item, branch);
        let named = herdr_worktree(&repo, branch);
        let mine = Path::new("/mine/demo/scrum-demo-s-1");

        // A human has made the branch and the worktree.
        let unknown = own(&store, &item).expect("own");
        assert!(!unknown.is_known() && !unknown.is_at(&named));

        let with_base = Item {
            base_branch: Some("main".to_string()),
            ..item.clone()
        };
        let received = Item {
            branch: Some(branch.to_string()),
            ..item.clone()
        };
        for item in [&with_base, &received] {
            let own = own(&store, item).expect("own");
            assert!(own.is_at(&named) && !own.is_at(mine));
        }
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .start_item_link(board.id, &item.key, "w1", "w1:p1", None, "scrum-s-1")
            .expect("start");
        let started = own(&store, &item).expect("own");
        assert!(started.is_at(&named) && !started.is_at(mine));

        // What is on record counts, whatever its name is.
        store.record_worktree(item.id, mine).expect("record");
        let recorded = own(&store, &item).expect("own");
        assert!(recorded.is_at(mine) && !recorded.is_at(&named));
    }

    /// The commands are for a shell, and each of them has to work as it is.
    #[test]
    fn the_branch_gets_from_others_into_the_worktree_of_the_board() {
        let dir = tempfile::tempdir().expect("dir");
        let root = dir.path().canonicalize().expect("its real path");
        let [repo, mine, recorded] = ["demo", "mine", "own"].map(|name| root.join(name));
        repository(&repo);
        let branch = "scrum/demo/s-1";
        git(&repo, &["worktree", "add", "-q", "-b", branch, path(&mine)]);
        let own = own(branch, &recorded);
        let run = |command: &str| {
            let output = process::output(Command::new("sh").args(["-c", command]));
            let output = output.expect("run sh");
            assert!(output.status.success(), "{command}: {output:?}");
        };
        let has_it = |place: &Path| {
            let listing = worktree_listing(&repo).expect("listing");
            find_worktree_path(&listing, branch).as_deref() == Some(place)
        };

        let (place, command) = own
            .held_by_others(&repo, Some("main"))
            .expect("it is in `mine`");
        assert_eq!(place, mine);
        run(&command);
        assert!(has_it(&recorded) && mine.is_dir());
        assert_eq!(own.held_by_others(&repo, Some("main")), None);

        // Git keeps the branch for a checkout whose directory was deleted.
        git(&recorded, &["switch", "-q", "--detach"]);
        git(&mine, &["switch", "-q", branch]);
        std::fs::remove_dir_all(&mine).expect("delete it");
        assert_eq!(own.held_by_others(&repo, Some("main")), None);
        run(&own.restore_instead_of(&repo, &mine));
        assert!(has_it(&recorded));

        // The main checkout cannot go to a branch that another one has.
        git(&recorded, &["switch", "-q", "--detach"]);
        git(&repo, &["switch", "-q", branch]);
        git(&repo, &["worktree", "add", "-q", path(&mine), "main"]);
        let (place, command) = own
            .held_by_others(&repo, Some("main"))
            .expect("it is in `demo`");
        assert_eq!(place, repo);
        run(&command);
        assert!(has_it(&recorded));
    }

    /// Nobody has started the item, and the human has the branch where its worktree will be.
    #[test]
    fn a_worktree_of_others_makes_place_for_the_one_of_the_board() {
        let dir = tempfile::tempdir().expect("dir");
        let root = dir.path().canonicalize().expect("its real path");
        let [repo, place] = ["demo", "it's odd"].map(|name| root.join(name));
        repository(&repo);
        let branch = "scrum/demo/s-1";
        git(
            &repo,
            &["worktree", "add", "-q", "-b", branch, path(&place)],
        );
        std::fs::write(place.join("draft"), "mine").expect("write");
        let own = OwnWorktree {
            recorded: false,
            is_known: false,
            ..own(branch, &place)
        };

        let refusal = own.guard(&repo, "S-1").expect_err("it belongs to others");

        let Refusal::InCheckoutOfOthers { free, .. } = refusal else {
            panic!("{refusal}");
        };
        let output = process::output(Command::new("sh").args(["-c", &free]));
        assert!(output.expect("run sh").status.success(), "{free}");
        assert!(!place.exists());
        let moved = root.join("it's odd-mine/draft");
        assert_eq!(std::fs::read_to_string(moved).expect("read"), "mine");
        assert_eq!(own.guard(&repo, "S-1"), Ok(()));
    }

    fn repository(repo: &Path) {
        std::fs::create_dir(repo).expect("mkdir");
        git(repo, &["init", "-q", "-b", "main"]);
        identify(repo);
        git(repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
    }

    fn path(path: &Path) -> &str {
        path.to_str().expect("UTF-8")
    }

    fn git(repo: &Path, args: &[&str]) {
        let status =
            process::status(Command::new("git").arg("-C").arg(repo).args(args)).expect("run git");
        assert!(status.success(), "git {args:?} failed");
    }
}
