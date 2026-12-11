use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config::WorkspaceMode;
use crate::domain::{Board, Item, Status};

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
) -> Option<String> {
    if mode != WorkspaceMode::Worktree || target != Status::Review {
        return None;
    }
    let repo = board.repo_root.as_deref().map(Path::new)?;
    if !repo.is_dir() {
        return None;
    }

    let branch = super::start::worktree_branch(board, item);
    let (path, dirty) = worktree_state(repo, &branch)?;
    if !dirty {
        return None;
    }

    Some(format!(
        "{} worktree has uncommitted changes ({}); commit them before Review so the reviewer diff and finalize merge include them",
        item.key,
        path.display()
    ))
}

/// The linked worktree checkout of an item's branch, if one exists.
pub fn item_worktree_path(board: &Board, item: &Item) -> Option<PathBuf> {
    let repo = board.repo_root.as_deref().map(Path::new)?;
    let branch = super::start::worktree_branch(board, item);
    find_worktree_path(&worktree_listing(repo)?, &branch)
}

/// The path and dirtiness of the linked worktree checked out on `branch`.
///
/// `None` means no such worktree or Git failed; a warning is not worth
/// reporting when the checkout cannot be inspected.
fn worktree_state(repo: &Path, branch: &str) -> Option<(PathBuf, bool)> {
    let listing = worktree_listing(repo)?;
    let path = find_worktree_path(&listing, branch)?;
    let dirty = worktree_is_dirty(&path)?;
    Some((path, dirty))
}

fn worktree_listing(repo: &Path) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["worktree", "list", "--porcelain"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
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

fn worktree_is_dirty(path: &Path) -> Option<bool> {
    let output = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["status", "--porcelain"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(!String::from_utf8_lossy(&output.stdout).trim().is_empty())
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
    fn detects_uncommitted_changes_in_a_checkout() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path();
        git(repo, &["init", "-q"]);
        git(repo, &["config", "user.email", "test@example.com"]);
        git(repo, &["config", "user.name", "Test"]);
        std::fs::write(repo.join("tracked.txt"), "one\n").expect("write");
        git(repo, &["add", "."]);
        git(repo, &["commit", "-qm", "init"]);

        assert_eq!(worktree_is_dirty(repo), Some(false));

        std::fs::write(repo.join("untracked.txt"), "two\n").expect("write");
        assert_eq!(worktree_is_dirty(repo), Some(true));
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
        let (reported, dirty) = worktree_state(&repo, "scrum/demo/s-12").expect("worktree state");
        assert!(!dirty);
        assert_eq!(
            std::fs::canonicalize(reported).expect("canonical state"),
            std::fs::canonicalize(&worktree).expect("canonical worktree")
        );

        std::fs::write(worktree.join("untracked.txt"), "two\n").expect("write");
        let (_, dirty) = worktree_state(&repo, "scrum/demo/s-12").expect("worktree state");
        assert!(dirty);
    }

    fn git(repo: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} failed");
    }
}
