//! Applying status transitions inside a transaction, including the side
//! effects of leaving or re-entering a sprint.

use rusqlite::{Connection, OptionalExtension, params};

use super::agents::clear_link;
use super::checks::{end_checks, end_finished_checks};
use super::dispatch_progress::guard_not_starting_elsewhere;
use super::dispatches::{end_with_item, guard_not_dispatched};
use super::error::StoreError;
use super::items::query_item;
use super::now_rfc3339;
use super::reviews::end_review_visit;
use super::sprint_close::record_scope_event;
use super::start_queue::{fail_dependents, leave_start_queue};
use super::started_here::record_start_here;
use super::steps::{end_round, ends_steps};
use super::told_agents::tell_impediment;
use crate::domain::{BlockedBy, EventKind, Item, QueuedStart, Status, ensure_transition};

/// One human-initiated move inside an open transaction, which the history has as `kind`.
pub(super) fn move_in_tx(
    tx: &rusqlite::Transaction<'_>,
    board_id: i64,
    key: &str,
    to: Status,
    kind: EventKind,
) -> Result<(), StoreError> {
    let item =
        query_item(tx, board_id, key)?.ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
    ensure_transition(item.status, to)?;
    if matches!(to, Status::Backlog | Status::Ready) {
        // Its agent would go on, and nobody could start another one.
        guard_not_dispatched(tx, &item)?;
    } else if item.status == Status::Ready && !is_terminal(to) {
        // Only its Machine knows when it is In Progress.
        guard_not_starting_elsewhere(tx, &item)?;
    }

    let blocked_by = (to == Status::Blocked).then_some(BlockedBy::Human);
    apply_transition(tx, &item, to, blocked_by, kind, None)?;
    // A link belongs to the current run. Leaving the active flow (or
    // reopening an accepted item) must drop it, otherwise the next start is
    // rejected as "already linked" for a workspace that is long gone.
    if clears_link_on_move(item.status, to) {
        clear_link(tx, item.id)?;
        return Ok(());
    }

    if to == Status::InProgress {
        await_linked_agent(tx, &item)?;
    }
    Ok(())
}

/// Accept an item without a human, on the grounds that `note` tells.
pub(super) fn move_reviewed(
    tx: &rusqlite::Transaction<'_>,
    item: &Item,
    note: &str,
) -> Result<(), StoreError> {
    if item.status != Status::Review {
        return Err(StoreError::ItemNotInReview(item.status));
    }
    let kind = EventKind::AutoAccepted;
    apply_transition(tx, item, Status::Done, None, kind, Some(note))?;
    clear_link(tx, item.id)
}

/// Wait for the agent linked to `item`, which has just gone back to In Progress.
///
/// The agent has not picked the item up yet, so until it does, its stale
/// idle/done must not send the item straight back to Review.
pub(super) fn await_linked_agent(
    tx: &rusqlite::Transaction<'_>,
    item: &Item,
) -> Result<(), StoreError> {
    let link_present = item.workspace_id.is_some()
        || item.pane_id.is_some()
        || item.tab_id.is_some()
        || item.agent_name.is_some();
    if link_present {
        tx.execute(
            "UPDATE item SET awaiting_agent_work = 1 WHERE id = ?1",
            params![item.id],
        )?;
    }
    Ok(())
}

/// Change an item's status and record why. Returns the id of the event.
pub(super) fn apply_transition(
    tx: &rusqlite::Transaction<'_>,
    item: &Item,
    to: Status,
    blocked_by: Option<BlockedBy>,
    event_kind: EventKind,
    note: Option<&str>,
) -> Result<i64, StoreError> {
    let event_kind = event_kind.as_str();
    let now = now_rfc3339();
    let declared_by = blocked_by;
    let blocked_by = blocked_by.map(BlockedBy::as_str);
    let completed_at = (to == Status::Done).then(|| now.clone());

    tx.execute(
        "UPDATE item
         SET status = ?1, blocked_by = ?2, completed_at = ?3, updated_at = ?4,
             awaiting_agent_work = 0, agent_waiting_since = NULL
         WHERE id = ?5",
        params![to.as_str(), blocked_by, completed_at, now, item.id],
    )?;
    tx.execute(
        "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            item.id,
            now,
            event_kind,
            item.status.as_str(),
            to.as_str(),
            note
        ],
    )?;
    let event_id = tx.last_insert_rowid();

    if to == Status::InProgress {
        record_start_here(tx, item, None, &now)?;
    }
    if is_terminal(item.status) && !is_terminal(to) {
        rehome_from_closed_sprint(tx, item, to, &now)?;
    }

    // Any transition out of Review (human accept, changes requested, block,
    // cancel) ends the visit's review and finalize rounds.
    if item.status == Status::Review && to != Status::Review {
        end_review_visit(tx, item.id, &now, "closed by item move")?;
    } else if ends_run(to) {
        end_checks(tx, item.id, "closed by item move")?;
    } else if item.status != Status::Review && to == Status::Review {
        end_finished_checks(tx, item.id)?;
    }

    if ends_steps(item.status, to) {
        end_round(tx, item.id)?;
    }
    if item.status == Status::Ready && to != Status::Ready {
        leave_start_queue(tx, item.id)?;
    }
    tell_impediment(tx, item, to, declared_by, note)?;
    end_with_item(tx, item, to)?;
    if to == Status::Cancelled {
        fail_dependents(tx, item, QueuedStart::CANCELLED)?;
    }

    Ok(event_id)
}

/// Moving back into the queue or cancelling ends a run.
fn ends_run(to: Status) -> bool {
    // Done is a terminal accept: the implementation tab/agent belongs to the
    // Review run that just ended, so the link must not outlive it.
    matches!(
        to,
        Status::Backlog | Status::Ready | Status::Done | Status::Cancelled
    )
}

/// Reopening an accepted item also starts a new run, so the old agent link is
/// meaningless.
fn clears_link_on_move(from: Status, to: Status) -> bool {
    ends_run(to) || (from == Status::Done && to == Status::InProgress)
}

pub(super) fn is_terminal(status: Status) -> bool {
    matches!(status, Status::Done | Status::Cancelled)
}

/// Name of the item's sprint when that sprint has already closed.
pub(super) fn closed_sprint_name(
    conn: &Connection,
    item: &Item,
) -> Result<Option<String>, StoreError> {
    let Some(sprint_id) = item.sprint_id else {
        return Ok(None);
    };
    Ok(conn
        .query_row(
            "SELECT name FROM sprint WHERE id = ?1 AND state IN ('closed', 'cancelled')",
            [sprint_id],
            |row| row.get(0),
        )
        .optional()?)
}

/// Re-plan work that leaves Done/Cancelled after its sprint closed.
///
/// A closed sprint only holds finished or dropped work: `close_sprint` sends
/// everything else back to the backlog. Reopening or restoring an item there
/// would otherwise leave it in flight inside a sprint nobody looks at again,
/// so it joins the active sprint (when it is back in the flow) or the product
/// backlog instead. The closed sprint keeps the velocity it recorded.
fn rehome_from_closed_sprint(
    tx: &rusqlite::Transaction<'_>,
    item: &Item,
    to: Status,
    now: &str,
) -> Result<(), StoreError> {
    let Some(closed) = closed_sprint_name(tx, item)? else {
        return Ok(());
    };
    let active: Option<(i64, String)> = if to == Status::Backlog {
        None
    } else {
        tx.query_row(
            "SELECT id, name FROM sprint
             WHERE board_id = ?1 AND state = 'active'
             ORDER BY id DESC LIMIT 1",
            [item.board_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
    };
    let note = match &active {
        Some((_, name)) => format!("added to sprint {name} (reopened from closed sprint {closed})"),
        None => format!("returned to backlog (reopened from closed sprint {closed})"),
    };
    tx.execute(
        "UPDATE item SET sprint_id = ?1 WHERE id = ?2",
        params![active.as_ref().map(|(id, _)| *id), item.id],
    )?;
    tx.execute(
        "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, 'planned', ?3)",
        params![item.id, now, note],
    )?;
    if let Some((id, name)) = &active {
        record_scope_event(tx, item.id, EventKind::AddedToSprint, *id, name, now)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::domain::{ReviewVerdict, Status};
    use crate::store::EntryVerdicts;
    use crate::store::sqlite::items::ItemFilter;
    use crate::store::sqlite::sprints::SprintFilter;
    use crate::store::sqlite::test_support::*;

    #[test]
    fn reopening_done_work_from_a_closed_sprint_joins_the_active_sprint() {
        let mut store = store();
        let board = board(&mut store);
        let first = store
            .start_sprint(board.id, "sprint-1", 7, None)
            .expect("sprint 1");
        let item = store
            .create_item(board.id, &new_item("shipped", Some(3)), Some(first.id))
            .expect("item");
        walk_to_done(&mut store, board.id, &item.key);
        store.close_sprint(board.id).expect("close sprint 1");
        let second = store
            .start_sprint(board.id, "sprint-2", 7, None)
            .expect("sprint 2");

        let reopened = store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("reopen");

        assert_eq!(reopened.status, Status::InProgress);
        assert_eq!(reopened.sprint_id, Some(second.id));
        // The closed sprint keeps the velocity it recorded at close.
        let first = store.sprint_by_id(first.id).expect("get").expect("sprint");
        assert_eq!(first.velocity_points, Some(3));
    }

    #[test]
    fn reopening_done_work_without_an_active_sprint_returns_it_to_the_backlog() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 7, None)
            .expect("sprint");
        let item = store
            .create_item(board.id, &new_item("shipped", Some(3)), Some(sprint.id))
            .expect("item");
        walk_to_done(&mut store, board.id, &item.key);
        store.close_sprint(board.id).expect("close");

        let reopened = store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("reopen");

        assert_eq!(reopened.sprint_id, None);
    }

    #[test]
    fn done_work_in_the_active_sprint_stays_there_when_reopened() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 7, None)
            .expect("sprint");
        let item = store
            .create_item(board.id, &new_item("shipped", Some(3)), Some(sprint.id))
            .expect("item");
        walk_to_done(&mut store, board.id, &item.key);

        let reopened = store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("reopen");

        assert_eq!(reopened.sprint_id, Some(sprint.id));
    }

    #[test]
    fn restoring_cancelled_work_from_a_closed_sprint_lands_in_the_product_backlog() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 7, None)
            .expect("sprint");
        let item = store
            .create_item(board.id, &new_item("dropped", Some(2)), Some(sprint.id))
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Cancelled)
            .expect("cancel");
        store.close_sprint(board.id).expect("close");
        store
            .start_sprint(board.id, "sprint-2", 7, None)
            .expect("sprint 2");

        let restored = store
            .move_items(board.id, std::slice::from_ref(&item.key), Status::Backlog)
            .expect("restore")
            .remove(0);

        assert_eq!(restored.status, Status::Backlog);
        assert_eq!(restored.sprint_id, None);
        let backlog = store
            .list_items(
                board.id,
                ItemFilter {
                    sprint: SprintFilter::Backlog,
                    ..ItemFilter::default()
                },
            )
            .expect("backlog");
        assert!(backlog.iter().any(|candidate| candidate.key == item.key));
    }

    #[test]
    fn unarchiving_in_flight_work_from_a_closed_sprint_returns_it_to_the_backlog() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 7, None)
            .expect("sprint");
        let item = store
            .create_item(board.id, &new_item("parked", Some(5)), Some(sprint.id))
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("in progress");
        store.archive_item(board.id, &item.key).expect("archive");
        store.close_sprint(board.id).expect("close");

        let restored = store
            .unarchive_item(board.id, &item.key)
            .expect("unarchive");

        assert_eq!(restored.archived_at, None);
        assert_eq!(restored.status, Status::Backlog);
        assert_eq!(restored.sprint_id, None);
    }

    #[test]
    fn unarchiving_in_review_from_a_closed_sprint_ends_the_review_visit() {
        let mut store = store();
        let board = board(&mut store);
        let sprint = store
            .start_sprint(board.id, "sprint-1", 7, None)
            .expect("sprint");
        let item = item_in_review(&mut store, board.id, "parked");
        store
            .set_item_sprint(board.id, &item.key, Some(sprint.id))
            .expect("in sprint");
        let review = start_test_review(&mut store, board.id, &item.key);
        store
            .finish_review(
                board.id,
                &item.key,
                ReviewVerdict::Approved,
                Some("looks good"),
                &review.token,
                false,
                EntryVerdicts::default(),
            )
            .expect("verdict");
        assert!(store.current_review(item.id).expect("review").is_some());

        store.archive_item(board.id, &item.key).expect("archive");
        store.close_sprint(board.id).expect("close");
        let restored = store
            .unarchive_item(board.id, &item.key)
            .expect("unarchive");
        assert_eq!(
            (restored.status, restored.sprint_id),
            (Status::Backlog, None)
        );

        // The verdict of the earlier visit is not the current one any more.
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            store.move_item(board.id, &item.key, status).expect("move");
        }
        assert!(store.current_review(item.id).expect("review").is_none());
        let history = store.reviews_for_item(item.id).expect("history");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].state, crate::domain::ReviewState::Approved);
    }
}
