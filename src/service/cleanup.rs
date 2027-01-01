//! Release Herdr surfaces owned by finished review, finalize and check rounds.
//!
//! Review and finalize agents, the Definition of Done checks and the steps of
//! Automatic Review and of the Merge Queue run in their own tabs. Once a round reaches
//! a terminal state (approved, completed, failed, cancelled, or aborted), the tab has no
//! further use and would otherwise accumulate in the board workspace. Failed checks are
//! the exception: their output stays until the item leaves Review or is checked
//! again. So does an Automatic Review that stopped.
//!
//! The cleanup deliberately runs from the orchestrator (the TUI reload loop and
//! `sync`), never from the round's own command: closing a tab kills the pane's
//! foreground process, and `item review finish` / `item finalize finish` often
//! run *inside* the very tab that must be closed. The one exception is the
//! workspace of a removed worktree: `item finalize finish` closes it itself, as
//! its last step.
//!
//! The workspace of a worktree stays open until then, even if the last tab in it goes.

use anyhow::Context;
use jiff::Timestamp;

use super::auto_review::{forget_runner, is_at_work, is_running};
use super::leftovers::Leftovers;
use super::workspaces::{OpenWorkspaces, close_unused};
use super::{arrived_reports, merge_queue, prepare_ahead, saved_progress, start_queue};
use crate::domain::{Board, CheckState};
use crate::herdr::Herdr;
use crate::store::{Store, UnusedTab};

/// A round that just finished may still be printing its result in the tab.
/// Give it a moment before closing the pane from another process.
const CLOSE_GRACE_SECS: i64 = 2;

/// Close tabs belonging to finished rounds, have the programs ended that their agents have left
/// running, and drop scrum-owned workspaces that are left empty. Returns the number of surfaces
/// closed. The Saved Progress of items that are Done or cancelled goes as well.
///
/// Best effort by design: a transient herdr failure leaves the row in place so
/// the next reload/sync retries it.
pub fn cleanup_finished_rounds(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
) -> anyhow::Result<usize> {
    let now = Timestamp::now();
    let mut closed = 0;
    let mut touched_workspaces = Vec::new();
    let mut open = OpenWorkspaces::new(herdr);
    // What comes next for an item goes to the same workspace.
    let goes_on = |store: &Store, item: i64| {
        let item = store.get_item_by_id(board.id, item).ok().flatten();
        item.is_some_and(|item| item.status.is_in_flight() && item.archived_at.is_none())
    };

    for review in store
        .reviews_with_open_tabs(board.id)
        .context("list finished reviews")?
    {
        if !old_enough(review.finished_at.as_deref(), now) {
            continue;
        }
        let (workspace, tab) = (&review.reviewer_workspace, &review.reviewer_tab);
        touched_workspaces.extend(workspace.clone());
        let goes_on = || goes_on(store, review.item_id);
        let (item, pane) = (review.item_id, review.reviewer_pane.as_deref());
        let seen_at = review.finished_at.as_deref();
        let leftovers = Leftovers::of_round(store, herdr, board, item, pane, seen_at);
        if open.close_tab(store, workspace.as_deref(), tab.as_deref(), goes_on) {
            leftovers.end();
            store
                .clear_review_tab(review.id)
                .context("clear reviewer tab")?;
            closed += 1;
        }
    }

    for finalize in store
        .finalizes_with_open_tabs(board.id)
        .context("list finished finalizes")?
    {
        if !old_enough(finalize.finished_at.as_deref(), now) {
            continue;
        }
        let (workspace, tab) = (&finalize.workspace_id, &finalize.tab_id);
        touched_workspaces.extend(workspace.clone());
        let goes_on = || goes_on(store, finalize.item_id);
        let (item, pane) = (finalize.item_id, finalize.pane_id.as_deref());
        let seen_at = finalize
            .briefed_at
            .as_deref()
            .or(finalize.finished_at.as_deref());
        let leftovers = Leftovers::of_round(store, herdr, board, item, pane, seen_at);
        if open.close_tab(store, workspace.as_deref(), tab.as_deref(), goes_on) {
            leftovers.end();
            store
                .clear_finalize_tab(finalize.id)
                .context("clear finalizer tab")?;
            closed += 1;
        }
    }

    for unused in store
        .unused_start_tabs(board.id)
        .context("list the tabs of the Merge Queue")?
    {
        if merge_queue::is_starting(store, unused.id) {
            continue;
        }
        if close_unused_tab(store, &mut open, &unused, goes_on) {
            store
                .clear_start_tab(unused.id)
                .context("clear the tab of the Merge Queue")?;
            closed += 1;
        }
        touched_workspaces.extend(unused.workspace_id);
    }

    for unused in store
        .unused_queued_start_tabs(board.id)
        .context("list the tabs of the Start Queue")?
    {
        if start_queue::is_starting(store, unused.id) {
            continue;
        }
        if close_unused_tab(store, &mut open, &unused, goes_on) {
            store
                .clear_queued_start_tab(unused.id)
                .context("clear the tab of the Start Queue")?;
            closed += 1;
        }
        touched_workspaces.extend(unused.workspace_id);
    }

    for unused in store
        .paused_ahead_tabs(board.id)
        .context("list the tabs of Prepare Ahead that paused")?
    {
        if prepare_ahead::is_starting(store, unused.id) {
            continue;
        }
        if close_unused_tab(store, &mut open, &unused, goes_on) {
            store
                .clear_ahead_start_tab(unused.id)
                .context("clear the tab of Prepare Ahead that paused")?;
            closed += 1;
        }
        touched_workspaces.extend(unused.workspace_id);
    }

    for unused in store
        .unused_report_tabs(board.id)
        .context("list the tabs that took in reports")?
    {
        if arrived_reports::is_at_work(store, unused.id) {
            continue;
        }
        if close_unused_tab(store, &mut open, &unused, goes_on) {
            store
                .forget_report_attempt(unused.id)
                .context("forget the tab that took in a report")?;
            closed += 1;
        }
        touched_workspaces.extend(unused.workspace_id);
    }

    for check in store
        .checks_with_unused_tabs(board.id)
        .context("list finished check rounds")?
    {
        if !old_enough(check.finished_at.as_deref(), now) {
            continue;
        }
        // The process that ran the checks goes on with Automatic Review.
        let finished = matches!(check.state, CheckState::Passed | CheckState::Failed);
        if finished && is_running(store, check.id) {
            continue;
        }
        let (workspace, tab) = (&check.workspace_id, &check.tab_id);
        touched_workspaces.extend(workspace.clone());
        let goes_on = || goes_on(store, check.item_id);
        if open.close_tab(store, workspace.as_deref(), tab.as_deref(), goes_on) {
            store.clear_check_tab(check.id).context("clear check tab")?;
            // The checks may still have been running in it.
            forget_runner(store, check.id);
            closed += 1;
        }
    }

    for review in store
        .auto_reviews_with_unused_tabs(board.id)
        .context("list the tabs of Automatic Review")?
    {
        if is_at_work(store, &review) {
            continue;
        }
        let (workspace, tab) = (&review.workspace_id, &review.tab_id);
        touched_workspaces.extend(workspace.clone());
        let goes_on = || goes_on(store, review.item_id);
        if open.close_tab(store, workspace.as_deref(), tab.as_deref(), goes_on) {
            store
                .clear_auto_review_tab(review.id)
                .context("clear the tab of Automatic Review")?;
            closed += 1;
        }
    }

    saved_progress::remove(store).context("remove the saved progress of finished items")?;

    // A start may have bound the board to a workspace after `board` was read.
    let board = store.board_by_id(board.id)?.unwrap_or(board.clone());
    // The board's shared workspace is usually the one that ends up empty after
    // the round tabs go away. Only close it when Herdr reports no tabs left:
    // user-created tabs or another item's in-flight tab keep it alive.
    if let Some(workspace) = board.workspace_id.clone() {
        touched_workspaces.push(workspace);
    }
    touched_workspaces.sort();
    touched_workspaces.dedup();

    if touched_workspaces.is_empty() {
        return Ok(closed);
    }
    // A failed listing is not fatal; leave everything for the next pass.
    let Some(workspaces) = open.list() else {
        return Ok(closed);
    };

    for workspace_id in touched_workspaces {
        let Some(workspace) = workspaces
            .iter()
            .find(|workspace| workspace.workspace_id == workspace_id)
        else {
            // The workspace is already gone; forget the stale board binding.
            if board.workspace_id.as_deref() == Some(workspace_id.as_str()) {
                store
                    .set_board_workspace(board.id, None)
                    .context("clear stale board workspace")?;
            }
            continue;
        };
        if workspace.tab_count != Some(0) {
            continue;
        }
        if herdr.workspace_close(&workspace_id).is_ok() {
            closed += 1;
            if board.workspace_id.as_deref() == Some(workspace_id.as_str()) {
                store
                    .set_board_workspace(board.id, None)
                    .context("clear closed board workspace")?;
            }
        }
    }
    // It was opened because the repository had none. If Herdr cannot tell whether anybody needs
    // it, the next pass tries again.
    if close_unused(store, herdr, &board, workspaces).unwrap_or(false) {
        closed += 1;
    }

    Ok(closed)
}

fn close_unused_tab(
    store: &Store,
    open: &mut OpenWorkspaces<'_>,
    unused: &UnusedTab,
    goes_on: impl Fn(&Store, i64) -> bool,
) -> bool {
    let workspace = unused.workspace_id.as_deref();
    let goes_on = || goes_on(store, unused.item_id);
    open.close_tab(store, workspace, Some(&unused.tab_id), goes_on)
}

fn old_enough(finished_at: Option<&str>, now: Timestamp) -> bool {
    let Some(finished_at) = finished_at else {
        return true;
    };
    match finished_at.parse::<Timestamp>() {
        Ok(at) => now.duration_since(at).as_secs() >= CLOSE_GRACE_SECS,
        Err(_) => true,
    }
}
