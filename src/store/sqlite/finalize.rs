//! Finalize rounds that merge reviewed work and move it to Done.

use std::collections::HashMap;

use jiff::{SignedDuration, Timestamp};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde::Serialize;

use super::agent_tests::AgentTests;
use super::agents::{
    AgentStateUpdate, Agents, clear_link, find_finalizer, in_session, other_server,
    round_on_this_server, round_server, this_server,
};
use super::auto_review::{Unmerged, accepted_by, end_for_human, forget_acceptance, return_next};
use super::error::StoreError;
use super::events::events_of;
use super::items::query_item;
use super::merge_ahead::use_ahead;
use super::merge_queue::{drop_from_queue, guard_not_queued, leave_queue, queued_finalize};
use super::reviews::pending_review;
use super::transitions::apply_transition;
use super::{Store, clean_text, now_rfc3339};
use crate::domain::{
    AgentStatus, AutoReview, ChosenAgent, EventKind, FinalizeState, Item, ItemChecks, ItemFinalize,
    MergeAhead, SettlesIn, ShownItem, Status, automatic_acceptance, event_note,
    review_settle_grace,
};

/// SQL condition: nothing else on the board of the round `m` is merged at the moment
/// because of it.
///
/// Only one that merges a branch counts. One whose Finalizer needs the human does not
/// keep the others waiting: it has stopped or is Waiting for Approval. It may go on at
/// any time, because the merge checks whether the Base Branch has moved.
macro_rules! merges {
    () => {
        "m.head_ref IS NOT NULL
         AND ((m.state = 'pending' AND m.stopped_at IS NULL AND m.waiting_since IS NULL)
              OR (m.state = 'queued' AND m.opened_at IS NOT NULL))"
    };
}
pub(super) const MERGES: &str = merges!();

/// SQL condition: the merge `f` of this visit to Review is over, and somebody still has to look
/// whether the agent has reported anything new in the meantime.
pub(super) const REPORTED_MEANWHILE: &str = "f.reports > 0
     AND f.state NOT IN ('queued', 'pending') AND f.superseded_at IS NULL";

pub(super) const FINALIZE_COLUMNS: &str = concat!(
    "f.id, f.item_id, f.agent, f.pane_id, f.workspace_id, f.tab_id, f.token, f.base_ref, \
     f.head_ref, f.worktree_path, f.source_checkout, f.requested_at, f.state, f.note, \
     f.finished_at, f.reviewed_commit, f.merge_commit, f.briefed_at, f.stopped_at, \
     f.opened_at, f.due_at, f.agent_kind, f.agent_args, f.accepted_commit, f.reports, \
     CASE WHEN f.state <> 'queued' THEN NULL WHEN f.opened_at IS NOT NULL THEN 0 ELSE (
       SELECT COUNT(*) FROM item_finalize m JOIN item other ON other.id = m.item_id
       WHERE other.board_id = (SELECT board_id FROM item WHERE id = f.item_id)
         AND m.id <> f.id
         AND ((m.state = 'queued' AND m.id < f.id) OR (",
    merges!(),
    "))) END AS ahead, \
     CASE WHEN f.state = 'queued' THEN (
       SELECT json_object('state', p.state, 'after', o.key, 'started_at', p.started_at,
                          'agent', p.agent, 'note', p.note)
       FROM merge_ahead p JOIN item_finalize b ON b.id = p.after_id
                          JOIN item o ON o.id = b.item_id
       WHERE p.finalize_id = f.id AND p.state IN ('starting','preparing','ready','failed')
     ) END AS prepared_ahead"
);

/// How long it may take until a Finalizer has its brief. Herdr waits for the shell
/// of its tab, the agent and the prompt, more than three minutes at the very most.
const BRIEFING_LIMIT_SECS: i64 = 300;

/// The link data created when a finalizer agent is started for an item.
#[derive(Debug, Clone)]
pub struct NewFinalize<'a> {
    pub board_id: i64,
    pub key: &'a str,
    /// The queued round whose turn it is; `None` for one that never was in the queue.
    pub queued: Option<i64>,
    pub agent: &'a str,
    pub pane_id: Option<&'a str>,
    pub workspace_id: Option<&'a str>,
    pub tab_id: Option<&'a str>,
    pub token: &'a str,
    pub base_ref: Option<&'a str>,
    pub head_ref: Option<&'a str>,
    pub worktree_path: Option<&'a str>,
    pub source_checkout: Option<&'a str>,
    /// The Automatic Review that accepts the item; `None` for a human.
    pub auto_review: Option<i64>,
    /// What was Prepared Ahead for the queued round, if that counts. Its Finalizer goes on, or
    /// is done already.
    pub ahead: Option<&'a MergeAhead>,
}

/// The result of completing a finalize round.
#[derive(Debug, Clone, Serialize)]
pub struct FinalizeOutcome {
    pub finalize: ItemFinalize,
    #[serde(serialize_with = "ShownItem::of")]
    pub item: Item,
}

pub(super) fn pending_finalize(
    conn: &Connection,
    item_id: i64,
) -> Result<Option<ItemFinalize>, StoreError> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {FINALIZE_COLUMNS} FROM item_finalize f
                 WHERE f.item_id = ?1 AND f.state = 'pending'"
            ),
            [item_id],
            map_finalize,
        )
        .optional()?)
}

/// The item to accept, unless somebody is reviewing or merging it.
pub(super) fn acceptable_item(
    tx: &Transaction<'_>,
    board_id: i64,
    key: &str,
) -> Result<Item, StoreError> {
    let item =
        query_item(tx, board_id, key)?.ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
    if item.status != Status::Review {
        return Err(StoreError::ItemNotInReview(item.status));
    }
    if item.archived_at.is_some() {
        return Err(StoreError::ItemArchived(item.key.clone()));
    }
    if pending_review(tx, item.id)?.is_some() {
        return Err(StoreError::PendingReviewBlocksFinalize(item.key.clone()));
    }
    if pending_finalize(tx, item.id)?.is_some() {
        return Err(StoreError::FinalizeAlreadyPending(item.key.clone()));
    }
    Ok(item)
}

/// Accept an item for the Automatic Review `auto_review`, or for a human. Returns the
/// reviewed commit and the grounds for the history, both only for the former.
pub(super) fn accept(
    tx: &Transaction<'_>,
    item: &Item,
    auto_review: Option<i64>,
) -> Result<(Option<String>, Option<String>), StoreError> {
    match auto_review {
        Some(id) => {
            let (commit, grounds) = accepted_by(tx, item, id)?;
            Ok((commit, Some(grounds)))
        }
        None => {
            end_for_human(tx, item.id)?;
            Ok((None, None))
        }
    }
}

/// Take down that the agent of an item has reported while it is being merged, for
/// [`Store::reports_after_merge`]. `false` if it is not being merged.
pub(super) fn report_during_merge(tx: &Connection, item_id: i64) -> Result<bool, StoreError> {
    let changed = tx.execute(
        "UPDATE item_finalize SET reports = reports + 1 WHERE item_id = ?1 AND state = 'pending'",
        [item_id],
    )?;
    Ok(changed == 1)
}

/// Nobody has to look any more at what was reported while the item was being merged: somebody
/// deals with the item as it is now.
pub(super) fn forget_reports(tx: &Transaction<'_>, item_id: i64) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE item_finalize SET reports = 0 WHERE item_id = ?1 AND reports > 0",
        [item_id],
    )?;
    Ok(())
}

/// The pending round that keeps a human from returning, accepting or reviewing the
/// item: its Finalizer is at work.
///
/// One whose Finalizer has stopped does not. The human may wait for its result or go
/// on without, see [`Store::take_over_item`].
pub(super) fn blocking_finalize(
    conn: &Connection,
    item_id: i64,
) -> Result<Option<ItemFinalize>, StoreError> {
    Ok(pending_finalize(conn, item_id)?.filter(|finalize| !finalize.has_stopped()))
}

/// How long the state of a Finalizer says nothing yet, as of `now`: a new one is idle until it
/// has read its brief, and what a sync knows about the agents may be a moment old.
/// Whoever was to brief it may be gone, so that does not take forever either. A negative
/// duration means that the time is over already.
fn settles_in(finalize: &ItemFinalize, now: Timestamp) -> Option<SignedDuration> {
    let (since, wait) = match &finalize.briefed_at {
        Some(briefed_at) => (briefed_at, review_settle_grace()),
        None => (
            &finalize.requested_at,
            SignedDuration::from_secs(BRIEFING_LIMIT_SECS),
        ),
    };
    let settled = since.parse::<Timestamp>().ok()? + wait;
    Some(now.duration_until(settled))
}

/// The pending round of an item, for whoever shows with the `token` that they are its Finalizer.
pub(super) fn merge_of(
    tx: &Transaction<'_>,
    item: &Item,
    token: &str,
) -> Result<ItemFinalize, StoreError> {
    let finalize = pending_finalize(tx, item.id)?
        .ok_or_else(|| StoreError::FinalizeNotFound(item.key.clone()))?;
    if finalize.token != token {
        return Err(StoreError::FinalizeTokenMismatch(item.key.clone()));
    }
    Ok(finalize)
}

/// End the pending round of an item, whose Finalizer has the `token`, as failed.
/// Returns its id.
fn record_failure(
    tx: &Transaction<'_>,
    item: &Item,
    token: &str,
    note: Option<&str>,
) -> Result<i64, StoreError> {
    let finalize = merge_of(tx, item, token)?;
    let now = now_rfc3339();
    let note = clean_text(note);
    tx.execute(
        "UPDATE item_finalize SET state = 'failed', note = ?1, finished_at = ?2
         WHERE id = ?3 AND state = 'pending'",
        params![note, now, finalize.id],
    )?;
    tx.execute(
        "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
         VALUES (?1, ?2, 'finalize_failed', 'review', 'review', ?3)",
        params![item.id, now, note],
    )?;
    Ok(finalize.id)
}

/// Cancel the round `id`, or take it out of the Merge Queue: `false` if it was over
/// already.
pub(super) fn cancel_round(
    tx: &Transaction<'_>,
    id: i64,
    note: Option<&str>,
) -> Result<bool, StoreError> {
    let now = now_rfc3339();
    let note = clean_text(note);
    let cancelled = tx.execute(
        "UPDATE item_finalize SET state = 'cancelled', note = ?1, finished_at = ?2
         WHERE id = ?3 AND state IN ('queued', 'pending')",
        params![note, now, id],
    )?;
    if cancelled == 0 {
        return Ok(false);
    }
    tx.execute(
        "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
         SELECT item_id, ?1, 'finalize_cancelled', 'review', 'review', ?2
         FROM item_finalize WHERE id = ?3",
        params![now, note.as_deref().unwrap_or("finalize cancelled"), id],
    )?;
    Ok(true)
}

pub(super) fn finalize_by_id(
    conn: &Connection,
    id: i64,
) -> Result<Option<ItemFinalize>, StoreError> {
    let query = format!("SELECT {FINALIZE_COLUMNS} FROM item_finalize f WHERE f.id = ?1");
    Ok(conn.query_row(&query, [id], map_finalize).optional()?)
}

fn latest_finalize(conn: &Connection, item_id: i64) -> Result<Option<ItemFinalize>, StoreError> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {FINALIZE_COLUMNS} FROM item_finalize f
                 WHERE f.item_id = ?1
                   AND ((SELECT status FROM item WHERE id = ?1) <> 'review'
                        OR f.superseded_at IS NULL)
                 ORDER BY f.id DESC LIMIT 1"
            ),
            [item_id],
            map_finalize,
        )
        .optional()?)
}

pub(super) fn map_finalize(row: &Row<'_>) -> rusqlite::Result<ItemFinalize> {
    let state: String = row.get("state")?;
    let kind: Option<String> = row.get("agent_kind")?;
    let args: Option<String> = row.get("agent_args")?;
    let args = args.and_then(|args| serde_json::from_str(&args).ok());
    let prepared: Option<String> = row.get("prepared_ahead")?;
    Ok(ItemFinalize {
        id: row.get("id")?,
        item_id: row.get("item_id")?,
        agent: row.get("agent")?,
        pane_id: row.get("pane_id")?,
        workspace_id: row.get("workspace_id")?,
        tab_id: row.get("tab_id")?,
        token: row.get("token")?,
        base_ref: row.get("base_ref")?,
        head_ref: row.get("head_ref")?,
        worktree_path: row.get("worktree_path")?,
        source_checkout: row.get("source_checkout")?,
        requested_at: row.get("requested_at")?,
        briefed_at: row.get("briefed_at")?,
        state: FinalizeState::parse(&state).unwrap_or(FinalizeState::Cancelled),
        ahead: row.get("ahead")?,
        prepared_ahead: prepared.and_then(|prepared| serde_json::from_str(&prepared).ok()),
        opened_at: row.get("opened_at")?,
        due_at: row.get("due_at")?,
        chosen_agent: kind.map(|kind| ChosenAgent {
            kind,
            args: args.unwrap_or_default(),
        }),
        stopped_at: row.get("stopped_at")?,
        note: row.get("note")?,
        finished_at: row.get("finished_at")?,
        reviewed_commit: row.get("reviewed_commit")?,
        accepted_commit: row.get("accepted_commit")?,
        reports: row.get("reports")?,
        merge_commit: row.get("merge_commit")?,
    })
}

impl Store {
    /// Record a finalizer agent started for an item in Review.
    ///
    /// A pending agent review owns the acceptance decision, so it must be
    /// finished or cancelled first; two finalize rounds cannot overlap. For an
    /// Automatic Review, this is where the item is accepted, unless somebody else
    /// has begun to deal with it.
    pub fn start_finalize(&mut self, request: NewFinalize<'_>) -> Result<ItemFinalize, StoreError> {
        let tx = self.write_tx()?;
        let item = acceptable_item(&tx, request.board_id, request.key)?;
        let queued = queued_finalize(&tx, item.id)?;
        match request.queued {
            // Somebody has taken it out of the queue, or in again.
            Some(id) if !queued.is_some_and(|it| it.id == id && it.is_starting()) => {
                return Err(StoreError::LeftMergeQueue(item.key.clone()));
            }
            Some(_) => {}
            None => guard_not_queued(&tx, &item)?,
        }
        let (reviewed_commit, grounds) = accept(&tx, &item, request.auto_review)?;

        let now = now_rfc3339();
        let finalize_id = match request.queued {
            Some(id) => id,
            None => {
                tx.execute(
                    "INSERT INTO item_finalize (item_id, agent, token, requested_at)
                     VALUES (?1, '', '', ?2)",
                    params![item.id, now],
                )?;
                tx.last_insert_rowid()
            }
        };
        tx.execute(
            "UPDATE item_finalize
             SET state = 'pending', agent = ?2, pane_id = ?3, workspace_id = ?4, tab_id = ?5,
                 token = ?6, base_ref = ?7, head_ref = ?8, worktree_path = ?9,
                 source_checkout = ?10, requested_at = ?11, reviewed_commit = ?12,
                 herdr_socket = ?13
             WHERE id = ?1",
            params![
                finalize_id,
                request.agent,
                request.pane_id,
                request.workspace_id,
                request.tab_id,
                request.token,
                request.base_ref,
                request.head_ref,
                request.worktree_path,
                request.source_checkout,
                now,
                reviewed_commit,
                this_server()
            ],
        )?;
        if let Some(ahead) = request.ahead
            && !use_ahead(&tx, ahead)?
        {
            return Err(StoreError::PreparedOtherwise(item.key.clone()));
        }
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, 'finalize_requested', 'review', 'review', ?3)",
            params![item.id, now, format!("finalizer {}", request.agent)],
        )?;
        if let Some(grounds) = grounds {
            // After the request, or that would look like the decision of a human.
            tx.execute(
                "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
                 VALUES (?1, ?2, ?3, 'review', 'review', ?4)",
                params![item.id, now, EventKind::AutoAccepted.as_str(), grounds],
            )?;
        }
        tx.commit()?;

        self.finalize_by_id(finalize_id)?
            .ok_or_else(|| StoreError::FinalizeNotFound(request.key.to_string()))
    }

    /// Take down that the Finalizer of a round has its brief.
    pub fn finalizer_is_briefed(&self, finalize_id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE item_finalize SET briefed_at = ?1 WHERE id = ?2",
            params![now_rfc3339(), finalize_id],
        )?;
        Ok(())
    }

    /// [`Self::finish_finalize_as_seen`], whatever the agent has reported.
    #[cfg(test)]
    pub fn finish_finalize(
        &mut self,
        board_id: i64,
        key: &str,
        token: &str,
        note: Option<&str>,
        merge_commit: Option<&str>,
    ) -> Result<FinalizeOutcome, StoreError> {
        self.finish_finalize_as_seen(board_id, key, token, note, merge_commit, None)
    }

    /// Complete a finalize round: clear the implementation link and move the
    /// item from Review to Done in one transaction.
    ///
    /// `reports` is how often the agent of the item has reported during the merge, as far as the
    /// caller has looked at that. If there is another report by now, this changes nothing and is
    /// [`StoreError::ReportedMeanwhile`]: Done cannot be taken back, and nobody would look at what
    /// is new any more. `None` if that does not matter.
    pub fn finish_finalize_as_seen(
        &mut self,
        board_id: i64,
        key: &str,
        token: &str,
        note: Option<&str>,
        merge_commit: Option<&str>,
        reports: Option<u32>,
    ) -> Result<FinalizeOutcome, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let finalize = merge_of(&tx, &item, token)?;
        if item.status != Status::Review {
            return Err(StoreError::ItemNotInReview(item.status));
        }
        if reports.is_some_and(|seen| seen != finalize.reports) {
            return Err(StoreError::ReportedMeanwhile(item.key));
        }

        let now = now_rfc3339();
        let note = clean_text(note);
        let event_note = match note.as_deref() {
            Some(note) => format!("finalizer {}: {note}", finalize.agent),
            None => format!("finalizer {}", finalize.agent),
        };
        tx.execute(
            "UPDATE item_finalize
             SET state = 'completed', note = ?1, finished_at = ?2, merge_commit = ?4
             WHERE id = ?3 AND state = 'pending'",
            params![note, now, finalize.id, merge_commit],
        )?;
        clear_link(&tx, item.id)?;
        apply_transition(
            &tx,
            &item,
            Status::Done,
            None,
            EventKind::Finalized,
            Some(&event_note),
        )?;
        tx.commit()?;

        let finalize = self
            .finalize_by_id(finalize.id)?
            .ok_or_else(|| StoreError::FinalizeNotFound(key.to_string()))?;
        let item = self
            .get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        Ok(FinalizeOutcome { finalize, item })
    }

    /// Mark a finalize round failed; the item stays in Review.
    pub fn fail_finalize(
        &mut self,
        board_id: i64,
        key: &str,
        token: &str,
        note: Option<&str>,
    ) -> Result<ItemFinalize, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let id = record_failure(&tx, &item, token, note)?;
        tx.commit()?;
        self.finalize_by_id(id)?
            .ok_or_else(|| StoreError::FinalizeNotFound(key.to_string()))
    }

    /// The same for a merge that needs a change to the item. If it was accepted
    /// without a human, Automatic Review goes on with it: it returns the item for
    /// Rework, or stops where it has done so `max_rework` times in a row. Otherwise
    /// there is none, and the human who accepted the item decides.
    pub fn fail_finalize_for_rework(
        &mut self,
        board_id: i64,
        key: &str,
        token: &str,
        unmerged: Unmerged<'_>,
    ) -> Result<(ItemFinalize, Option<AutoReview>), StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        // The failure ends the acceptance.
        let events = events_of(&tx, item.id)?;
        let automatic = automatic_acceptance(&events).is_some();
        let id = record_failure(&tx, &item, token, Some(unmerged.note))?;
        let next = automatic
            .then(|| return_next(&tx, item.id, &events, &unmerged))
            .transpose()?;
        tx.commit()?;
        let finalize = self
            .finalize_by_id(id)?
            .ok_or_else(|| StoreError::FinalizeNotFound(key.to_string()))?;
        Ok((finalize, next))
    }

    /// Cancel a pending finalize round, or take the item out of the Merge Queue; it stays
    /// in Review.
    pub fn cancel_finalize(
        &mut self,
        board_id: i64,
        key: &str,
        note: Option<&str>,
    ) -> Result<ItemFinalize, StoreError> {
        let item = self
            .get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let not_found = || StoreError::FinalizeNotFound(key.to_string());
        let open = match pending_finalize(&self.conn, item.id)? {
            Some(pending) => Some(pending),
            None => queued_finalize(&self.conn, item.id)?,
        };
        let finalize = open.ok_or_else(not_found)?;
        if !self.cancel_finalize_round(finalize.id, note)? {
            return Err(not_found());
        }
        self.finalize_by_id(finalize.id)?.ok_or_else(not_found)
    }

    /// The same for the round `id`, and for no other: `false` if it was over already.
    ///
    /// Until its Finalizer has started, the Automatic Review that accepted the item goes
    /// on. It is over as well then, or it would tell the human that the item could not
    /// be accepted.
    pub fn cancel_finalize_round(
        &mut self,
        id: i64,
        note: Option<&str>,
    ) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let queued = finalize_by_id(&tx, id)?.is_some_and(|round| round.is_queued());
        let note = note.or(queued.then_some(event_note::UNQUEUED));
        let cancelled = cancel_round(&tx, id, note)?;
        if cancelled && let Some(round) = finalize_by_id(&tx, id)? {
            forget_acceptance(&tx, round.item_id)?;
        }
        tx.commit()?;
        Ok(cancelled)
    }

    /// Take back a round whose Finalizer did not start, unless it is over already. An
    /// Automatic Review that accepted the item still has to say so.
    ///
    /// The history knows of the round once the Finalizer has had its tab.
    pub fn abandon_finalize(&mut self, id: i64, note: &str) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        match finalize_by_id(&tx, id)?.filter(ItemFinalize::is_queued) {
            Some(queued) => drop_from_queue(&tx, queued.item_id, Some(note))?,
            None => cancel_round(&tx, id, Some(note))?,
        };
        tx.commit()?;
        Ok(())
    }

    /// Latest finalize round for an item, pending or finished.
    ///
    /// Scoped to the current Review visit while the item is in Review, like
    /// [`Store::current_review`]; older rounds remain in the history.
    pub fn current_finalize(&self, item_id: i64) -> Result<Option<ItemFinalize>, StoreError> {
        latest_finalize(&self.conn, item_id)
    }

    /// The pending round that a human has to wait for or cancel before they return,
    /// accept or review the item.
    pub fn blocking_finalize(&self, item_id: i64) -> Result<Option<ItemFinalize>, StoreError> {
        blocking_finalize(&self.conn, item_id)
    }

    /// Whether the Finalizer of a pending round has given up its place without a result: it
    /// has stopped, or it waits for the human. Its result may still come, but the merge queue
    /// does not wait for it.
    pub fn finalizer_gave_up(&self, finalize_id: i64) -> Result<bool, StoreError> {
        let query = "SELECT EXISTS (
                       SELECT 1 FROM item_finalize
                       WHERE id = ?1 AND state = 'pending'
                         AND (stopped_at IS NOT NULL OR waiting_since IS NOT NULL))";
        Ok(self
            .conn
            .query_row(query, [finalize_id], |row| row.get(0))?)
    }

    /// A human goes on with an item without whoever has stopped before saying what
    /// became of it, be it a Reviewer (see [`Store::take_over_review`]) or a
    /// Finalizer. What either of them says from now on comes too late. An item in the
    /// Merge Queue leaves it, whoever has accepted it.
    pub fn take_over_item(&mut self, item_id: i64) -> Result<(), StoreError> {
        self.take_over_review(item_id)?;
        let tx = self.write_tx()?;
        leave_queue(&tx, item_id, event_note::UNQUEUED_BY_HUMAN)?;
        let now = now_rfc3339();
        let note = "a human went on without its result";
        let cancelled = tx.execute(
            "UPDATE item_finalize SET state = 'cancelled', note = ?1, finished_at = ?2
             WHERE item_id = ?3 AND state = 'pending' AND stopped_at IS NOT NULL",
            params![note, now, item_id],
        )?;
        if cancelled > 0 {
            tx.execute(
                "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
                 VALUES (?1, ?2, 'finalize_cancelled', 'review', 'review', ?3)",
                params![item_id, now, note],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Take down that the agent of an item has reported while it is being merged: its Finalizer
    /// has the checkout for itself. `false` if the item is not being merged.
    ///
    /// A Completion Report does that by itself. This is for a move to Review without one.
    pub fn report_during_merge(&self, item_id: i64) -> Result<bool, StoreError> {
        report_during_merge(&self.conn, item_id)
    }

    /// The merges that are over, and during which the agent of the item has reported, if nobody
    /// has looked at that yet: with the keys of the items, and with the Herdr session of the
    /// Finalizer if that is another one than this.
    pub fn reports_after_merge(
        &self,
        board_id: i64,
    ) -> Result<Vec<(String, ItemFinalize, Option<String>)>, StoreError> {
        let server = round_server("f.herdr_socket");
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT i.key, {FINALIZE_COLUMNS}, {server} AS server FROM item_finalize f
             JOIN item i ON i.id = f.item_id
             WHERE i.board_id = ?1 AND i.status = 'review' AND i.archived_at IS NULL
               AND {REPORTED_MEANWHILE}
             ORDER BY f.id"
        ))?;
        let rows = stmt.query_map([board_id], |row| {
            Ok((row.get("key")?, map_finalize(row)?, other_server(row)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Nothing follows from what was reported during the merge `id`.
    pub fn settle_report(&self, id: i64) -> Result<(), StoreError> {
        self.conn
            .execute("UPDATE item_finalize SET reports = 0 WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Every finalize round for an item, oldest first.
    pub fn finalizes_for_item(&self, item_id: i64) -> Result<Vec<ItemFinalize>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {FINALIZE_COLUMNS} FROM item_finalize f
             WHERE f.item_id = ?1 ORDER BY f.id ASC"
        ))?;
        let rows = stmt.query_map([item_id], map_finalize)?;
        let mut finalizes = Vec::new();
        for row in rows {
            finalizes.push(row?);
        }
        Ok(finalizes)
    }

    /// The commits at which the Base Branch was once items of a board were merged, with the ids of
    /// the items. One that was merged again after a Rework has several.
    pub fn merge_commits(&self, board_id: i64) -> Result<Vec<(i64, String)>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT f.item_id, f.merge_commit FROM item_finalize f JOIN item i ON i.id = f.item_id
             WHERE i.board_id = ?1 AND f.state = 'completed' AND f.merge_commit IS NOT NULL",
        )?;
        let rows = stmt.query_map([board_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Latest finalize per item for one board, keyed by item id.
    ///
    /// Scoped to the current Review visit the same way as review rounds: a
    /// finalize from an earlier visit is history, not the live state.
    pub fn current_finalizes(
        &self,
        board_id: i64,
    ) -> Result<HashMap<i64, ItemFinalize>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {FINALIZE_COLUMNS} FROM item_finalize f
             JOIN item i ON i.id = f.item_id
             WHERE i.board_id = ?1
               AND (i.status <> 'review' OR f.superseded_at IS NULL)
               AND f.id = (
                 SELECT MAX(f2.id) FROM item_finalize f2 WHERE f2.item_id = f.item_id
               )"
        ))?;
        let rows = stmt.query_map([board_id], map_finalize)?;
        let mut finalizes = HashMap::new();
        for row in rows {
            let finalize = row?;
            finalizes.insert(finalize.item_id, finalize);
        }
        Ok(finalizes)
    }

    /// Finished finalize rounds whose finalizer tab has not been closed yet.
    ///
    /// Every terminal round is returned, not just the latest one, so retries
    /// that left older tabs behind are cleaned up too. The cleanup pass nulls
    /// `tab_id` after closing so the row is not revisited.
    pub fn finalizes_with_open_tabs(&self, board_id: i64) -> Result<Vec<ItemFinalize>, StoreError> {
        let here = round_on_this_server("f.herdr_socket");
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {FINALIZE_COLUMNS} FROM item_finalize f
             JOIN item i ON i.id = f.item_id
             WHERE i.board_id = ?1
               AND f.state NOT IN ('queued', 'pending')
               AND f.tab_id IS NOT NULL
               AND {here}
             ORDER BY f.id ASC"
        ))?;
        let rows = stmt.query_map(params![board_id, this_server()], map_finalize)?;
        let mut finalizes = Vec::new();
        for row in rows {
            finalizes.push(row?);
        }
        Ok(finalizes)
    }

    /// Forget a finalizer tab after it was closed (or was already gone).
    pub fn clear_finalize_tab(&self, finalize_id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE item_finalize SET tab_id = NULL WHERE id = ?1",
            [finalize_id],
        )?;
        Ok(())
    }

    /// The pending rounds with a Finalizer in the Herdr session of these agents, with the
    /// keys of their items.
    fn pending_finalizes(
        &self,
        board_id: i64,
        agents: Agents<'_>,
    ) -> Result<Vec<(String, ItemFinalize)>, StoreError> {
        let theirs = in_session(&round_server("f.herdr_socket"));
        let mut stmt = self.conn.prepare(&format!(
            "SELECT i.key, {FINALIZE_COLUMNS} FROM item_finalize f
             JOIN item i ON i.id = f.item_id
             WHERE i.board_id = ?1 AND f.state = 'pending' AND {theirs}"
        ))?;
        let session = params![board_id, agents.server(), this_server()];
        let rows = stmt.query_map(session, |row| Ok((row.get("key")?, map_finalize(row)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Cancel pending finalize rounds whose finalizer agent disappeared.
    pub fn abort_stale_finalizes(
        &mut self,
        board_id: i64,
        live: &[AgentStateUpdate],
    ) -> Result<Vec<String>, StoreError> {
        self.abort_finalizes_without(board_id, Agents::Here(live))
    }

    /// The same for the Finalizers that were in the Herdr session `socket`, which is gone.
    pub fn abort_finalizes_of_gone_session(
        &mut self,
        board_id: i64,
        socket: &str,
    ) -> Result<Vec<String>, StoreError> {
        self.abort_finalizes_without(board_id, Agents::Gone(socket))
    }

    fn abort_finalizes_without(
        &mut self,
        board_id: i64,
        agents: Agents<'_>,
    ) -> Result<Vec<String>, StoreError> {
        let now = Timestamp::now();
        let now_text = now_rfc3339();
        let mut aborted = Vec::new();
        for (key, finalize) in self.pending_finalizes(board_id, agents)? {
            let fresh = finalize
                .requested_at
                .parse::<Timestamp>()
                .map(|at| now.duration_since(at) < review_settle_grace())
                .unwrap_or(true);
            let mut listed = agents.listed().iter();
            if fresh || listed.any(|agent| agent.is_finalizer_of(&finalize)) {
                continue;
            }

            let tx = self.write_tx()?;
            // A human may have gone on without it, and have started another one.
            let cancelled = tx.execute(
                "UPDATE item_finalize
                 SET state = 'cancelled', note = 'finalizer exited', finished_at = ?1
                 WHERE id = ?2 AND state = 'pending'",
                params![now_text, finalize.id],
            )?;
            if cancelled == 0 {
                continue;
            }
            // Whoever has heard that it stopped knows that they have to go on.
            tx.execute(
                "INSERT INTO item_event
                   (item_id, at, kind, from_status, to_status, note, announced_at)
                 VALUES (?1, ?2, 'finalize_aborted', 'review', 'review', ?3,
                         CASE WHEN ?4 THEN (
                           SELECT announced_at FROM item_event
                           WHERE item_id = ?1 AND kind = 'finalize_stopped'
                           ORDER BY id DESC LIMIT 1
                         ) END)",
                params![
                    finalize.item_id,
                    now_text,
                    format!("finalizer {} exited without finishing", finalize.agent),
                    finalize.has_stopped()
                ],
            )?;
            tx.commit()?;
            aborted.push(key);
        }
        Ok(aborted)
    }

    /// Leave it to the human where a Finalizer has ended its turn without a result:
    /// it may have a question, or have forgotten to record one. Returns those rounds
    /// with the keys of their items.
    ///
    /// One that has ended its turn only until its tests are through has not stopped, and
    /// neither has one whose tests have only just ended, see [`ItemChecks`].
    ///
    /// The round stays pending, because the result can still come. Once the Finalizer
    /// goes on, it does not need the human until it stops again. This writes only if
    /// one has stopped or gone on.
    #[cfg(test)]
    pub fn record_stopped_finalizers(
        &mut self,
        board_id: i64,
        live: &[AgentStateUpdate],
    ) -> Result<Vec<(String, ItemFinalize)>, StoreError> {
        self.record_stopped_finalizers_at(
            board_id,
            live,
            Timestamp::now(),
            crate::domain::DEFAULT_TEST_LIMIT,
        )
    }

    /// The same, judged as of `now`, with `limit` how long a test counts. The event hook passes
    /// the same moment to [`Self::finalizer_settles_in`], so that a stop it has to wait for is not
    /// missed.
    pub fn record_stopped_finalizers_at(
        &mut self,
        board_id: i64,
        live: &[AgentStateUpdate],
        now: Timestamp,
        limit: SignedDuration,
    ) -> Result<Vec<(String, ItemFinalize)>, StoreError> {
        let mut stopped = Vec::new();
        let tests = AgentTests::load(&self.conn, board_id, now, limit)?;
        for (key, finalize) in self.pending_finalizes(board_id, Agents::Here(live))? {
            let Some(agent) = find_finalizer(&finalize, live) else {
                continue;
            };
            let tests = tests.of_merge(&finalize);
            if finalize.has_stopped() {
                // Its turn may be over again before anybody has seen it at work.
                let waits = agent.status.is_at_rest() && tests == ItemChecks::Running;
                if waits || agent.status == AgentStatus::Working {
                    self.finalizer_goes_on(&finalize)?;
                }
            } else if agent.status.is_at_rest()
                && settles_in(&finalize, now).is_none_or(|wait| !wait.is_positive())
                && tests.excuse_for(now).is_none()
                && self.finalizer_stops(&finalize)?
            {
                stopped.push((key, finalize));
            }
        }
        Ok(stopped)
    }

    /// Leave a merge to the human: its Finalizer has ended its turn. `false` when it has
    /// recorded a result, or another process was faster.
    pub(super) fn finalizer_stops(&mut self, finalize: &ItemFinalize) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let now = now_rfc3339();
        let changed = tx.execute(
            "UPDATE item_finalize SET stopped_at = ?1
             WHERE id = ?2 AND state = 'pending' AND stopped_at IS NULL",
            params![now, finalize.id],
        )?;
        if changed == 1 {
            tx.execute(
                "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
                 VALUES (?1, ?2, 'finalize_stopped', 'review', 'review', ?3)",
                params![finalize.item_id, now, finalize.stopped_because()],
            )?;
        }
        tx.commit()?;
        Ok(changed == 1)
    }

    fn finalizer_goes_on(&mut self, finalize: &ItemFinalize) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        tx.execute(
            "UPDATE item_finalize SET stopped_at = NULL WHERE id = ?1 AND state = 'pending'",
            [finalize.id],
        )?;
        // It is no news any more, should nobody have been told.
        tx.execute(
            "UPDATE item_event SET announced_at = at
             WHERE announced_at IS NULL AND item_id = ?1 AND kind = 'finalize_stopped'",
            [finalize.item_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// How long to wait before looking again whether the Finalizer in `pane_id` has
    /// stopped, if it seems to have: no event will follow then, nor when its tests are through.
    /// It is worked out as of `now`, the same moment at which
    /// [`Self::record_stopped_finalizers_at`] judged it. One whose grace is over is looked at
    /// again at once, not never, unless it has stopped already.
    pub fn finalizer_settles_in(
        &self,
        board_id: i64,
        pane_id: &str,
        live: &[AgentStateUpdate],
        now: Timestamp,
        limit: SignedDuration,
    ) -> Result<Option<SettlesIn>, StoreError> {
        let rests = |finalize: &ItemFinalize| {
            find_finalizer(finalize, live).is_some_and(|agent| {
                agent.pane_id.as_deref() == Some(pane_id) && agent.status.is_at_rest()
            })
        };
        // One that is still being started normally gets its brief long before the limit.
        let grace = review_settle_grace();
        let tests = AgentTests::load(&self.conn, board_id, now, limit)?;
        let mut longest: Option<SettlesIn> = None;
        for (_, finalize) in self.pending_finalizes(board_id, Agents::Here(live))? {
            if finalize.has_stopped() || !rests(&finalize) {
                continue;
            }
            let settles =
                settles_in(&finalize, now).map(|wait| wait.max(SignedDuration::ZERO).min(grace));
            let tests = tests.of_merge(&finalize);
            let excuse = tests.excuse_for(now);
            let wait = match tests {
                ItemChecks::Running => excuse.map(|excuse| SettlesIn {
                    checks_running: Some(settles.map_or(excuse, |it| it.max(excuse))),
                    ..SettlesIn::default()
                }),
                ItemChecks::Ended(_) => settles.max(excuse).map(|wait| SettlesIn {
                    checks_ended: Some(wait),
                    ..SettlesIn::default()
                }),
                ItemChecks::None => settles.map(|wait| SettlesIn {
                    settle: Some(wait),
                    ..SettlesIn::default()
                }),
            };
            let Some(wait) = wait else {
                continue;
            };
            longest = Some(longest.map_or(wait, |it| it.joined(wait)));
        }
        Ok(longest)
    }

    pub fn finalize_by_id(&self, id: i64) -> Result<Option<ItemFinalize>, StoreError> {
        finalize_by_id(&self.conn, id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{FinalizeState, Status};
    use crate::store::sqlite::error::StoreError;
    use crate::store::sqlite::reviews::NewReview;
    use crate::store::sqlite::test_support::*;

    #[test]
    fn a_finalize_from_an_earlier_review_visit_is_not_current() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "reopened after finalize");
        start_test_finalize(&mut store, board.id, &item.key);
        store
            .finish_finalize(board.id, &item.key, "finalize-token", Some("merged"), None)
            .expect("finish");

        // Reopening a Done item and returning it to Review starts a new visit.
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("reopen");
        store
            .move_item(board.id, &item.key, Status::Review)
            .expect("back to review");

        assert!(store.current_finalize(item.id).unwrap().is_none());
        assert!(
            !store
                .current_finalizes(board.id)
                .unwrap()
                .contains_key(&item.id)
        );
        assert_eq!(store.finalizes_for_item(item.id).unwrap().len(), 1);
    }

    #[test]
    fn finalize_moves_to_done_and_clears_the_implementation_link() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "finalize me");
        start_test_finalize(&mut store, board.id, &item.key);

        let outcome = store
            .finish_finalize(board.id, &item.key, "finalize-token", Some("merged"), None)
            .expect("finish");
        assert_eq!(outcome.finalize.state, FinalizeState::Completed);
        assert_eq!(outcome.item.status, Status::Done);
        assert!(outcome.item.completed_at.is_some());
        assert!(outcome.item.workspace_id.is_none());
        assert!(outcome.item.tab_id.is_none());
        assert!(outcome.item.pane_id.is_none());
        assert!(outcome.item.agent_name.is_none());

        let events = store.events_for_item(item.id).expect("events");
        assert!(
            events.iter().any(|event| event.kind == "finalized"),
            "missing finalized event: {events:?}"
        );
    }

    #[test]
    fn only_the_round_that_was_meant_is_cancelled() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "merge me");
        let first = start_test_finalize(&mut store, board.id, &item.key);
        assert!(
            store
                .cancel_finalize_round(first.id, Some(" stuck "))
                .unwrap()
        );
        let cancelled = store.finalize_by_id(first.id).unwrap().unwrap();
        assert_eq!(cancelled.state, FinalizeState::Cancelled);
        assert_eq!(cancelled.note.as_deref(), Some("stuck"));
        let events = store.events_for_item(item.id).unwrap().len();

        let second = start_test_finalize(&mut store, board.id, &item.key);
        assert!(!store.cancel_finalize_round(first.id, None).unwrap());
        store.abandon_finalize(first.id, "it did not boot").unwrap();

        let first = store.finalize_by_id(first.id).unwrap().unwrap();
        assert_eq!(first.finished_at, cancelled.finished_at);
        assert_eq!(first.note.as_deref(), Some("stuck"));
        let second = store.finalize_by_id(second.id).unwrap().unwrap();
        assert!(second.is_pending());
        let now = store.events_for_item(item.id).unwrap();
        let cancelled = now.iter().filter(|it| it.kind == "finalize_cancelled");
        assert_eq!((now.len(), cancelled.count()), (events + 1, 1));
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::Review);
    }

    #[test]
    fn finished_finalizes_expose_their_tab_until_cleared() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "cleanup finalize");
        let finalize = start_test_finalize(&mut store, board.id, &item.key);
        store
            .finish_finalize(board.id, &item.key, "finalize-token", None, None)
            .expect("finish");

        let open = store.finalizes_with_open_tabs(board.id).expect("open tabs");
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].tab_id.as_deref(), Some("w20:t1"));

        store.clear_finalize_tab(finalize.id).expect("clear tab");
        assert!(store.finalizes_with_open_tabs(board.id).unwrap().is_empty());
    }

    #[test]
    fn finalize_requires_the_token_and_a_pending_round() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "token finalize");
        start_test_finalize(&mut store, board.id, &item.key);

        let error = store
            .finish_finalize(board.id, &item.key, "wrong", None, None)
            .expect_err("wrong token");
        assert!(
            matches!(error, StoreError::FinalizeTokenMismatch(_)),
            "unexpected error: {error}"
        );
        assert_eq!(
            store.current_finalize(item.id).unwrap().unwrap().state,
            FinalizeState::Pending
        );

        store
            .fail_finalize(board.id, &item.key, "finalize-token", Some("tests failed"))
            .expect("fail");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::Review);
        assert_eq!(
            store.current_finalize(item.id).unwrap().unwrap().state,
            FinalizeState::Failed
        );
        let error = store
            .finish_finalize(board.id, &item.key, "finalize-token", None, None)
            .expect_err("no pending after failure");
        assert!(
            matches!(error, StoreError::FinalizeNotFound(_)),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn a_pending_review_blocks_finalize_start() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "review owns it");
        start_test_review(&mut store, board.id, &item.key);

        let error = store
            .start_finalize(NewFinalize {
                queued: None,
                board_id: board.id,
                key: &item.key,
                agent: "finalize-s-1",
                pane_id: None,
                workspace_id: None,
                tab_id: None,
                token: "t",
                base_ref: None,
                head_ref: None,
                worktree_path: None,
                source_checkout: None,
                auto_review: None,
                ahead: None,
            })
            .expect_err("review must finish first");
        assert!(
            matches!(error, StoreError::PendingReviewBlocksFinalize(_)),
            "unexpected error: {error}"
        );
    }

    /// Done cannot be taken back, and nobody would look at the report any more.
    #[test]
    fn an_item_with_a_report_that_nobody_has_looked_at_is_not_done() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "work");
        start_test_finalize(&mut store, board.id, &item.key);
        let finish = |store: &mut Store, seen: u32| {
            let (key, token) = (&item.key, "finalize-token");
            store.finish_finalize_as_seen(board.id, key, token, None, None, Some(seen))
        };
        // Both in the same second.
        for seen in [0, 1] {
            let reported = store.report_completion(board.id, &item.key, "more", None);
            reported.unwrap();
            let refused = finish(&mut store, seen).unwrap_err();
            let is_late =
                matches!(&refused, StoreError::ReportedMeanwhile(key) if *key == item.key);
            assert!(is_late, "{refused}");
            let round = store.current_finalize(item.id).unwrap().unwrap();
            assert_eq!(
                (round.state, round.reports),
                (FinalizeState::Pending, seen + 1)
            );
        }
        assert_eq!(finish(&mut store, 2).unwrap().item.status, Status::Done);
    }

    #[test]
    fn leaving_review_cancels_the_pending_finalize() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "move away from finalize");
        start_test_finalize(&mut store, board.id, &item.key);

        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("changes requested");
        assert_eq!(
            store.current_finalize(item.id).unwrap().unwrap().state,
            FinalizeState::Cancelled
        );
    }

    #[test]
    fn a_pending_finalize_blocks_review_start() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "finalize owns it");
        start_test_finalize(&mut store, board.id, &item.key);

        let error = store
            .start_review(NewReview {
                auto_review: None,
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
                settled: &[],
            })
            .expect_err("finalize must finish first");
        assert!(
            matches!(error, StoreError::PendingFinalizeBlocksReview(_)),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn a_disappeared_finalizer_aborts_the_pending_round() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "gone finalizer");
        start_test_finalize(&mut store, board.id, &item.key);

        // Within the settle grace the round is left alone.
        let fresh = store
            .abort_stale_finalizes(board.id, &[])
            .expect("abort fresh");
        assert!(fresh.is_empty());
        assert!(
            store
                .current_finalize(item.id)
                .unwrap()
                .is_some_and(|round| round.is_pending())
        );

        store
            .conn
            .execute(
                "UPDATE item_finalize SET requested_at = '2026-01-01T00:00:00Z' WHERE item_id = ?1",
                [item.id],
            )
            .expect("backdate finalize");

        let aborted = store
            .abort_stale_finalizes(board.id, &[])
            .expect("abort stale");
        assert_eq!(aborted, vec![item.key.clone()]);
        let finalize = store.current_finalize(item.id).unwrap().unwrap();
        assert_eq!(finalize.state, FinalizeState::Cancelled);
        assert_eq!(finalize.note.as_deref(), Some("finalizer exited"));
        let events = store.events_for_item(item.id).expect("events");
        assert!(events.iter().any(|event| event.kind == "finalize_aborted"));
    }

    /// The Finalizer that `start_test_finalize` starts.
    fn finalizer(status: &str) -> [AgentStateUpdate; 1] {
        [AgentStateUpdate {
            pane_id: Some("w20:p1".to_string()),
            agent_name: Some("finalize-s-1".to_string()),
            status: AgentStatus::parse(status),
        }]
    }

    fn age(store: &Store, column: &str, secs: i64) {
        let at = Timestamp::now() - SignedDuration::from_secs(secs);
        store
            .conn
            .execute(
                &format!("UPDATE item_finalize SET {column} = ?1 WHERE state = 'pending'"),
                [at.to_string()],
            )
            .expect("age");
    }

    fn count(store: &Store, item: &Item, kind: &str) -> usize {
        let events = store.events_for_item(item.id).expect("events");
        events.iter().filter(|event| event.kind == kind).count()
    }

    /// An item whose Finalizer got its brief a minute ago.
    fn finalizing(store: &mut Store, board_id: i64) -> Item {
        let item = item_in_review(store, board_id, "merge me");
        let round = start_test_finalize(store, board_id, &item.key);
        store.finalizer_is_briefed(round.id).expect("briefed");
        age(store, "briefed_at", 60);
        item
    }

    /// The same, but it has stopped without a result.
    fn stopped(store: &mut Store, board_id: i64) -> Item {
        let item = finalizing(store, board_id);
        let rounds = store.record_stopped_finalizers(board_id, &finalizer("idle"));
        assert_eq!(rounds.expect("record").len(), 1);
        item
    }

    #[test]
    fn a_finalizer_that_stops_without_a_result_is_recorded_once() {
        for status in ["done", "idle"] {
            let dir = tempfile::tempdir().expect("temporary directory");
            let path = dir.path().join("scrum.db");
            let mut store = Store::open(&path).expect("open");
            let board = board(&mut store);
            let item = finalizing(&mut store, board.id);

            let live = finalizer(status);
            let rounds = store.record_stopped_finalizers(board.id, &live).unwrap();
            assert_eq!(rounds.len(), 1, "{status}");
            assert_eq!(rounds[0].0, item.key);
            assert_eq!(count(&store, &item, "finalize_stopped"), 1);
            let round = store.current_finalize(item.id).unwrap().unwrap();
            assert!(round.is_pending() && round.has_stopped());

            // Whoever looks next finds nothing to write.
            let other = Store::open(&path).expect("open again");
            let version = other.data_version().unwrap();
            for status in ["done", "idle", "blocked"] {
                let live = finalizer(status);
                let rounds = store.record_stopped_finalizers(board.id, &live).unwrap();
                assert!(rounds.is_empty());
                assert!(
                    store
                        .abort_stale_finalizes(board.id, &live)
                        .unwrap()
                        .is_empty()
                );
            }
            assert_eq!(other.data_version().unwrap(), version);
        }
    }

    #[test]
    fn a_finalizer_that_stopped_or_waits_for_a_human_has_given_up() {
        let mut store = store();
        let board = board(&mut store);
        let item = finalizing(&mut store, board.id);
        let round = store.current_finalize(item.id).unwrap().unwrap().id;
        assert!(!store.finalizer_gave_up(round).unwrap());
        let blocked = finalizer("blocked");
        store.record_waiting_agents(board.id, &blocked).unwrap();
        assert!(store.finalizer_gave_up(round).unwrap());
        let working = finalizer("working");
        store.record_waiting_agents(board.id, &working).unwrap();
        assert!(!store.finalizer_gave_up(round).unwrap());

        let rounds = store.record_stopped_finalizers(board.id, &finalizer("idle"));
        assert_eq!(rounds.unwrap().len(), 1);
        assert!(store.finalizer_gave_up(round).unwrap());
    }

    #[test]
    fn a_finalizer_that_works_waits_or_has_just_started_has_not_stopped() {
        let mut store = store();
        let board = board(&mut store);
        let item = finalizing(&mut store, board.id);
        let stops = |store: &mut Store, status| {
            let rounds = store.record_stopped_finalizers(board.id, &finalizer(status));
            !rounds.expect("record").is_empty()
        };
        // Escalation tells the human about one that waits for approval.
        for status in ["working", "blocked", "unknown"] {
            assert!(!stops(&mut store, status), "{status}");
        }

        // It may not have begun to read its brief.
        age(&store, "requested_at", 200);
        age(&store, "briefed_at", 5);
        assert!(!stops(&mut store, "idle"));

        // Herdr may still be waiting for its shell or for the agent.
        store
            .conn
            .execute("UPDATE item_finalize SET briefed_at = NULL", [])
            .expect("take back the brief");
        assert!(!stops(&mut store, "idle"));
        assert_eq!(count(&store, &item, "finalize_stopped"), 0);

        // Whoever was to brief it is gone.
        age(&store, "requested_at", BRIEFING_LIMIT_SECS + 1);
        assert!(stops(&mut store, "idle"));
    }

    #[test]
    fn what_a_finalizer_of_another_session_does_is_not_known() {
        for (link, round, is_here) in whereabouts() {
            let mut store = store();
            let board = board(&mut store);
            let item = finalizing(&mut store, board.id);
            age(&store, "requested_at", 60);
            link_in_session(&store, item.id, link.as_deref());
            rounds_in_session(&store, item.id, round.as_deref());
            // An agent there may have the same pane as one here.
            let live = finalizer("idle");
            let stopped = store.record_stopped_finalizers(board.id, &live).unwrap();
            assert_eq!(!stopped.is_empty(), is_here, "{link:?} {round:?}");

            let aborted = store.abort_stale_finalizes(board.id, &[]).expect("abort");
            assert_eq!(!aborted.is_empty(), is_here, "{link:?} {round:?}");
            if !is_here {
                store
                    .cancel_finalize(board.id, &item.key, None)
                    .expect("cancel");
            }
            let open = store.finalizes_with_open_tabs(board.id).expect("open tabs");
            assert_eq!(!open.is_empty(), is_here, "{link:?} {round:?}");
        }
    }

    #[test]
    fn the_result_of_a_finalizer_that_stopped_still_counts() {
        let mut store = store();
        let board = board(&mut store);
        let item = stopped(&mut store, board.id);
        let outcome = store
            .finish_finalize(board.id, &item.key, "finalize-token", Some("merged"), None)
            .expect("finish");
        assert_eq!(outcome.item.status, Status::Done);
        assert_eq!(outcome.finalize.state, FinalizeState::Completed);
        assert!(!outcome.finalize.has_stopped());

        let item = stopped(&mut store, board.id);
        let round = store
            .fail_finalize(board.id, &item.key, "finalize-token", Some("conflicts"))
            .expect("fail");
        assert_eq!(round.state, FinalizeState::Failed);
        assert!(!round.has_stopped());
        assert_eq!(count(&store, &item, "finalize_failed"), 1);
    }

    #[test]
    fn a_finalizer_that_goes_on_can_stop_again() {
        let mut store = store();
        let board = board(&mut store);
        let item = stopped(&mut store, board.id);
        assert!(store.blocking_finalize(item.id).unwrap().is_none());

        let live = finalizer("working");
        let rounds = store.record_stopped_finalizers(board.id, &live).unwrap();
        assert!(rounds.is_empty());
        assert!(store.blocking_finalize(item.id).unwrap().is_some());
        let unannounced: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM item_event
                 WHERE kind = 'finalize_stopped' AND announced_at IS NULL",
                [],
                |row| row.get(0),
            )
            .expect("count");
        assert_eq!(unannounced, 0, "it does not need the human any more");

        let live = finalizer("done");
        let rounds = store.record_stopped_finalizers(board.id, &live).unwrap();
        assert_eq!(rounds.len(), 1);
        assert_eq!(count(&store, &item, "finalize_stopped"), 2);
    }

    #[test]
    fn a_human_goes_on_without_a_finalizer_only_if_it_has_stopped() {
        let mut store = store();
        let board = board(&mut store);
        let item = finalizing(&mut store, board.id);
        store.take_over_item(item.id).expect("take over");
        assert!(store.blocking_finalize(item.id).unwrap().is_some());
        assert_eq!(count(&store, &item, "finalize_cancelled"), 0);

        let live = finalizer("idle");
        let rounds = store.record_stopped_finalizers(board.id, &live).unwrap();
        assert_eq!(rounds.len(), 1);
        for _ in 0..2 {
            store.take_over_item(item.id).expect("take over");
            assert_eq!(count(&store, &item, "finalize_cancelled"), 1);
        }
        let round = store.current_finalize(item.id).unwrap().unwrap();
        assert_eq!(round.state, FinalizeState::Cancelled);
        assert!(!round.has_stopped());
        let late = store.finish_finalize(board.id, &item.key, "finalize-token", None, None);
        assert!(matches!(late, Err(StoreError::FinalizeNotFound(_))));
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::Review);
    }

    #[test]
    fn a_finalizer_that_exits_after_it_stopped_is_no_news() {
        let announced = |store: &Store, kind: &str| -> Option<String> {
            let of = "SELECT announced_at FROM item_event WHERE kind = ?1 ORDER BY id DESC";
            store
                .conn
                .query_row(of, [kind], |row| row.get(0))
                .expect("an event")
        };
        for told in [true, false] {
            let mut store = store();
            let board = board(&mut store);
            let item = stopped(&mut store, board.id);
            age(&store, "requested_at", 60);
            if told {
                store
                    .conn
                    .execute("UPDATE item_event SET announced_at = at", [])
                    .expect("announce");
            }
            let aborted = store.abort_stale_finalizes(board.id, &[]).unwrap();
            assert_eq!(aborted, vec![item.key]);
            assert_eq!(announced(&store, "finalize_aborted").is_some(), told);
        }

        // One that was at work is.
        let mut store = store();
        let board = board(&mut store);
        finalizing(&mut store, board.id);
        age(&store, "requested_at", 60);
        store
            .conn
            .execute("UPDATE item_event SET announced_at = at", [])
            .expect("announce");
        store.abort_stale_finalizes(board.id, &[]).unwrap();
        assert_eq!(announced(&store, "finalize_aborted"), None);
    }

    #[test]
    fn the_hook_waits_only_for_the_finalizer_it_was_told_of() {
        let mut first_store = store();
        let first_board = board(&mut first_store);
        finalizing(&mut first_store, first_board.id);
        let wait = |store: &Store, board_id: i64, pane: &str, status: &str| {
            let live = finalizer(status);
            let wait = store
                .finalizer_settles_in(
                    board_id,
                    pane,
                    &live,
                    Timestamp::now(),
                    crate::domain::DEFAULT_TEST_LIMIT,
                )
                .unwrap();
            wait.and_then(|wait| wait.wait()).map(|wait| wait.as_secs())
        };
        let stopped = first_store
            .record_stopped_finalizers(first_board.id, &finalizer("done"))
            .unwrap();
        assert_eq!(stopped.len(), 1);
        assert_eq!(
            wait(&first_store, first_board.id, "w20:p1", "done"),
            None,
            "it has settled"
        );

        // A finalizer whose grace has only just begun is waited for.
        let mut fresh = store();
        let fresh_board = board(&mut fresh);
        finalizing(&mut fresh, fresh_board.id);
        age(&fresh, "briefed_at", 5);
        let left = wait(&fresh, fresh_board.id, "w20:p1", "done").expect("a while");
        assert!((13..=15).contains(&left), "{left}");
        assert_eq!(wait(&fresh, fresh_board.id, "w20:p1", "working"), None);
        assert_eq!(wait(&fresh, fresh_board.id, "w1:p1", "done"), None);

        // Without a brief it looks again after a while, not after the whole limit.
        fresh
            .conn
            .execute("UPDATE item_finalize SET briefed_at = NULL", [])
            .expect("take back the brief");
        let left = wait(&fresh, fresh_board.id, "w20:p1", "idle").expect("a while");
        assert!(
            left <= crate::domain::agent_sync::REVIEW_SETTLE_GRACE_SECS,
            "{left}"
        );
    }

    /// Herdr can list one agent in the pane of a Finalizer and another one with its name. Whether
    /// it has stopped and how long to wait for that is about the same one, in whatever order they
    /// are listed.
    #[test]
    fn one_of_two_agents_that_match_a_finalizer_counts_for_all_rules() {
        let [in_its_pane] = finalizer("done");
        let in_its_pane = AgentStateUpdate {
            agent_name: Some("renamed".to_string()),
            ..in_its_pane
        };
        let [with_its_name] = finalizer("working");
        let with_its_name = AgentStateUpdate {
            pane_id: Some("w9:p9".to_string()),
            ..with_its_name
        };
        for live in [
            [in_its_pane.clone(), with_its_name.clone()],
            [with_its_name, in_its_pane],
        ] {
            let mut store = store();
            let board = board(&mut store);
            finalizing(&mut store, board.id);
            let wait = |store: &Store, pane: &str| {
                let wait = store.finalizer_settles_in(
                    board.id,
                    pane,
                    &live,
                    Timestamp::now(),
                    crate::domain::DEFAULT_TEST_LIMIT,
                );
                wait.expect("settle time")
            };
            age(&store, "briefed_at", 5);
            assert!(
                wait(&store, "w20:p1")
                    .and_then(|wait| wait.wait())
                    .is_some_and(|wait| wait.is_positive())
            );
            assert_eq!(wait(&store, "w9:p9"), None, "that one is not looked at");

            age(&store, "briefed_at", 60);
            let stopped = store.record_stopped_finalizers(board.id, &live);
            assert_eq!(stopped.expect("record").len(), 1, "{live:?}");
            assert_eq!(wait(&store, "w20:p1"), None, "it has settled");
        }
    }

    /// The hook judges a Finalizer and works out how long to wait from the same moment, and a
    /// grace that ends in between is looked at again at once.
    #[test]
    fn a_grace_that_ends_between_the_judgment_and_the_wait_is_looked_at_again_at_once() {
        let mut store = store();
        let board = board(&mut store);
        finalizing(&mut store, board.id);
        let live = finalizer("idle");
        let briefed = "2026-01-01T00:00:00Z";
        store
            .conn
            .execute(
                "UPDATE item_finalize SET requested_at = ?1, briefed_at = ?1 WHERE state = 'pending'",
                [briefed],
            )
            .expect("set the brief time");
        let briefed: Timestamp = briefed.parse().expect("time");
        let deadline = briefed + review_settle_grace();
        let before = deadline - SignedDuration::from_secs(1);
        let after = deadline + SignedDuration::from_secs(1);

        // The decision still sees the grace: the Finalizer has not stopped.
        let stopped = store
            .record_stopped_finalizers_at(
                board.id,
                &live,
                before,
                crate::domain::DEFAULT_TEST_LIMIT,
            )
            .expect("record stopped");
        assert!(stopped.is_empty());

        // The grace ends before the wait is worked out: look again at once, not never.
        let wait = store
            .finalizer_settles_in(
                board.id,
                "w20:p1",
                &live,
                after,
                crate::domain::DEFAULT_TEST_LIMIT,
            )
            .expect("settle time");
        assert_eq!(
            wait.and_then(|wait| wait.wait()),
            Some(SignedDuration::ZERO)
        );

        // That next look stops it, and afterwards there is nothing to wait for.
        let stopped = store
            .record_stopped_finalizers_at(board.id, &live, after, crate::domain::DEFAULT_TEST_LIMIT)
            .expect("record stopped");
        assert_eq!(stopped.len(), 1);
        let wait = store
            .finalizer_settles_in(
                board.id,
                "w20:p1",
                &live,
                after,
                crate::domain::DEFAULT_TEST_LIMIT,
            )
            .expect("settle time");
        assert_eq!(wait, None);
    }
}
