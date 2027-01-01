//! How far Automatic Review has come with the items in Review.
//!
//! Like for check rounds, several processes may want to do the same thing at
//! once. Every change therefore only takes effect while the row is in the step
//! it was seen in, and says whether it did.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use super::agents::{other_server, round_on_this_server, round_server, this_server};
use super::checks::{end_checks, request_check};
use super::error::StoreError;
use super::finalize::{REPORTED_MEANWHILE, forget_reports, pending_finalize};
use super::items::query_item;
use super::merge_queue::{drop_from_queue, leave_queue};
use super::relations::guard_dependencies;
use super::reviews::{blocking_review, pending_review};
use super::transitions::move_reviewed;
use super::turns::{mark_known, mark_own};
use super::{Store, now_rfc3339};
use crate::domain::{
    AutoReview, AutoReviewStep, EventKind, Item, ItemEvent, ItemFinalize, ItemReview, Message,
    ReworkBy, Status, StopCause, automatic_reworks, event_note, short_commit,
};

const COLUMNS: &str = "a.id, a.item_id, a.step, a.requested_at, a.head_commit, a.review_id, \
                       a.reason, a.stop_cause, a.note, a.opened_at, a.workspace_id, a.tab_id, \
                       a.quota_retried";

/// SQL: the Herdr server with the tab of the Automatic Review `a`.
const TAB_SERVER: &str = "a.herdr_socket";

/// SQL: the Herdr server with the Reviewer that the Automatic Review `a` waits for.
/// Whatever else there is to do is up to the server of the item.
const REVIEWER_SERVER: &str = "(SELECT r.herdr_socket FROM item_review r
                                WHERE r.id = a.review_id AND r.state = 'pending')";

fn map_auto_review(row: &Row<'_>) -> rusqlite::Result<AutoReview> {
    let step: String = row.get("step")?;
    let cause: Option<String> = row.get("stop_cause")?;
    Ok(AutoReview {
        id: row.get("id")?,
        item_id: row.get("item_id")?,
        step: AutoReviewStep::parse(&step).unwrap_or(AutoReviewStep::Stopped),
        requested_at: row.get("requested_at")?,
        commit: row.get("head_commit")?,
        review_id: row.get("review_id")?,
        reason: row.get("reason")?,
        stop_cause: cause.as_deref().and_then(StopCause::parse),
        note: row.get("note")?,
        opened_at: row.get("opened_at")?,
        workspace_id: row.get("workspace_id")?,
        tab_id: row.get("tab_id")?,
        quota_retried: row.get("quota_retried")?,
    })
}

fn auto_review_by_id(conn: &Connection, id: i64) -> Result<AutoReview, StoreError> {
    let query = format!("SELECT {COLUMNS} FROM auto_review a WHERE a.id = ?1");
    Ok(conn.query_row(&query, [id], map_auto_review)?)
}

/// Where an Automatic Review begins.
#[derive(Debug, Clone, Copy)]
pub enum FirstStep<'a> {
    /// With the checks. `commit` is all that the checkout holds, if it is one.
    Checking { commit: Option<&'a str> },
    /// With the Reviewer: there are no checks.
    Asking,
    Stopped {
        cause: StopCause,
        note: Option<&'a str>,
    },
}

/// The step that follows, with what it needs to know.
#[derive(Debug, Clone, Copy)]
pub enum NextStep<'a> {
    Asking,
    /// [`Store::start_review`] has recorded the round.
    Reviewing {
        /// What the checkout is at now that the Reviewer begins.
        commit: Option<&'a str>,
    },
    /// See [`Store::ask_another_reviewer`] for what can follow.
    CheckingQuota,
    Returning {
        reason: &'a str,
        /// What was found wanting, if that is not what the step before judged.
        commit: Option<&'a str>,
    },
    /// A human accepts it. When the item is accepted without one,
    /// [`Store::finish_review`] has recorded that together with the verdict.
    Approved,
    Stopped {
        cause: StopCause,
        note: Option<&'a str>,
    },
}

impl NextStep<'_> {
    fn step(&self) -> AutoReviewStep {
        match self {
            NextStep::Asking => AutoReviewStep::Asking,
            NextStep::Reviewing { .. } => AutoReviewStep::Reviewing,
            NextStep::CheckingQuota => AutoReviewStep::CheckingQuota,
            NextStep::Returning { .. } => AutoReviewStep::Returning,
            NextStep::Approved => AutoReviewStep::Approved,
            NextStep::Stopped { .. } => AutoReviewStep::Stopped,
        }
    }
}

/// What a human who goes on with an item finds, see [`Store::take_over_review`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TakeOver {
    /// Nobody was about to accept it.
    Nothing,
    /// An acceptance, which does not happen any more.
    Acceptance,
    /// A return for Rework, which does not happen any more.
    Rework,
    /// It is too late for that: this Finalizer merges the item.
    Merging { finalizer: String },
}

/// What an item needs that could not be merged without a change to it, see
/// [`Store::fail_finalize_for_rework`].
#[derive(Debug, Clone, Copy)]
pub struct Unmerged<'a> {
    /// What the Finalizer says about it.
    pub note: &'a str,
    /// What the Developer Agent is told.
    pub reason: &'a str,
    /// What the item's checkout is at. The Finalizer may have left its merge there.
    pub commit: Option<&'a str>,
    /// `review.max_rework`
    pub max_rework: u32,
}

/// See [`Store::step_auto_review`].
fn step(
    tx: &Transaction<'_>,
    review: &AutoReview,
    next: NextStep<'_>,
    claimed: bool,
) -> Result<bool, StoreError> {
    let now = now_rfc3339();
    let commit = match next {
        NextStep::Reviewing { commit } | NextStep::Returning { commit, .. } => commit,
        _ => None,
    };
    let reason = match next {
        NextStep::Returning { reason, .. } => Some(reason),
        _ => None,
    };
    let (cause, note) = match next {
        NextStep::Stopped { cause, note } => (Some(cause), note),
        _ => (None, None),
    };
    // The tab stays on record until it is closed or another one is opened.
    let changed = tx.execute(
        "UPDATE auto_review
         SET step = ?1, opened_at = ?2, head_commit = COALESCE(?3, head_commit),
             reason = COALESCE(?4, reason), stop_cause = ?5, note = ?6
         WHERE id = ?7 AND step = ?8 AND superseded_at IS NULL",
        params![
            next.step().as_str(),
            claimed.then_some(&now),
            commit,
            reason,
            cause.map(StopCause::as_str),
            note,
            review.id,
            review.step.as_str(),
        ],
    )?;
    if changed == 1 && review.step == AutoReviewStep::Accepting {
        // It is not accepted any more, so it does not wait to be merged either.
        match next {
            NextStep::Stopped { .. } => drop_from_queue(tx, review.item_id, note)?,
            _ => leave_queue(tx, review.item_id, event_note::UNQUEUED_BY_SETTINGS)?,
        };
    }
    if changed == 1
        && let Some(cause) = cause
    {
        let note = note.unwrap_or_default();
        let (kind, note) = match cause {
            StopCause::NotAccepted => (EventKind::AutoDoneFailed, note.to_string()),
            _ => (
                EventKind::AutoReviewStopped,
                cause.template().replace("{}", note),
            ),
        };
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, ?3, ?4)",
            params![review.item_id, now, kind.as_str(), note],
        )?;
    }
    Ok(changed == 1)
}

/// Have an item accepted without a human, now that `review` has approved it.
///
/// It belongs to the verdict: a human who looks at the item must never find it
/// approved and nobody about to accept it. A Reviewer that a human asked for has
/// no Automatic Review, so this begins one.
pub(super) fn accept_next(tx: &Transaction<'_>, review: &ItemReview) -> Result<(), StoreError> {
    let accepting = AutoReviewStep::Accepting.as_str();
    let changed = tx.execute(
        "UPDATE auto_review
         SET step = ?1, opened_at = NULL, stop_cause = NULL, note = NULL,
             head_commit = COALESCE(?2, head_commit)
         WHERE item_id = ?3 AND review_id = ?4 AND superseded_at IS NULL",
        params![accepting, review.commit, review.item_id, review.id],
    )?;
    if changed == 1 {
        return Ok(());
    }
    let now = now_rfc3339();
    tx.execute(
        "UPDATE auto_review SET superseded_at = ?1
         WHERE item_id = ?2 AND superseded_at IS NULL",
        params![now, review.item_id],
    )?;
    tx.execute(
        "INSERT INTO auto_review (item_id, requested_at, step, head_commit, review_id)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![review.item_id, now, accepting, review.commit, review.id],
    )?;
    Ok(())
}

/// End the Automatic Review that has accepted an item without a human, now that it is
/// not going to be merged.
pub(super) fn forget_acceptance(tx: &Transaction<'_>, item_id: i64) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE auto_review SET superseded_at = ?1
         WHERE item_id = ?2 AND step = 'accepting' AND superseded_at IS NULL",
        params![now_rfc3339(), item_id],
    )?;
    Ok(())
}

/// Have an item that has just left the Merge Queue accepted once more, if no human had
/// accepted it: what its Reviewer approved is still approved, unless it has changed.
pub(super) fn accept_again(tx: &Transaction<'_>, item_id: i64) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE auto_review SET opened_at = NULL
         WHERE item_id = ?1 AND step = 'accepting' AND superseded_at IS NULL",
        [item_id],
    )?;
    Ok(())
}

/// Have an item returned for Rework whose merge has just failed, or leave it to the
/// human if that was done often enough. `events` is its history.
///
/// It belongs to the failure: an item in Review must never have a merge that failed
/// for this reason and nobody to go on with it. The Automatic Review that accepted
/// the item is over, so this begins one. It has the approval that did not lead to a
/// merge; nothing else that is returned has one.
///
/// What the agent has reported during that merge needs no review of its own: it hears why the
/// merge failed, and reports again.
pub(super) fn return_next(
    tx: &Transaction<'_>,
    item_id: i64,
    events: &[ItemEvent],
    unmerged: &Unmerged<'_>,
) -> Result<AutoReview, StoreError> {
    let now = now_rfc3339();
    forget_reports(tx, item_id)?;
    tx.execute(
        "UPDATE auto_review SET superseded_at = ?1
         WHERE item_id = ?2 AND superseded_at IS NULL",
        params![now, item_id],
    )?;
    tx.execute(
        "INSERT INTO auto_review (item_id, requested_at, step, head_commit, reason, review_id)
         VALUES (?1, ?2, ?3, ?4, ?5,
                 (SELECT MAX(id) FROM item_review WHERE item_id = ?1 AND state = 'approved'))",
        params![
            item_id,
            now,
            AutoReviewStep::Returning.as_str(),
            unmerged.commit,
            unmerged.reason
        ],
    )?;
    let review = auto_review_by_id(tx, tx.last_insert_rowid())?;
    if automatic_reworks(events) < unmerged.max_rework as usize {
        return Ok(review);
    }
    let why = unmerged.note.trim().lines().next().unwrap_or_default();
    let next = NextStep::Stopped {
        cause: StopCause::ReworkLimit,
        note: Some(&AutoReview::NOT_MERGED.replace("{}", why)),
    };
    step(tx, &review, next, false)?;
    auto_review_by_id(tx, review.id)
}

/// Check that nobody has begun to deal with `item` since Automatic Review set out to
/// return it. If the item has come from another Machine, it was reviewed there, and that one
/// has checked it.
pub(super) fn guard_returning(conn: &Connection, item: &Item) -> Result<(), StoreError> {
    let returning = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM auto_review
                        WHERE item_id = ?1 AND step = 'returning' AND superseded_at IS NULL)
             OR EXISTS (SELECT 1 FROM received_dispatch
                        WHERE item_id = ?1 AND superseded_at IS NULL
                          AND step NOT IN ('not_started', 'ended'))",
        [item.id],
        |row| row.get(0),
    )?;
    if returning {
        Ok(())
    } else {
        Err(StoreError::AutoReviewOver(item.key.clone()))
    }
}

/// Check that nobody has begun to deal with `item` since the Automatic Review `id`
/// set out to accept it, and that it still may. Returns the reviewed commit, and the
/// note that says in the history on what grounds the item is accepted.
pub(super) fn accepted_by(
    tx: &Transaction<'_>,
    item: &Item,
    id: i64,
) -> Result<(Option<String>, String), StoreError> {
    let approved: Option<(Option<String>, Option<String>)> = tx
        .query_row(
            "SELECT a.head_commit, r.reviewer_agent
             FROM auto_review a LEFT JOIN item_review r ON r.id = a.review_id
             WHERE a.id = ?1 AND a.item_id = ?2 AND a.step = 'accepting'
               AND a.superseded_at IS NULL",
            params![id, item.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((commit, reviewer)) = approved else {
        return Err(StoreError::AutoReviewOver(item.key.clone()));
    };
    // One can be added until the last moment, by an agent as well.
    guard_dependencies(tx, item)?;
    let reviewer = reviewer.unwrap_or_default();
    let note = match &commit {
        Some(commit) => Message::new(
            event_note::APPROVED_COMMIT,
            [reviewer, short_commit(commit).to_string()],
        ),
        None => Message::new(event_note::APPROVED, [reviewer]),
    };
    Ok((commit, note.to_string()))
}

/// Cancel the Reviewer that the current Automatic Review of an item started, if
/// it is still to judge it.
fn cancel_its_review(tx: &Transaction<'_>, item_id: i64, note: &str) -> Result<(), StoreError> {
    let now = now_rfc3339();
    let cancelled = tx.execute(
        "UPDATE item_review SET state = 'cancelled', finished_at = ?1, note = ?2
         WHERE state = 'pending' AND id = (
           SELECT review_id FROM auto_review WHERE item_id = ?3 AND superseded_at IS NULL
         )",
        params![now, note, item_id],
    )?;
    if cancelled > 0 {
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, 'review_cancelled', 'review', 'review', ?3)",
            params![item_id, now, note],
        )?;
        mark_own(tx, tx.last_insert_rowid())?;
    }
    Ok(())
}

/// The human does not have to hear of the last approval of an item any more.
fn forget_approval(tx: &Transaction<'_>, item_id: i64) -> Result<(), StoreError> {
    forget_last(tx, item_id, EventKind::ReviewApproved)
}

/// The human does not have to hear any more of the last event of this `kind`.
fn forget_last(tx: &Transaction<'_>, item_id: i64, kind: EventKind) -> Result<(), StoreError> {
    let last: Option<i64> = tx.query_row(
        "SELECT MAX(id) FROM item_event WHERE item_id = ?1 AND kind = ?2",
        params![item_id, kind.as_str()],
        |row| row.get(0),
    )?;
    match last {
        Some(last) => mark_known(tx, last),
        None => Ok(()),
    }
}

/// SQL condition: the Automatic Review `a` is one that stopped because its
/// Reviewer gave no verdict, as in [`AutoReview::gave_up_on`].
pub(super) const WITHOUT_VERDICT: &str =
    "a.step = 'stopped' AND a.stop_cause = 'no_verdict' AND a.superseded_at IS NULL";

/// Take down that an item was reported or moved to Review, together with that: whoever does it may
/// be killed before it has begun the review, see [`Store::due_reviews`].
///
/// What is reported during a merge is counted there instead, see `report_during_merge`.
pub(super) fn review_is_due(tx: &Connection, item_id: i64) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE item SET review_due = 1
         WHERE id = ?1 AND status = 'review'
           AND NOT EXISTS (SELECT 1 FROM item_finalize f
                           WHERE f.item_id = ?1 AND f.state = 'pending')",
        [item_id],
    )?;
    Ok(())
}

/// The review of an item is not due any more: it has begun, there is nothing to begin with, or
/// somebody else deals with the item. `false` if it was not due.
pub(super) fn review_is_not_due(tx: &Connection, item_id: i64) -> Result<bool, StoreError> {
    let changed = tx.execute(
        "UPDATE item SET review_due = 0 WHERE id = ?1 AND review_due",
        [item_id],
    )?;
    Ok(changed == 1)
}

/// End an Automatic Review that has no verdict, could not start or return somebody,
/// could not begin or accept the item, or was about to accept or return it, now that a
/// human has started somebody who sees to that. It does not need them any more.
///
/// That one deals with the item as it is now, and so with what was reported during an earlier
/// merge or after it.
pub(super) fn end_for_human(tx: &Transaction<'_>, item_id: i64) -> Result<(), StoreError> {
    forget_reports(tx, item_id)?;
    review_is_not_due(tx, item_id)?;
    tx.execute(
        &format!(
            "UPDATE auto_review AS a SET superseded_at = ?1
             WHERE a.item_id = ?2 AND a.superseded_at IS NULL
               AND (({WITHOUT_VERDICT}) OR a.step IN ('accepting', 'returning')
                    OR (a.step = 'stopped' AND a.stop_cause IN ('failed', 'not_accepted', 'not_prepared')))"
        ),
        params![now_rfc3339(), item_id],
    )?;
    Ok(())
}

/// See [`Store::start_auto_review`]. One that only says why nobody judges the item may begin
/// beside a merge. What was reported during that still has to be looked at then.
fn begin(
    tx: &Transaction<'_>,
    item_id: i64,
    commit: Option<&str>,
    first: FirstStep<'_>,
) -> Result<AutoReview, StoreError> {
    let (key, status): (String, String) = tx.query_row(
        "SELECT key, status FROM item WHERE id = ?1",
        [item_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let status = status.parse().unwrap_or(Status::Backlog);
    if status != Status::Review {
        return Err(StoreError::ItemNotInReview(status));
    }
    if pending_finalize(tx, item_id)?.is_none() {
        forget_reports(tx, item_id)?;
    } else if !matches!(first, FirstStep::Stopped { .. }) {
        return Err(StoreError::PendingFinalizeBlocksReview(key));
    }
    review_is_not_due(tx, item_id)?;
    let now = now_rfc3339();
    cancel_its_review(tx, item_id, event_note::REPORTED_AGAIN)?;
    leave_queue(tx, item_id, event_note::REPORTED_AGAIN)?;
    // It was about something else.
    forget_approval(tx, item_id)?;
    tx.execute(
        "UPDATE auto_review SET superseded_at = ?1
         WHERE item_id = ?2 AND superseded_at IS NULL",
        params![now, item_id],
    )?;
    tx.execute(
        "INSERT INTO auto_review (item_id, requested_at, head_commit) VALUES (?1, ?2, ?3)",
        params![item_id, now, commit],
    )?;
    let id = tx.last_insert_rowid();
    let review = auto_review_by_id(tx, id)?;
    match first {
        FirstStep::Checking { commit } => {
            request_check(tx, item_id, commit)?;
        }
        FirstStep::Asking => {
            end_checks(tx, item_id, "there are no checks any more")?;
            step(tx, &review, NextStep::Asking, false)?;
        }
        FirstStep::Stopped { cause, note } => {
            let next = NextStep::Stopped { cause, note };
            step(tx, &review, next, false)?;
        }
    }
    auto_review_by_id(tx, id)
}

impl Store {
    /// Begin the Automatic Review of an item in Review, whose checkout is at
    /// `commit`.
    ///
    /// It takes the place of the current one, whose Reviewer would judge
    /// something outdated and is therefore cancelled. All of that is one
    /// transaction, or another process could go on with it by the results of
    /// earlier checks.
    ///
    /// Nothing begins beside a Finalizer, which has the checkout for itself
    /// ([`StoreError::PendingFinalizeBlocksReview`]), nor for an item that has left Review
    /// ([`StoreError::ItemNotInReview`]).
    pub fn start_auto_review(
        &mut self,
        item_id: i64,
        commit: Option<&str>,
        first: FirstStep<'_>,
    ) -> Result<AutoReview, StoreError> {
        let tx = self.write_tx()?;
        let review = begin(&tx, item_id, commit, first)?;
        tx.commit()?;
        Ok(review)
    }

    /// The same for an item whose review is due, see [`Self::due_reviews`].
    ///
    /// `None` if it is not due any more. Of all processes that come across it, one begins the
    /// review.
    pub fn start_due_review(
        &mut self,
        item_id: i64,
        commit: Option<&str>,
        first: FirstStep<'_>,
    ) -> Result<Option<AutoReview>, StoreError> {
        let tx = self.write_tx()?;
        if !review_is_not_due(&tx, item_id)? {
            return Ok(None);
        }
        let review = begin(&tx, item_id, commit, first)?;
        tx.commit()?;
        Ok(Some(review))
    }

    /// The items that were reported or moved to Review while nobody has begun to review them yet:
    /// their keys and ids. Usually the process that did that is about to begin. It may also have
    /// been killed, or the review has to wait until the Finalizer of a merge that is over has left
    /// the checkout.
    pub fn due_reviews(&self, board_id: i64) -> Result<Vec<(String, i64)>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT key, id FROM item
             WHERE board_id = ?1 AND review_due AND status = 'review' AND archived_at IS NULL
             ORDER BY id",
        )?;
        let rows = stmt.query_map([board_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Have the review of an item begin later, or as soon as another process comes across it.
    pub fn review_is_due(&self, item_id: i64) -> Result<(), StoreError> {
        review_is_due(&self.conn, item_id)
    }

    /// Nothing is left to begin with for an item whose review was due.
    pub fn settle_due_review(&self, item_id: i64) -> Result<(), StoreError> {
        review_is_not_due(&self.conn, item_id)?;
        Ok(())
    }

    /// The same for what the agent has reported during the `merge`, which is over. The human
    /// need not hear that it failed: it is not the last word on the item.
    ///
    /// `None` if that is out of date. Of all processes that come across the report, one begins
    /// the review.
    pub fn start_reported_review(
        &mut self,
        merge: &ItemFinalize,
        commit: Option<&str>,
        first: FirstStep<'_>,
    ) -> Result<Option<AutoReview>, StoreError> {
        let tx = self.write_tx()?;
        let taken = tx.execute(
            &format!(
                "UPDATE item_finalize AS f SET reports = 0
                 WHERE f.id = ?1 AND {REPORTED_MEANWHILE}"
            ),
            [merge.id],
        )?;
        if taken == 0 {
            return Ok(None);
        }
        for failure in [EventKind::FinalizeFailed, EventKind::FinalizeAborted] {
            forget_last(&tx, merge.item_id, failure)?;
        }
        let review = begin(&tx, merge.item_id, commit, first)?;
        tx.commit()?;
        Ok(Some(review))
    }

    /// Go on from the step `review` was seen in.
    ///
    /// With `claimed`, the calling process does the next step itself, so no
    /// other one sets out to.
    pub fn step_auto_review(
        &mut self,
        review: &AutoReview,
        next: NextStep<'_>,
        claimed: bool,
    ) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let changed = step(&tx, review, next, claimed)?;
        tx.commit()?;
        Ok(changed)
    }

    /// Cancel the Reviewer that `review` waits for, whose agent of this `kind` has used up its
    /// quota, and have the calling process start another one. The human need not hear of it.
    ///
    /// `false` if that is out of date: the Reviewer has given its verdict after all, or somebody
    /// else goes on with the item.
    pub fn ask_another_reviewer(
        &mut self,
        review: &AutoReview,
        kind: &str,
    ) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let is_judged: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM item_review
                            WHERE id = ?1 AND state IN ('approved', 'rejected'))",
            [review.review_id],
            |row| row.get(0),
        )?;
        if is_judged || !step(&tx, review, NextStep::Asking, true)? {
            return Ok(false);
        }
        let note = Message::new(event_note::QUOTA_USED_UP, [kind.to_string()]);
        cancel_its_review(&tx, review.item_id, &note.to_string())?;
        tx.commit()?;
        Ok(true)
    }

    /// Have the configured Reviewer review once more after it stopped without a verdict and its
    /// quota is there again. The human need not hear of it, and it is done once at most.
    ///
    /// `false` if that is out of date: the Reviewer has given its verdict after all, somebody
    /// else goes on with the item, or it has already been asked once more.
    pub fn ask_same_reviewer_again(&mut self, review: &AutoReview) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let is_judged: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM item_review
                            WHERE id = ?1 AND state IN ('approved', 'rejected'))",
            [review.review_id],
            |row| row.get(0),
        )?;
        if is_judged {
            return Ok(false);
        }
        let now = now_rfc3339();
        let changed = tx.execute(
            "UPDATE auto_review
             SET step = 'asking', opened_at = ?1, stop_cause = NULL, note = NULL,
                 quota_retried = 1
             WHERE id = ?2 AND step = 'checking_quota' AND superseded_at IS NULL
               AND quota_retried = 0",
            params![now, review.id],
        )?;
        if changed != 1 {
            return Ok(false);
        }
        cancel_its_review(&tx, review.item_id, event_note::REVIEW_CANCELLED)?;
        tx.commit()?;
        Ok(true)
    }

    /// Leave an item to the human if they have begun to deal with it: they accept
    /// it, or have started a Reviewer themselves.
    pub fn leave_to_human(&self, review: &AutoReview) -> Result<bool, StoreError> {
        let left = self.conn.execute(
            "UPDATE auto_review SET superseded_at = ?1
             WHERE id = ?2 AND superseded_at IS NULL
               AND (EXISTS (SELECT 1 FROM item_finalize f
                            WHERE f.item_id = auto_review.item_id AND f.state = 'pending')
                    OR EXISTS (SELECT 1 FROM item_review r
                               WHERE r.item_id = auto_review.item_id AND r.state = 'pending'
                                 AND r.id IS NOT auto_review.review_id))",
            params![now_rfc3339(), review.id],
        )?;
        Ok(left == 1)
    }

    /// Move an approved item from Review to Done for the Automatic Review `id`.
    /// Where a Finalizer is to do that, see [`Store::start_finalize`].
    pub fn accept_reviewed(
        &mut self,
        board_id: i64,
        key: &str,
        id: i64,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let (_, note) = accepted_by(&tx, &item, id)?;
        // Of a human, who wants to know more.
        if pending_review(&tx, item.id)?.is_some() {
            return Err(StoreError::AutoReviewOver(item.key.clone()));
        }
        move_reviewed(&tx, &item, &note)?;
        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    /// Refuse to have `item` accepted without a human while it has open blockers.
    pub fn guard_dependencies(&self, item: &Item) -> Result<(), StoreError> {
        guard_dependencies(&self.conn, item)
    }

    /// Refuse to return `item` without a human who has begun to deal with it.
    pub fn guard_returning(&self, item: &Item) -> Result<(), StoreError> {
        guard_returning(&self.conn, item)
    }

    /// Whether the Automatic Review `id` is still to accept its item.
    pub fn is_accepting(&self, id: i64) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM auto_review
                            WHERE id = ?1 AND step = 'accepting' AND superseded_at IS NULL)",
            [id],
            |row| row.get(0),
        )?)
    }

    /// Leave an item to the human who has cancelled its review, or to whoever goes
    /// on with it.
    pub fn end_auto_review(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE auto_review SET superseded_at = ?1 WHERE id = ?2 AND superseded_at IS NULL",
            params![now_rfc3339(), id],
        )?;
        Ok(())
    }

    /// A Reviewer that seemed to have given up has a verdict after all. `false` if the
    /// Automatic Review did not stop for the lack of one.
    ///
    /// For any other cause, some process has seen that verdict already, and this
    /// one would only stop once more.
    pub fn resume_auto_review(&self, review_id: i64) -> Result<bool, StoreError> {
        let resumed = self.conn.execute(
            &format!(
                "UPDATE auto_review AS a
                 SET step = 'reviewing', stop_cause = NULL, note = NULL
                 WHERE a.review_id = ?1 AND {WITHOUT_VERDICT}"
            ),
            [review_id],
        )?;
        Ok(resumed == 1)
    }

    /// A human goes on with an item whose Reviewer has given up, or which was about
    /// to be accepted or returned without them. What the Reviewer says from now on
    /// comes too late, and nobody else accepts or returns the item.
    ///
    /// Without a verdict, the Automatic Review stays as it is: it needs the human
    /// until they have done what they set out to.
    ///
    /// Once a Finalizer is on record, the item is accepted and only cancelling that
    /// helps, so nothing changes. If its agent then does not start, it is still the
    /// Automatic Review that tells the human.
    pub fn take_over_review(&mut self, item_id: i64) -> Result<TakeOver, StoreError> {
        let tx = self.write_tx()?;
        if let Some(finalize) = pending_finalize(&tx, item_id)? {
            let finalizer = finalize.agent;
            return Ok(TakeOver::Merging { finalizer });
        }
        if blocking_review(&tx, item_id)?.is_none() {
            cancel_its_review(&tx, item_id, event_note::TAKEN_OVER)?;
        }
        let taken_over = tx.execute(
            "UPDATE auto_review SET step = 'approved', opened_at = NULL
             WHERE item_id = ?1 AND step = 'accepting' AND superseded_at IS NULL",
            [item_id],
        )? == 1;
        if taken_over {
            leave_queue(&tx, item_id, event_note::UNQUEUED_BY_HUMAN)?;
            // Otherwise they would be told to accept what they are dealing with.
            forget_approval(&tx, item_id)?;
        }
        let kept = tx.execute(
            "UPDATE auto_review SET superseded_at = ?1
             WHERE item_id = ?2 AND step = 'returning' AND superseded_at IS NULL",
            params![now_rfc3339(), item_id],
        )? == 1;
        if kept {
            // Nor of what it was to be returned for.
            tx.execute(
                "UPDATE item_event SET announced_at = at
                 WHERE item_id = ?1 AND announced_at IS NULL",
                [item_id],
            )?;
        }
        tx.commit()?;
        Ok(if taken_over {
            TakeOver::Acceptance
        } else if kept {
            TakeOver::Rework
        } else {
            TakeOver::Nothing
        })
    }

    /// Get to be the only process that sets out to do the step.
    pub fn claim_auto_review(&self, review: &AutoReview) -> Result<bool, StoreError> {
        let claimed = self.conn.execute(
            "UPDATE auto_review SET opened_at = ?1
             WHERE id = ?2 AND step = ?3 AND opened_at IS NULL AND superseded_at IS NULL",
            params![now_rfc3339(), review.id, review.step.as_str()],
        )?;
        Ok(claimed == 1)
    }

    /// Give a claimed step back, because no tab could be opened.
    pub fn release_auto_review(&self, review: &AutoReview) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE auto_review
             SET opened_at = NULL, workspace_id = NULL, tab_id = NULL, herdr_socket = NULL
             WHERE id = ?1 AND step = ?2",
            params![review.id, review.step.as_str()],
        )?;
        Ok(())
    }

    /// Give a claimed step back to the next sync while `config.toml` cannot be read,
    /// keeping the tab on record so that the next attempt closes it.
    pub fn unclaim_auto_review(&self, review: &AutoReview) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE auto_review SET opened_at = NULL
             WHERE id = ?1 AND step = ?2 AND opened_at IS NOT NULL AND superseded_at IS NULL",
            params![review.id, review.step.as_str()],
        )?;
        Ok(())
    }

    pub fn set_auto_review_tab(
        &self,
        id: i64,
        workspace_id: &str,
        tab_id: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE auto_review SET workspace_id = ?1, tab_id = ?2, herdr_socket = ?3
             WHERE id = ?4",
            params![workspace_id, tab_id, this_server(), id],
        )?;
        Ok(())
    }

    /// Whether the tab of an Automatic Review is one of this Herdr session.
    pub fn auto_review_tab_is_here(&self, id: i64) -> Result<bool, StoreError> {
        let here = round_on_this_server(TAB_SERVER);
        Ok(self.conn.query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM auto_review a JOIN item i ON i.id = a.item_id
                                WHERE a.id = ?1 AND {here})"
            ),
            params![id, this_server()],
            |row| row.get(0),
        )?)
    }

    /// Forget a tab after it was closed (or was already gone).
    pub fn clear_auto_review_tab(&self, id: i64) -> Result<(), StoreError> {
        self.conn
            .execute("UPDATE auto_review SET tab_id = NULL WHERE id = ?1", [id])?;
        Ok(())
    }

    /// The Automatic Review of the item's current visit to Review.
    pub fn current_auto_review(&self, item_id: i64) -> Result<Option<AutoReview>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM auto_review a
                     WHERE a.item_id = ?1 AND a.superseded_at IS NULL"
                ),
                [item_id],
                map_auto_review,
            )
            .optional()?)
    }

    /// [`Store::current_auto_review`] of every item on a board, by item id,
    /// whichever Herdr session its agent runs in.
    pub fn current_auto_reviews(
        &self,
        board_id: i64,
    ) -> Result<HashMap<i64, AutoReview>, StoreError> {
        let reviews = self.auto_reviews_where(board_id, None, "a.superseded_at IS NULL")?;
        Ok(reviews
            .into_iter()
            .map(|(_, review)| (review.item_id, review))
            .collect())
    }

    /// Those that something is still to be done for, with the keys of their items and the
    /// Herdr session that has to do it, if that is another one than this.
    ///
    /// One that has stopped without a verdict is among them as soon as there is one: whoever
    /// recorded it may have been killed before it could go on.
    pub fn open_auto_reviews(
        &self,
        board_id: i64,
    ) -> Result<Vec<(String, AutoReview, Option<String>)>, StoreError> {
        let server = round_server(REVIEWER_SERVER);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT i.key, {COLUMNS}, {server} AS server FROM auto_review a
             JOIN item i ON i.id = a.item_id
             WHERE i.board_id = ?1 AND a.superseded_at IS NULL
               AND i.archived_at IS NULL AND i.status = 'review'
               AND (a.step NOT IN ('approved', 'stopped')
                    OR ({WITHOUT_VERDICT}
                        AND EXISTS (SELECT 1 FROM item_review r
                                    WHERE r.id = a.review_id
                                      AND r.state IN ('approved', 'rejected'))))
             ORDER BY a.id"
        ))?;
        let rows = stmt.query_map([board_id], |row| {
            Ok((row.get("key")?, map_auto_review(row)?, other_server(row)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Those with a tab in this Herdr session whose step is done. One that stopped
    /// may show there why, which is of use until the item leaves Review or the
    /// board.
    pub fn auto_reviews_with_unused_tabs(
        &self,
        board_id: i64,
    ) -> Result<Vec<AutoReview>, StoreError> {
        let reviews = self.auto_reviews_where(
            board_id,
            Some(TAB_SERVER),
            "a.tab_id IS NOT NULL
             AND (a.step IN ('reviewing', 'approved')
                  OR (a.step = 'accepting'
                      AND EXISTS (SELECT 1 FROM item_finalize f
                                  WHERE f.item_id = i.id AND f.state = 'queued'))
                  OR a.superseded_at IS NOT NULL OR i.archived_at IS NOT NULL)",
        )?;
        Ok(reviews.into_iter().map(|(_, review)| review).collect())
    }

    /// With a `server`, which is SQL, only those for which it is this one.
    fn auto_reviews_where(
        &self,
        board_id: i64,
        server: Option<&str>,
        condition: &str,
    ) -> Result<Vec<(String, AutoReview)>, StoreError> {
        let here = round_on_this_server(server.unwrap_or("NULL"));
        let mut stmt = self.conn.prepare(&format!(
            "SELECT i.key, {COLUMNS} FROM auto_review a
             JOIN item i ON i.id = a.item_id
             WHERE i.board_id = ?1 AND ({condition}) AND (?2 IS NULL OR {here})
             ORDER BY a.id"
        ))?;
        let server = server.map(|_| this_server());
        let rows = stmt.query_map(params![board_id, server], |row| {
            Ok((row.get("key")?, map_auto_review(row)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The commit an item was last returned at, unless a human has started it
    /// anew since. As for [`crate::domain::automatic_reworks`], moving it does not
    /// count as that.
    pub fn last_rework_commit(&self, item_id: i64) -> Result<Option<String>, StoreError> {
        let [human, automatic] = [ReworkBy::Human, ReworkBy::AutomaticReview];
        let commit = self
            .conn
            .query_row(
                "SELECT json_extract(payload_json, '$.commit') FROM item_event
                 WHERE item_id = ?1
                   AND (kind IN (?2, ?3) OR (kind = ?4 AND to_status = 'in_progress'))
                 ORDER BY id DESC LIMIT 1",
                params![
                    item_id,
                    human.event_kind().as_str(),
                    automatic.event_kind().as_str(),
                    EventKind::Started.as_str()
                ],
                |row| row.get(0),
            )
            .optional()?;
        Ok(commit.flatten())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{
        Automation, Board, CheckState, FinalizeState, ReviewState, ReviewVerdict, Shortage,
        automatic_acceptance,
    };
    use crate::store::sqlite::test_support::*;
    use crate::store::{EntryVerdicts, NewAgentLink, NewFinalize, NewReview, NewRework};

    const CHECKING: FirstStep = FirstStep::Checking { commit: None };

    fn in_review() -> (Store, Board, Item) {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "work");
        (store, board, item)
    }

    /// The other session that has to go on with the only open one.
    fn up_to(store: &Store, board_id: i64) -> Option<String> {
        let mut open = store.open_auto_reviews(board_id).unwrap();
        assert_eq!(open.len(), 1);
        open.remove(0).2
    }

    fn current(store: &Store, item: &Item) -> AutoReview {
        store.current_auto_review(item.id).unwrap().expect("one")
    }

    #[test]
    fn a_step_is_only_left_once_and_done_by_one_process() {
        let (mut store, board, item) = in_review();
        let first = store
            .start_auto_review(item.id, Some("abc"), CHECKING)
            .unwrap();
        assert_eq!(first.step, AutoReviewStep::Checking);
        assert!(!first.is_waiting(), "the check round has its own tab");

        assert!(
            store
                .step_auto_review(&first, NextStep::Asking, false)
                .unwrap()
        );
        assert!(
            !store
                .step_auto_review(&first, NextStep::Asking, false)
                .unwrap()
        );
        let asking = current(&store, &item);
        assert!(asking.is_waiting());
        assert!(store.claim_auto_review(&asking).unwrap());
        assert!(!store.claim_auto_review(&asking).unwrap());
        store.release_auto_review(&asking).unwrap();
        assert!(store.claim_auto_review(&asking).unwrap());
        store
            .set_auto_review_tab(asking.id, "w9", Some("w9:t2"))
            .unwrap();
        assert!(
            store
                .auto_reviews_with_unused_tabs(board.id)
                .unwrap()
                .is_empty()
        );

        let review = start_test_review_for(&mut store, board.id, &item.key, Some(asking.id));
        assert!(!store.leave_to_human(&asking).unwrap(), "it is its own");
        let next = NextStep::Reviewing {
            commit: Some("def"),
        };
        assert!(store.step_auto_review(&asking, next, false).unwrap());
        let reviewing = current(&store, &item);
        assert_eq!(reviewing.review_id, Some(review.id));
        assert_eq!(reviewing.commit.as_deref(), Some("def"));
        assert_eq!(
            store.auto_reviews_with_unused_tabs(board.id).unwrap().len(),
            1
        );
        store.clear_auto_review_tab(reviewing.id).unwrap();

        // Ready to be claimed again, for the next step.
        let next = NextStep::Returning {
            reason: "no tests",
            commit: None,
        };
        assert!(store.step_auto_review(&reviewing, next, false).unwrap());
        let returning = current(&store, &item);
        assert!(returning.is_waiting());
        assert_eq!(returning.reason.as_deref(), Some("no tests"));
    }

    #[test]
    fn a_stop_is_recorded_with_its_reason() {
        let (mut store, board, item) = in_review();
        let review = store.start_auto_review(item.id, None, CHECKING).unwrap();
        let next = NextStep::Stopped {
            cause: StopCause::NoCheckResult,
            note: Some("their tab never ran them"),
        };
        assert!(store.step_auto_review(&review, next, false).unwrap());
        let stopped = current(&store, &item);
        let why = "the DoD checks have no result: their tab never ran them";
        assert_eq!(stopped.stopped_because(), why);
        let events = store.events_for_item(item.id).unwrap();
        let last = events.last().unwrap();
        assert!(last.is(EventKind::AutoReviewStopped));
        assert_eq!(last.note.as_deref(), Some(why));

        assert!(store.open_auto_reviews(board.id).unwrap().is_empty());
        assert!(!store.step_auto_review(&review, next, false).unwrap());
        assert_eq!(store.events_for_item(item.id).unwrap().len(), events.len());
    }

    #[test]
    fn another_session_shows_it_and_leaves_it_alone() {
        let (mut store, board, item) = in_review();
        let review = store.start_auto_review(item.id, None, CHECKING).unwrap();
        store
            .set_auto_review_tab(review.id, "w9", Some("w9:t2"))
            .unwrap();
        run_in_another_session(&store, item.id);
        assert_eq!(up_to(&store, board.id).as_deref(), ELSEWHERE);
        let shown = store.current_auto_reviews(board.id).unwrap();
        assert_eq!(shown[&item.id].step, AutoReviewStep::Checking);

        for step in [NextStep::Asking, NextStep::Approved] {
            let review = current(&store, &item);
            assert!(store.step_auto_review(&review, step, false).unwrap());
        }
        let unused = store.auto_reviews_with_unused_tabs(board.id).unwrap();
        assert!(unused.is_empty(), "that tab is somebody else's");
    }

    #[test]
    fn a_tab_is_only_closed_in_the_session_that_has_it() {
        for (link, round, is_here) in whereabouts() {
            let (mut store, board, item) = in_review();
            let review = store.start_auto_review(item.id, None, CHECKING).unwrap();
            store
                .set_auto_review_tab(review.id, "w9", Some("w9:t2"))
                .unwrap();
            link_in_session(&store, item.id, link.as_deref());
            rounds_in_session(&store, item.id, round.as_deref());
            let known = store.auto_review_tab_is_here(review.id).unwrap();
            assert_eq!(known, is_here, "{link:?} {round:?}");
            store
                .move_item(board.id, &item.key, Status::InProgress)
                .unwrap();
            let unused = store.auto_reviews_with_unused_tabs(board.id).unwrap();
            assert_eq!(!unused.is_empty(), is_here, "{link:?} {round:?}");
        }
    }

    /// Only the session of the Reviewer can tell whether it is still there. What
    /// follows from its verdict is up to the session of the item.
    #[test]
    fn a_reviewer_is_waited_for_in_its_own_session() {
        for (link, round, is_here) in whereabouts() {
            let (mut store, board, item) = in_review();
            let asking = store
                .start_auto_review(item.id, None, FirstStep::Asking)
                .unwrap();
            start_test_review_for(&mut store, board.id, &item.key, Some(asking.id));
            let next = NextStep::Reviewing { commit: None };
            assert!(store.step_auto_review(&asking, next, true).unwrap());
            link_in_session(&store, item.id, link.as_deref());
            rounds_in_session(&store, item.id, round.as_deref());
            let elsewhere = up_to(&store, board.id);
            assert_eq!(elsewhere.is_none(), is_here, "{link:?} {round:?}");

            let rejected = ReviewVerdict::Rejected;
            let (note, entries) = (Some("no tests"), EntryVerdicts::default());
            store
                .finish_review(
                    board.id,
                    &item.key,
                    rejected,
                    note,
                    "secret-token",
                    false,
                    entries,
                )
                .unwrap();
            let elsewhere = up_to(&store, board.id);
            let item_is_here = link.as_deref() != ELSEWHERE;
            assert_eq!(elsewhere.is_none(), item_is_here, "{link:?} {round:?}");
        }
    }

    /// Automatic Review stopped for `cause` while its Reviewer, whose round is
    /// returned, still has to judge the item.
    fn stopped(store: &mut Store, board: &Board, item: &Item, cause: StopCause) -> ItemReview {
        let asking = FirstStep::Asking;
        let review = store.start_auto_review(item.id, None, asking).unwrap();
        let round = start_test_review_for(store, board.id, &item.key, Some(review.id));
        let next = NextStep::Stopped { cause, note: None };
        assert!(store.step_auto_review(&review, next, false).unwrap());
        round
    }

    /// The Reviewer has stopped, and somebody finds out whether its quota is used up.
    fn checking_quota(store: &mut Store, board: &Board, item: &Item) -> (AutoReview, ItemReview) {
        let asking = FirstStep::Asking;
        let asking = store.start_auto_review(item.id, None, asking).unwrap();
        let round = start_test_review_for(store, board.id, &item.key, Some(asking.id));
        for (step, next) in [
            (asking.step, NextStep::Reviewing { commit: None }),
            (AutoReviewStep::Reviewing, NextStep::CheckingQuota),
        ] {
            let review = current(store, item);
            assert_eq!(review.step, step);
            assert!(store.step_auto_review(&review, next, false).unwrap());
        }
        (current(store, item), round)
    }

    #[test]
    fn a_reviewer_without_quota_is_cancelled_for_another_one_that_the_human_need_not_hear_of() {
        let (mut store, board, item) = in_review();
        let (review, round) = checking_quota(&mut store, &board, &item);
        assert!(review.is_waiting());
        let by = Automation {
            review: true,
            facilitator: false,
        };
        assert!(store.your_turns(board.id, by).unwrap().is_empty());

        assert!(store.ask_another_reviewer(&review, "codex").unwrap());

        let round = store.review_by_id(round.id).unwrap().unwrap();
        assert_eq!(round.state, ReviewState::Cancelled);
        let why = "codex had used up its quota before a verdict";
        assert_eq!(round.note.as_deref(), Some(why));
        let events = store.events_for_item(item.id).unwrap();
        let last = events.last().unwrap();
        assert!(last.is(EventKind::ReviewCancelled));
        assert_eq!(last.note.as_deref(), Some(why));
        assert!(store.undecided_turns(board.id, by).unwrap().is_empty());
        assert!(store.your_turns(board.id, by).unwrap().is_empty());
        let asking = current(&store, &item);
        assert_eq!(asking.step, AutoReviewStep::Asking);
        assert!(!asking.is_waiting(), "the same process starts it");
        assert!(!store.ask_another_reviewer(&review, "codex").unwrap());
    }

    #[test]
    fn the_same_reviewer_is_asked_once_more_and_only_once() {
        let (mut store, board, item) = in_review();
        let (review, round) = checking_quota(&mut store, &board, &item);
        assert!(store.ask_same_reviewer_again(&review).unwrap());

        let round = store.review_by_id(round.id).unwrap().unwrap();
        assert_eq!(round.state, ReviewState::Cancelled);
        assert_eq!(round.note.as_deref(), Some(event_note::REVIEW_CANCELLED));
        let events = store.events_for_item(item.id).unwrap();
        let last = events.last().unwrap();
        assert!(last.is(EventKind::ReviewCancelled));
        assert_eq!(last.note.as_deref(), Some(event_note::REVIEW_CANCELLED));
        let asking = current(&store, &item);
        assert_eq!(asking.step, AutoReviewStep::Asking);
        assert!(asking.quota_retried);
        assert!(!asking.is_waiting(), "the same process starts it");
        assert!(!store.ask_same_reviewer_again(&review).unwrap());
    }

    #[test]
    fn a_verdict_or_a_human_is_faster_than_asking_the_same_reviewer_again() {
        for is_judged in [true, false] {
            let (mut store, board, item) = in_review();
            let (review, round) = checking_quota(&mut store, &board, &item);
            if is_judged {
                let (reject, entries) = (ReviewVerdict::Rejected, EntryVerdicts::default());
                let (key, token) = (&item.key, "secret-token");
                store
                    .finish_review(board.id, key, reject, None, token, false, entries)
                    .unwrap();
            } else {
                store.end_auto_review(review.id).unwrap();
            }
            let before = store.review_by_id(round.id).unwrap().unwrap().state;
            assert!(!store.ask_same_reviewer_again(&review).unwrap());
            let after = store.review_by_id(round.id).unwrap().unwrap().state;
            assert_eq!(after, before);
        }
    }

    #[test]
    fn a_verdict_or_a_human_is_faster_than_the_check_of_the_quota() {
        for is_judged in [true, false] {
            let (mut store, board, item) = in_review();
            let (review, round) = checking_quota(&mut store, &board, &item);
            if is_judged {
                let (reject, entries) = (ReviewVerdict::Rejected, EntryVerdicts::default());
                let (key, token) = (&item.key, "secret-token");
                store
                    .finish_review(board.id, key, reject, None, token, false, entries)
                    .unwrap();
            } else {
                store.end_auto_review(review.id).unwrap();
            }
            let before = store.review_by_id(round.id).unwrap().unwrap().state;
            assert!(!store.ask_another_reviewer(&review, "codex").unwrap());
            let after = store.review_by_id(round.id).unwrap().unwrap().state;
            assert_eq!(after, before);
        }
    }

    #[test]
    fn a_fallback_is_recorded_with_its_reason_and_nothing_else_about_the_account() {
        let (mut store, board, item) = in_review();
        let shortage = Shortage {
            agent_kind: "codex".to_string(),
            used_up: false,
            used_percent: Some(93),
            window_minutes: Some(300),
            resets_at: Some("2026-12-31T13:52:50Z".to_string()),
        };
        let round = store.start_review(NewReview {
            board_id: board.id,
            key: &item.key,
            reviewer_agent: "review-s-1",
            agent_kind: "pi",
            instead_of: Some(&shortage),
            reviewer_pane: None,
            reviewer_workspace: None,
            reviewer_tab: None,
            token: "secret-token",
            base_ref: None,
            head_ref: None,
            commit: None,
            auto_review: None,
            settled: &[],
        });
        let round = round.unwrap();
        assert_eq!(round.agent_kind.as_deref(), Some("pi"));
        assert_eq!(round.instead_of, Some(shortage));
        let json: String = store
            .conn
            .query_row("SELECT instead_of_json FROM item_review", [], |row| {
                row.get(0)
            })
            .unwrap();
        let expected = "{\"agent_kind\":\"codex\",\"used_up\":false,\"used_percent\":93,\
                        \"window_minutes\":300,\"resets_at\":\"2026-12-31T13:52:50Z\"}";
        assert_eq!(json, expected);
        let events = store.events_for_item(item.id).unwrap();
        assert_eq!(
            events.last().unwrap().note.as_deref(),
            Some(
                "reviewer review-s-1 is pi, because codex has used 93% of its 5-hour quota, \
                 which is renewed at 2026-12-31T13:52:50Z"
            )
        );
    }

    #[test]
    fn a_verdict_only_resumes_what_stopped_without_one() {
        for cause in StopCause::ALL {
            let (mut store, board, item) = in_review();
            let round = stopped(&mut store, &board, &item, cause);
            let resumed = cause == StopCause::NoVerdict;
            assert_eq!(store.resume_auto_review(round.id).unwrap(), resumed);
            assert!(!store.resume_auto_review(round.id).unwrap(), "only once");

            let step = current(&store, &item).step;
            assert_eq!(step == AutoReviewStep::Reviewing, resumed, "{cause:?}");
        }
    }

    /// Whoever has recorded the verdict may have been killed before it could go on.
    #[test]
    fn a_late_verdict_is_something_to_go_on_with() {
        for cause in StopCause::ALL {
            let (mut store, board, item) = in_review();
            stopped(&mut store, &board, &item, cause);
            assert!(store.open_auto_reviews(board.id).unwrap().is_empty());

            approve(&mut store, &board, &item, false);
            let open = store.open_auto_reviews(board.id).unwrap().len();
            assert_eq!(open == 1, cause == StopCause::NoVerdict, "{cause:?}");
        }
    }

    /// The item is being merged, and its agent has reported once more.
    fn reported_while_merging() -> (Store, Board, Item) {
        let (mut store, board, item) = in_review();
        assert!(!store.report_during_merge(item.id).unwrap(), "not yet");
        start_test_finalize(&mut store, board.id, &item.key);
        let (key, pane) = (&item.key, Some("w9:p1"));
        store
            .report_completion(board.id, key, "more", pane)
            .unwrap();
        (store, board, item)
    }

    fn fail_merge(store: &mut Store, board: &Board, item: &Item) {
        let failed = store.fail_finalize(board.id, &item.key, "finalize-token", None);
        failed.unwrap();
    }

    fn reports(store: &Store, board: &Board) -> Vec<ItemFinalize> {
        let reports = store.reports_after_merge(board.id).unwrap();
        reports.into_iter().map(|(_, merge, _)| merge).collect()
    }

    #[test]
    fn no_review_begins_beside_a_merge() {
        let (mut store, board, item) = reported_while_merging();
        for first in [CHECKING, FirstStep::Asking] {
            let refused = store.start_auto_review(item.id, None, first);
            let refused = refused.expect_err("its Finalizer is at work");
            assert!(
                matches!(refused, StoreError::PendingFinalizeBlocksReview(key) if key == "S-1")
            );
        }
        assert!(store.current_auto_review(item.id).unwrap().is_none());
        assert!(store.current_check(item.id).unwrap().is_none());

        // One that only says what is wrong does not touch the checkout.
        let (cause, note) = (StopCause::NotPrepared, None);
        let first = FirstStep::Stopped { cause, note };
        store.start_auto_review(item.id, None, first).unwrap();
        assert!(reports(&store, &board).is_empty(), "it is being merged");
        fail_merge(&mut store, &board, &item);
        assert_eq!(reports(&store, &board).len(), 1, "it is not forgotten");
    }

    /// Its merge may have ended between the report and the review that it asks for.
    #[test]
    fn no_review_begins_for_an_item_that_is_done() {
        let (mut store, board, item) = reported_while_merging();
        let done = store.finish_finalize(board.id, &item.key, "finalize-token", None, None);
        done.unwrap();
        for first in [CHECKING, FirstStep::Asking] {
            let refused = store.start_auto_review(item.id, None, first).unwrap_err();
            let is_over = matches!(refused, StoreError::ItemNotInReview(Status::Done));
            assert!(is_over, "{refused}");
        }
        assert!(store.current_auto_review(item.id).unwrap().is_none());
    }

    #[test]
    fn what_was_reported_during_a_merge_is_reviewed_once() {
        let (mut store, board, item) = reported_while_merging();
        fail_merge(&mut store, &board, &item);
        let merge = reports(&store, &board).remove(0);

        let begin = |store: &mut Store| {
            let begun = store.start_reported_review(&merge, Some("def"), CHECKING);
            begun.unwrap()
        };
        let begun = begin(&mut store).expect("a review");
        assert_eq!(begun.commit.as_deref(), Some("def"));
        assert!(begin(&mut store).is_none(), "another process was first");
        assert_eq!(current(&store, &item).id, begun.id);
        assert!(reports(&store, &board).is_empty());
    }

    /// They deal with the item as it is now, or nobody does any more.
    #[test]
    fn what_was_reported_during_a_merge_is_forgotten_once_somebody_deals_with_the_item() {
        type Act = fn(&mut Store, &Board, &Item);
        let acts: [(&str, Act); 5] = [
            ("nothing new", |store, board, _| {
                let merge = reports(store, board).remove(0);
                store.settle_report(merge.id).unwrap();
            }),
            ("merge", |store, board, item| {
                start_test_finalize(store, board.id, &item.key);
                fail_merge(store, board, item);
            }),
            ("review", |store, board, item| {
                start_test_review(store, board.id, &item.key);
            }),
            ("report again", |store, _, item| {
                let review = store.start_auto_review(item.id, None, CHECKING);
                review.unwrap();
            }),
            ("take back", |store, board, item| {
                let to = [Status::InProgress, Status::Review];
                for status in to {
                    store.move_item(board.id, &item.key, status).unwrap();
                }
            }),
        ];
        for (what, act) in acts {
            let (mut store, board, item) = reported_while_merging();
            fail_merge(&mut store, &board, &item);
            let merge = reports(&store, &board).remove(0);
            act(&mut store, &board, &item);

            assert!(reports(&store, &board).is_empty(), "{what}");
            let late = store.start_reported_review(&merge, None, CHECKING);
            assert!(late.unwrap().is_none(), "{what}");
        }
    }

    fn due(store: &Store, board: &Board) -> Vec<String> {
        let due = store.due_reviews(board.id).unwrap();
        due.into_iter().map(|(key, _)| key).collect()
    }

    /// An item that is in Review since a moment ago, or has just been reported there once more.
    fn about_to_be_reviewed() -> (Store, Board, Item) {
        let (mut store, board, item) = in_review();
        store.settle_due_review(item.id).unwrap();
        let (key, pane) = (&item.key, Some("w9:p1"));
        let reported = store.report_completion(board.id, key, "more", pane);
        reported.unwrap();
        (store, board, item)
    }

    #[test]
    fn a_review_is_due_from_the_report_or_the_move_until_one_process_begins() {
        let (mut store, board, item) = in_review();
        assert_eq!(due(&store, &board), ["S-1"], "it was moved");
        let begin = |store: &mut Store| {
            let begun = store.start_due_review(item.id, Some("abc"), CHECKING);
            begun.unwrap()
        };
        let begun = begin(&mut store).expect("a review");
        assert_eq!(begun.commit.as_deref(), Some("abc"));
        assert!(due(&store, &board).is_empty());
        assert!(begin(&mut store).is_none(), "another process was first");
        assert_eq!(current(&store, &item).id, begun.id);

        let (mut store, board, _) = about_to_be_reviewed();
        assert_eq!(due(&store, &board), ["S-1"], "it was reported");
        assert!(begin(&mut store).is_some());
    }

    /// What is reported then is counted with the merge, which decides whether it is anything new.
    #[test]
    fn no_review_is_due_for_what_is_reported_during_a_merge() {
        let (mut store, board, item) = in_review();
        store.settle_due_review(item.id).unwrap();
        start_test_finalize(&mut store, board.id, &item.key);
        let (key, pane) = (&item.key, Some("w9:p1"));
        let reported = store.report_completion(board.id, key, "more", pane);
        reported.unwrap();
        store.review_is_due(item.id).unwrap();
        fail_merge(&mut store, &board, &item);
        assert!(due(&store, &board).is_empty());
        assert_eq!(reports(&store, &board).len(), 1);
    }

    /// They deal with the item as it is now, or nobody does any more.
    #[test]
    fn no_review_is_due_any_more_once_somebody_deals_with_the_item() {
        type Act = fn(&mut Store, &Board, &Item);
        let acts: [(&str, Act); 6] = [
            ("nothing to begin with", |store, _, item| {
                store.settle_due_review(item.id).unwrap();
            }),
            ("merge", |store, board, item| {
                start_test_finalize(store, board.id, &item.key);
                fail_merge(store, board, item);
            }),
            ("review", |store, board, item| {
                start_test_review(store, board.id, &item.key);
            }),
            ("another process", |store, _, item| {
                let review = store.start_auto_review(item.id, None, CHECKING);
                review.unwrap();
            }),
            ("return", |store, board, item| {
                let to = Status::InProgress;
                store.move_item(board.id, &item.key, to).unwrap();
                store.review_is_due(item.id).unwrap();
            }),
            ("archive", |store, board, item| {
                store.archive_item(board.id, &item.key).unwrap();
                store.unarchive_item(board.id, &item.key).unwrap();
            }),
        ];
        for (what, act) in acts {
            let (mut store, board, item) = about_to_be_reviewed();
            act(&mut store, &board, &item);
            assert!(due(&store, &board).is_empty(), "{what}");
            let late = store.start_due_review(item.id, None, CHECKING);
            assert!(late.unwrap().is_none(), "{what}");
        }
    }

    #[test]
    fn a_human_only_takes_over_from_a_reviewer_that_gave_up() {
        for cause in StopCause::ALL {
            let (mut store, board, item) = in_review();
            let round = stopped(&mut store, &board, &item, cause);
            let gave_up = cause == StopCause::NoVerdict;
            assert_eq!(current(&store, &item).gave_up_on(&round), gave_up);
            let blocking = store.blocking_review(item.id).unwrap();
            assert_eq!(blocking.is_none(), gave_up, "{cause:?}");

            store.take_over_review(item.id).unwrap();
            store.take_over_review(item.id).unwrap();
            let round = store.review_by_id(round.id).unwrap().unwrap();
            assert_eq!(!round.is_pending(), gave_up, "{cause:?}");
            let events = store.events_for_item(item.id).unwrap();
            let cancelled = events.iter().filter(|it| it.is(EventKind::ReviewCancelled));
            assert_eq!(cancelled.count(), usize::from(gave_up));
            let review = current(&store, &item);
            assert_eq!(review.step, AutoReviewStep::Stopped, "until they are done");
            assert!(!review.gave_up_on(&round), "it is over");
        }

        // At work, and asked for by a human.
        let (mut store, board, item) = in_review();
        let asking = FirstStep::Asking;
        let review = store.start_auto_review(item.id, None, asking).unwrap();
        start_test_review_for(&mut store, board.id, &item.key, Some(review.id));
        store.take_over_review(item.id).unwrap();
        assert!(store.blocking_review(item.id).unwrap().is_some());
        let (mut store, board, item) = in_review();
        start_test_review(&mut store, board.id, &item.key);
        store.take_over_review(item.id).unwrap();
        assert!(store.blocking_review(item.id).unwrap().is_some());
    }

    /// The Reviewer has approved commit `abc`, and with `auto_done` the item is
    /// about to be accepted.
    fn approved(store: &mut Store, board: &Board, item: &Item, auto_done: bool) -> AutoReview {
        let asking = store
            .start_auto_review(item.id, Some("abc"), FirstStep::Asking)
            .unwrap();
        start_test_review_for(store, board.id, &item.key, Some(asking.id));
        let next = NextStep::Reviewing { commit: None };
        assert!(store.step_auto_review(&asking, next, true).unwrap());
        approve(store, board, item, auto_done);
        current(store, item)
    }

    fn approve(store: &mut Store, board: &Board, item: &Item, auto_done: bool) {
        let (key, token) = (&item.key, "secret-token");
        let (verdict, entries) = (ReviewVerdict::Approved, EntryVerdicts::default());
        store
            .finish_review(board.id, key, verdict, None, token, auto_done, entries)
            .expect("verdict");
    }

    fn finalize(store: &mut Store, board: &Board, item: &Item, id: i64) -> Result<i64, StoreError> {
        let request = NewFinalize {
            queued: None,
            board_id: board.id,
            key: &item.key,
            agent: "finalize-s-1",
            pane_id: None,
            workspace_id: None,
            tab_id: None,
            token: "finalize-token",
            base_ref: Some("main"),
            head_ref: Some("scrum/demo/s-1"),
            worktree_path: None,
            source_checkout: None,
            auto_review: Some(id),
            ahead: None,
        };
        store.start_finalize(request).map(|round| round.id)
    }

    #[test]
    fn an_approval_is_accepted_once_by_a_finalizer_or_without_one() {
        for merge in [true, false] {
            let (mut store, board, item) = in_review();
            let review = approved(&mut store, &board, &item, true);
            assert_eq!(review.step, AutoReviewStep::Accepting);
            assert_eq!(review.commit.as_deref(), Some("abc"));
            assert!(review.is_waiting(), "the Reviewer cannot do it");
            assert!(store.is_accepting(review.id).unwrap());

            if merge {
                finalize(&mut store, &board, &item, review.id).unwrap();
                let round = store.current_finalize(item.id).unwrap().unwrap();
                assert_eq!(round.reviewed_commit.as_deref(), Some("abc"));
                // The Finalizer may still fail to start, and then the human hears.
                assert!(store.is_accepting(review.id).unwrap());
            } else {
                let done = store.accept_reviewed(board.id, &item.key, review.id);
                let done = done.unwrap();
                assert_eq!(done.status, Status::Done);
                assert_eq!(done.agent_name, None, "as if a human had accepted it");
                assert!(!store.is_accepting(review.id).unwrap());
            }
            let events = store.events_for_item(item.id).unwrap();
            let accepted = automatic_acceptance(&events).expect("automatic");
            let note = "reviewer review-s-1 approved commit abc";
            assert_eq!(accepted.note.as_deref(), Some(note));

            assert!(finalize(&mut store, &board, &item, review.id).is_err());
            if !merge {
                let again = store.accept_reviewed(board.id, &item.key, review.id);
                assert!(matches!(again, Err(StoreError::AutoReviewOver(_))));
            }
        }
    }

    #[test]
    fn a_review_that_a_human_asked_for_is_accepted_as_well() {
        let (mut store, board, item) = in_review();
        let asked = store
            .start_review(NewReview {
                board_id: board.id,
                key: &item.key,
                reviewer_agent: "review-s-1",
                agent_kind: "claude",
                instead_of: None,
                reviewer_pane: None,
                reviewer_workspace: None,
                reviewer_tab: None,
                token: "secret-token",
                base_ref: None,
                head_ref: None,
                commit: Some("def"),
                auto_review: None,
                settled: &[],
            })
            .unwrap();
        assert_eq!(asked.commit.as_deref(), Some("def"));
        assert!(store.current_auto_review(item.id).unwrap().is_none());
        approve(&mut store, &board, &item, true);
        let review = current(&store, &item);
        assert_eq!(review.step, AutoReviewStep::Accepting);
        assert_eq!(review.review_id, Some(asked.id));
        assert_eq!(review.commit.as_deref(), Some("def"));

        // It stopped before, and a human wanted another opinion.
        let (mut store, board, item) = in_review();
        let first = FirstStep::Stopped {
            cause: StopCause::ReworkLimit,
            note: None,
        };
        let old = store.start_auto_review(item.id, None, first).unwrap();
        start_test_review(&mut store, board.id, &item.key);
        approve(&mut store, &board, &item, true);
        let review = current(&store, &item);
        assert_ne!(review.id, old.id);
        assert_eq!(review.step, AutoReviewStep::Accepting);
    }

    #[test]
    fn what_was_approved_for_a_human_is_not_accepted_afterwards() {
        let (mut store, board, item) = in_review();
        let review = approved(&mut store, &board, &item, false);
        assert_eq!(review.step, AutoReviewStep::Reviewing);
        let next = NextStep::Approved;
        assert!(store.step_auto_review(&review, next, false).unwrap());
        assert!(store.open_auto_reviews(board.id).unwrap().is_empty());
        let refused = store.accept_reviewed(board.id, &item.key, review.id);
        assert!(matches!(refused, Err(StoreError::AutoReviewOver(_))));
    }

    /// Whoever sets out to accept the item finds that it is not theirs any more.
    #[test]
    fn a_human_who_deals_with_an_approved_item_comes_first() {
        type Act = fn(&mut Store, &Board, &Item);
        let acts: [(&str, Act); 6] = [
            ("accept", |store, _, item| {
                let taken = store.take_over_review(item.id).unwrap();
                assert_eq!(taken, TakeOver::Acceptance);
                let again = store.take_over_review(item.id).unwrap();
                assert_eq!(again, TakeOver::Nothing);
            }),
            ("merge", |store, board, item| {
                start_test_finalize(store, board.id, &item.key);
            }),
            ("review", |store, board, item| {
                start_test_review(store, board.id, &item.key);
            }),
            ("return", |store, board, item| {
                let rework = NewRework {
                    by: ReworkBy::Human,
                    reason: "no tests",
                    commit: None,
                    unmerged_base: None,
                    kind: None,
                    agent_kind: None,
                };
                let returned = store.rework_item(board.id, &item.key, rework, None);
                returned.unwrap();
            }),
            ("take back", |store, board, item| {
                let moved = store.move_item(board.id, &item.key, Status::InProgress);
                moved.unwrap();
            }),
            ("report again", |store, _, item| {
                let review = store.start_auto_review(item.id, Some("def"), FirstStep::Asking);
                review.unwrap();
            }),
        ];
        for (what, act) in acts {
            for claimed in [false, true] {
                let (mut store, board, item) = in_review();
                let review = approved(&mut store, &board, &item, true);
                if claimed {
                    assert!(store.claim_auto_review(&review).unwrap());
                }
                act(&mut store, &board, &item);

                assert!(!store.is_accepting(review.id).unwrap(), "{what}");
                assert!(!store.claim_auto_review(&review).unwrap(), "{what}");
                let before = store.get_item(board.id, &item.key).unwrap().unwrap();
                let refused = store.accept_reviewed(board.id, &item.key, review.id);
                assert!(refused.is_err(), "{what}");
                assert!(finalize(&mut store, &board, &item, review.id).is_err());
                let after = store.get_item(board.id, &item.key).unwrap().unwrap();
                assert_eq!(after.status, before.status, "{what}");
                let next = NextStep::Stopped {
                    cause: StopCause::NotAccepted,
                    note: Some("too late"),
                };
                assert!(!store.step_auto_review(&review, next, false).unwrap());
                let events = store.events_for_item(item.id).unwrap();
                assert!(automatic_acceptance(&events).is_none(), "{what}");
            }
        }
    }

    const UNMERGED: Unmerged = Unmerged {
        note: "2 tests fail\nin a.rs",
        reason: "The merge failed: 2 tests fail",
        commit: Some("def"),
        max_rework: 1,
    };

    /// The Finalizer of an item that was accepted without a human says that it cannot
    /// be merged without a change to it.
    fn unmerged(store: &mut Store, board: &Board, item: &Item) -> AutoReview {
        let review = approved(store, board, item, true);
        finalize(store, board, item, review.id).unwrap();
        store.end_auto_review(review.id).unwrap();
        let (round, next) = store
            .fail_finalize_for_rework(board.id, &item.key, "finalize-token", UNMERGED)
            .unwrap();
        assert_eq!(round.state, FinalizeState::Failed);
        assert_eq!(round.note.as_deref(), Some(UNMERGED.note));
        let next = next.expect("Automatic Review goes on");
        assert_ne!(next.id, review.id);
        assert_eq!(next.review_id, review.review_id);
        next
    }

    fn news(store: &Store, board: &Board) -> Vec<String> {
        let by = Automation {
            review: true,
            facilitator: false,
        };
        let turns = store.undecided_turns(board.id, by).unwrap();
        turns.iter().filter_map(|turn| turn.reason(by)).collect()
    }

    #[test]
    fn an_item_that_needs_a_change_to_be_merged_goes_back() {
        let (mut store, board, item) = in_review();
        let returning = unmerged(&mut store, &board, &item);
        assert_eq!(returning.step, AutoReviewStep::Returning);
        assert!(returning.is_waiting(), "the Finalizer may not reach Herdr");
        assert_eq!(returning.reason.as_deref(), Some(UNMERGED.reason));
        assert_eq!(returning.commit.as_deref(), Some("def"));
        assert_eq!(store.open_auto_reviews(board.id).unwrap().len(), 1);
        assert_eq!(news(&store, &board), [""; 0]);
        let events = store.events_for_item(item.id).unwrap();
        assert!(events.last().unwrap().is(EventKind::FinalizeFailed));

        // It is told apart from the acceptance that began it.
        let again = store.fail_finalize_for_rework(board.id, &item.key, "finalize-token", UNMERGED);
        assert!(matches!(again, Err(StoreError::FinalizeNotFound(_))));
        assert_eq!(current(&store, &item).id, returning.id);
    }

    #[test]
    fn a_failed_merge_counts_as_one_of_the_automatic_reworks() {
        let (mut store, board, item) = in_review();
        unmerged(&mut store, &board, &item);
        let rework = NewRework {
            by: ReworkBy::AutomaticReview,
            reason: UNMERGED.reason,
            commit: UNMERGED.commit,
            unmerged_base: Some("main"),
            kind: None,
            agent_kind: None,
        };
        let returned = store.rework_item(board.id, &item.key, rework, None);
        returned.unwrap();
        store
            .move_item(board.id, &item.key, Status::Review)
            .unwrap();

        let stopped = unmerged(&mut store, &board, &item);
        assert_eq!(stopped.step, AutoReviewStep::Stopped);
        assert_eq!(stopped.stop_cause, Some(StopCause::ReworkLimit));
        let why = "no automatic Rework left; the merge failed: 2 tests fail";
        assert_eq!(stopped.stopped_because(), why);
        assert!(stopped.note_template().is_some(), "it can be translated");
        assert_eq!(news(&store, &board), [why]);
    }

    /// Nothing of it happens without the rest.
    #[test]
    fn only_the_finalizer_of_an_automatic_acceptance_has_an_item_returned() {
        let (mut store, board, item) = in_review();
        let review = approved(&mut store, &board, &item, true);
        finalize(&mut store, &board, &item, review.id).unwrap();
        let wrong = store.fail_finalize_for_rework(board.id, &item.key, "wrong", UNMERGED);
        assert!(matches!(wrong, Err(StoreError::FinalizeTokenMismatch(_))));
        assert_eq!(current(&store, &item).id, review.id);
        assert!(store.blocking_finalize(item.id).unwrap().is_some());

        // The human accepted this one.
        let (mut store, board, item) = in_review();
        start_test_finalize(&mut store, board.id, &item.key);
        let (round, next) = store
            .fail_finalize_for_rework(board.id, &item.key, "finalize-token", UNMERGED)
            .unwrap();
        assert_eq!((round.state, next), (FinalizeState::Failed, None));
        assert!(store.current_auto_review(item.id).unwrap().is_none());
        let why = "the merge failed · 2 tests fail";
        assert_eq!(news(&store, &board), [why]);
    }

    #[test]
    fn a_human_who_deals_with_an_unmerged_item_comes_before_its_return() {
        type Act = fn(&mut Store, &Board, &Item);
        let acts: [(&str, Act); 4] = [
            ("take over", |store, _, item| {
                let taken = store.take_over_review(item.id).unwrap();
                assert_eq!(taken, TakeOver::Rework);
                let again = store.take_over_review(item.id).unwrap();
                assert_eq!(again, TakeOver::Nothing);
            }),
            ("merge", |store, board, item| {
                start_test_finalize(store, board.id, &item.key);
            }),
            ("review", |store, board, item| {
                start_test_review(store, board.id, &item.key);
            }),
            ("cancel", |store, board, item| {
                for status in [Status::Blocked, Status::Cancelled] {
                    store.move_item(board.id, &item.key, status).unwrap();
                }
            }),
        ];
        for (what, act) in acts {
            for claimed in [false, true] {
                let (mut store, board, item) = in_review();
                let returning = unmerged(&mut store, &board, &item);
                if claimed {
                    assert!(store.claim_auto_review(&returning).unwrap());
                }
                store.guard_returning(&item).unwrap();
                act(&mut store, &board, &item);

                assert!(store.current_auto_review(item.id).unwrap().is_none());
                assert!(!store.claim_auto_review(&returning).unwrap(), "{what}");
                let over = store.guard_returning(&item);
                assert!(matches!(over, Err(StoreError::AutoReviewOver(_))));
                assert_eq!(news(&store, &board), [""; 0], "{what}");
                // The agent that was started for it is too late.
                let rework = NewRework {
                    by: ReworkBy::AutomaticReview,
                    reason: UNMERGED.reason,
                    commit: None,
                    unmerged_base: Some("main"),
                    kind: None,
                    agent_kind: None,
                };
                let agent = NewAgentLink {
                    workspace_id: "w12",
                    tab_id: None,
                    pane_id: "w12:p2",
                    agent_name: "scrum-s-1-2",
                    kind: "codex",
                    agent_session: None,
                };
                let before = store.get_item(board.id, &item.key).unwrap().unwrap();
                let late = store.rework_item(board.id, &item.key, rework, Some(agent));
                assert!(late.is_err(), "{what}");
                let after = store.get_item(board.id, &item.key).unwrap().unwrap();
                assert_eq!(after.status, before.status, "{what}");
            }
        }
    }

    #[test]
    fn an_item_that_is_being_merged_cannot_be_taken_over() {
        let (mut store, board, item) = in_review();
        let review = approved(&mut store, &board, &item, true);
        let round = finalize(&mut store, &board, &item, review.id).unwrap();
        let merging = TakeOver::Merging {
            finalizer: "finalize-s-1".to_string(),
        };
        assert_eq!(store.take_over_review(item.id).unwrap(), merging);
        // Its agent does not start.
        assert!(store.is_accepting(review.id).unwrap());
        store.abandon_finalize(round, "it did not boot").unwrap();
        let next = NextStep::Stopped {
            cause: StopCause::NotAccepted,
            note: Some("the agent did not boot"),
        };
        assert!(store.step_auto_review(&review, next, false).unwrap());
        let nothing = TakeOver::Nothing;
        assert_eq!(store.take_over_review(item.id).unwrap(), nothing);

        // It does.
        let (mut store, board, item) = in_review();
        let review = approved(&mut store, &board, &item, true);
        finalize(&mut store, &board, &item, review.id).unwrap();
        store.end_auto_review(review.id).unwrap();
        assert_eq!(store.take_over_review(item.id).unwrap(), merging);
        store.cancel_finalize(board.id, &item.key, None).unwrap();
        assert_eq!(store.take_over_review(item.id).unwrap(), nothing);
    }

    /// The human has taken over, so there is nothing to tell them.
    #[test]
    fn a_merge_that_is_cancelled_while_its_agent_starts_ends_the_automatic_review() {
        let (mut store, board, item) = in_review();
        let review = approved(&mut store, &board, &item, true);
        let round = finalize(&mut store, &board, &item, review.id).unwrap();
        assert!(store.is_accepting(review.id).unwrap());

        assert!(store.cancel_finalize_round(round, None).unwrap());

        assert_eq!(store.current_auto_review(item.id).unwrap(), None);
        let next = NextStep::Stopped {
            cause: StopCause::NotAccepted,
            note: Some("cancelled while it started"),
        };
        assert!(!store.step_auto_review(&review, next, false).unwrap());
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::Review);
    }

    /// However late it is added: the checks may have taken minutes.
    #[test]
    fn an_item_is_not_accepted_without_a_human_before_its_dependencies() {
        let (mut store, board, item) = in_review();
        let review = approved(&mut store, &board, &item, true);
        for title in ["first", "second"] {
            let blocker = store.create_item(board.id, &new_item(title, None), None);
            let blocker = blocker.unwrap().key;
            store
                .add_dependency(board.id, &item.key, &blocker)
                .expect("depend");
        }
        let why = "it depends on unfinished items: S-2, S-3";
        let refused = finalize(&mut store, &board, &item, review.id).unwrap_err();
        assert_eq!(refused.to_string(), why);
        let refused = store.accept_reviewed(board.id, &item.key, review.id);
        assert_eq!(refused.unwrap_err().to_string(), why);
        assert!(store.current_finalize(item.id).unwrap().is_none());
        assert!(store.is_accepting(review.id).unwrap(), "it can still stop");

        // A human decides whether that matters.
        start_test_finalize(&mut store, board.id, &item.key);
    }

    #[test]
    fn an_approval_only_asks_for_the_human_when_nobody_accepts_the_item() {
        let waits = "approved and waiting to be accepted · reviewer review-s-1";
        let (mut store, board, item) = in_review();
        approved(&mut store, &board, &item, false);
        assert_eq!(news(&store, &board), [waits]);

        let (mut store, board, item) = in_review();
        let review = approved(&mut store, &board, &item, true);
        assert_eq!(news(&store, &board), [""; 0]);
        // `auto_done` was turned off before anybody got to it.
        let next = NextStep::Approved;
        assert!(store.step_auto_review(&review, next, false).unwrap());
        assert_eq!(news(&store, &board), [waits]);

        let (mut store, board, item) = in_review();
        let review = approved(&mut store, &board, &item, true);
        let next = NextStep::Stopped {
            cause: StopCause::NotAccepted,
            note: Some(AutoReview::UNCOMMITTED),
        };
        assert!(store.step_auto_review(&review, next, false).unwrap());
        let why = "approved, but it could not be accepted · its checkout has uncommitted changes";
        assert_eq!(news(&store, &board), [why]);

        // They know: it is them who go on with it.
        let (mut store, board, item) = in_review();
        approved(&mut store, &board, &item, true);
        store.take_over_review(item.id).unwrap();
        assert_eq!(news(&store, &board), [""; 0]);

        // There is something new to review.
        let (mut store, board, item) = in_review();
        approved(&mut store, &board, &item, true);
        store
            .start_auto_review(item.id, Some("def"), CHECKING)
            .unwrap();
        assert_eq!(news(&store, &board), [""; 0]);
    }

    #[test]
    fn it_needs_the_human_until_somebody_they_started_sees_to_the_item() {
        for merge in [false, true] {
            let (mut store, board, item) = in_review();
            stopped(&mut store, &board, &item, StopCause::NoVerdict);
            store.take_over_review(item.id).unwrap();
            assert!(store.current_auto_review(item.id).unwrap().is_some());
            if merge {
                start_test_finalize(&mut store, board.id, &item.key);
            } else {
                start_test_review(&mut store, board.id, &item.key);
            }
            assert!(store.current_auto_review(item.id).unwrap().is_none());
        }
    }

    #[test]
    fn a_new_report_replaces_the_reviewer_it_started_but_no_other() {
        let (mut store, board, item) = in_review();
        let asking = FirstStep::Asking;
        let first = store
            .start_auto_review(item.id, Some("abc"), asking)
            .unwrap();
        // It is still booting: the step has not changed yet.
        start_test_review_for(&mut store, board.id, &item.key, Some(first.id));

        let second = store
            .start_auto_review(item.id, Some("def"), CHECKING)
            .unwrap();
        let review = store.current_review(item.id).unwrap().unwrap();
        assert_eq!(review.state, ReviewState::Cancelled);
        let events = store.events_for_item(item.id).unwrap();
        assert!(events.last().unwrap().is(EventKind::ReviewCancelled));
        assert!(!store.leave_to_human(&second).unwrap());

        // This one was started by a human.
        start_test_review(&mut store, board.id, &item.key);
        let third = store
            .start_auto_review(item.id, Some("123"), CHECKING)
            .unwrap();
        let review = store.current_review(item.id).unwrap().unwrap();
        assert_eq!(review.state, ReviewState::Pending);
        assert!(store.leave_to_human(&third).unwrap());
        assert!(store.current_auto_review(item.id).unwrap().is_none());
    }

    #[test]
    fn a_reviewer_is_not_started_for_what_was_replaced() {
        let (mut store, board, item) = in_review();
        let asking = FirstStep::Asking;
        let old = store.start_auto_review(item.id, None, asking).unwrap();
        store.start_auto_review(item.id, None, asking).unwrap();
        let review = |auto_review| NewReview {
            board_id: board.id,
            key: &item.key,
            reviewer_agent: "review-s-1",
            agent_kind: "claude",
            instead_of: None,
            reviewer_pane: None,
            reviewer_workspace: None,
            reviewer_tab: None,
            token: "t",
            base_ref: None,
            head_ref: None,
            commit: None,
            auto_review,
            settled: &[],
        };
        let refused = store.start_review(review(Some(old.id))).unwrap_err();
        assert!(matches!(refused, StoreError::AutoReviewOver(_)));
        assert!(store.reviews_for_item(item.id).unwrap().is_empty());
    }

    #[test]
    fn a_new_start_does_not_go_by_earlier_checks() {
        let (mut store, board, item) = in_review();
        store.start_auto_review(item.id, None, CHECKING).unwrap();
        let round = store.current_check(item.id).unwrap().expect("a round");
        assert!(store.begin_check(round.id).unwrap());
        assert!(store.finish_check(&round, &[], 0).unwrap());

        store.start_auto_review(item.id, None, CHECKING).unwrap();
        let fresh = store.current_check(item.id).unwrap().expect("a round");
        assert_ne!(fresh.id, round.id);
        assert_eq!(fresh.state, CheckState::Pending);

        let review = store
            .start_auto_review(item.id, None, FirstStep::Asking)
            .unwrap();
        assert!(review.is_waiting());
        assert!(store.current_check(item.id).unwrap().is_none());
        assert!(store.open_checks(board.id).unwrap().is_empty());

        let first = FirstStep::Stopped {
            cause: StopCause::NoNewCommit,
            note: None,
        };
        let review = store.start_auto_review(item.id, None, first).unwrap();
        assert_eq!(review.step, AutoReviewStep::Stopped);
        let events = store.events_for_item(item.id).unwrap();
        assert!(events.last().unwrap().is(EventKind::AutoReviewStopped));
    }

    #[test]
    fn leaving_review_ends_it_and_a_rework_keeps_the_commit() {
        let (mut store, board, item) = in_review();
        let review = store
            .start_auto_review(item.id, Some("abc"), CHECKING)
            .unwrap();
        assert_eq!(store.last_rework_commit(item.id).unwrap(), None);
        let rework = NewRework {
            by: ReworkBy::AutomaticReview,
            reason: "no tests",
            commit: Some("abc"),
            unmerged_base: None,
            kind: None,
            agent_kind: None,
        };
        store
            .rework_item(board.id, &item.key, rework, None)
            .unwrap();
        assert!(store.current_auto_review(item.id).unwrap().is_none());
        assert!(
            !store
                .step_auto_review(&review, NextStep::Asking, false)
                .unwrap()
        );

        let last = |store: &Store| store.last_rework_commit(item.id).unwrap();
        assert_eq!(last(&store).as_deref(), Some("abc"));
        // The agent asks something in between: that is still the same Rework.
        store
            .block_item(board.id, &item.key, Some("why?"), None)
            .unwrap();
        store.unblock_item(board.id, &item.key, None, None).unwrap();
        assert_eq!(last(&store).as_deref(), Some("abc"));
        for status in [Status::Review, Status::InProgress] {
            store.move_item(board.id, &item.key, status).unwrap();
        }
        assert_eq!(last(&store).as_deref(), Some("abc"), "nor is a mere move");
    }
}
