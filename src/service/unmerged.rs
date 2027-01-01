//! Whether the work that an item depends on is where its agent would begin.
//!
//! Where a **Finalizer** merges, an item only comes to Done with its branch in the Base Branch.
//! Without one it is Done as soon as it is accepted, and a human merges it some time later. Until
//! then the Start Queue holds back what depends on it, and a start by hand is reminded of it
//! (ADR 0004).
//!
//! Only Git knows what is merged, and the queue is in the database. So whoever is about to move the
//! queue on has [`look`] take it down there first. Everybody who shows the queue reads it there.

use std::cell::LazyCell;
use std::path::Path;

use super::finalize::{branch_is_merged, rev_parse};
use super::machine_choice;
use super::start::{is_git_worktree, worktree_branch};
use super::warnings;
use super::worktree::base_branch_for_start;
use crate::config::{Config, WorkspaceMode};
use crate::domain::{Board, Item, Message, Status, UnmergedWork};
use crate::store::{Store, StoreError};

/// An item that waits in the Start Queue, or is about to.
pub(super) struct Waiting {
    pub item: Item,
    /// Whether another Machine may get it. There, every item has a worktree.
    pub may_start_elsewhere: bool,
}

/// Take down which work the items in the Start Queue, and those that are `about_to` get there,
/// depend on that is not merged yet.
///
/// This goes for what is not Done yet as well, although an item waits for that anyway: it may be
/// Done in the next moment, and then nobody starts the item before the next look.
pub(super) fn look(
    store: &mut Store,
    board: &Board,
    config: &Config,
    about_to: Vec<Waiting>,
) -> Result<(), StoreError> {
    let mut items = about_to;
    for (key, queued) in machine_choice::start_queue(store, board, config)? {
        if !queued.is_starting()
            && let Some(item) = store.get_item(board.id, &key)?
        {
            let may_start_elsewhere = queued.may_start_elsewhere();
            items.push(Waiting {
                item,
                may_start_elsewhere,
            });
        }
    }
    let mode = config.workspace_mode_for(&board.slug);
    let configured = config.base_branch_for(&board.slug);
    // Most items depend on nothing, and then Git need not be asked.
    let repo = LazyCell::new(|| merged_by_hand(board, config));
    for waiting in &items {
        let item = &waiting.item;
        let (mut others, _) = store.dependencies_for_item(board.id, &item.key)?;
        others.retain(|other| other.status != Status::Cancelled);
        if others.is_empty() {
            continue;
        }
        // In the main checkout there is no Base Branch, and the agent finds what there is.
        let has_worktree =
            waiting.may_start_elsewhere || mode.for_item(item) == WorkspaceMode::Worktree;
        let base = || {
            let repo = (*repo).filter(|_| has_worktree)?;
            let branch = worktree_branch(board, item);
            // Without any, the start says what is wrong.
            let base = base_branch_for_start(repo, item, &branch, configured.as_deref());
            Some((repo, base.ok()?))
        };
        let unmerged = base().map(|(repo, base)| not_in(board, repo, &base, &others));
        store.record_unmerged(item, &unmerged.unwrap_or_default())?;
    }
    Ok(())
}

/// The repository of a board whose items are merged by a human.
fn merged_by_hand<'a>(board: &'a Board, config: &Config) -> Option<&'a Path> {
    if config.finalize_for(&board.slug).agent.is_some() {
        return None;
    }
    let repo = board.repo_root.as_deref().map(Path::new)?;
    is_git_worktree(repo).then_some(repo)
}

/// What a human should know who starts `item` from the branch `base` themselves: that work it
/// depends on is Done and not in there. For a board without a Finalizer.
pub(super) fn reminder(
    store: &Store,
    board: &Board,
    item: &Item,
    repo: &Path,
    base: &str,
) -> Result<Option<Message>, StoreError> {
    let (mut others, _) = store.dependencies_for_item(board.id, &item.key)?;
    others.retain(|other| other.status == Status::Done);
    let unmerged = not_in(board, repo, base, &others);
    Ok((!unmerged.is_empty()).then(|| warnings::starts_without(&item.key, base, &unmerged)))
}

/// Those of the `items` whose branches have commits that the branch `base` lacks. An item without
/// a branch of its own has none: it was not worked on in a worktree, or somebody deleted that.
fn not_in(board: &Board, repo: &Path, base: &str, items: &[Item]) -> Vec<UnmergedWork> {
    let unmerged = items.iter().filter_map(|item| {
        let branch = worktree_branch(board, item);
        let tip = rev_parse(repo, &format!("refs/heads/{branch}"))?;
        // Git resolves the Base Branch by whatever name it has: a local branch, a
        // remote-tracking branch or a tag. If Git cannot say, waiting does less harm than an
        // agent that lacks the work.
        let is_merged = branch_is_merged(repo, &tip, base);
        (!is_merged.unwrap_or(false)).then(|| UnmergedWork {
            item: item.key.clone(),
            branch,
            base_branch: base.to_string(),
        })
    });
    unmerged.collect()
}
