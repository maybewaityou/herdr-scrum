//! Review rounds run by a reviewer agent on items in Review.

use std::collections::HashMap;

use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde::Serialize;

use super::agents::{
    AgentStateUpdate, Agents, in_session, round_on_this_server, round_server, this_server,
};
use super::auto_review::{WITHOUT_VERDICT, accept_next, end_for_human, review_is_not_due};
use super::error::StoreError;
use super::finalize::{blocking_finalize, pending_finalize};
use super::follow_ups::record_follow_ups;
use super::items::query_item;
use super::merge_queue::leave_queue;
use super::turns::mark_own;
use super::{Store, clean_text, now_rfc3339};
use crate::domain::{
    EntryVerdict, EventKind, EventPayload, FollowUp, FollowUpSource, Item, ItemReview, Message,
    ReviewRequestedPayload, ReviewState, ReviewVerdict, Shortage, ShownItem, Status, event_note,
    review_settle_grace,
};

const REVIEW_COLUMNS: &str = "id, item_id, reviewer_agent, agent_kind, instead_of_json, \
                              reviewer_pane, reviewer_workspace, \
                              reviewer_tab, token, base_ref, head_ref, head_commit, \
                              requested_at, state, note, finished_at, dod_json, criteria_json";

const REVIEW_COLUMNS_QUALIFIED: &str = "r.id, r.item_id, r.reviewer_agent, r.agent_kind, \
                                        r.instead_of_json, r.reviewer_pane, \
                                        r.reviewer_workspace, r.reviewer_tab, r.token, r.base_ref, \
                                        r.head_ref, r.head_commit, r.requested_at, r.state, \
                                        r.note, r.finished_at, r.dod_json, r.criteria_json";

/// The link data created when a reviewer agent is started for an item.
#[derive(Debug, Clone)]
pub struct NewReview<'a> {
    pub board_id: i64,
    pub key: &'a str,
    pub reviewer_agent: &'a str,
    /// Such as `claude`.
    pub agent_kind: &'a str,
    /// Why it is the fallback, if it is.
    pub instead_of: Option<&'a Shortage>,
    pub reviewer_pane: Option<&'a str>,
    pub reviewer_workspace: Option<&'a str>,
    pub reviewer_tab: Option<&'a str>,
    pub token: &'a str,
    pub base_ref: Option<&'a str>,
    pub head_ref: Option<&'a str>,
    /// What the checkout that the Reviewer gets is at.
    pub commit: Option<&'a str>,
    /// The Automatic Review that starts the Reviewer; `None` for a human.
    pub auto_review: Option<i64>,
    /// What the checks have settled about the Definition of Done, so that the Reviewer
    /// need not report it.
    pub settled: &'a [EntryVerdict],
}

/// What comes with the verdict on the item: those on single entries, and Follow-ups.
#[derive(Debug, Clone, Copy, Default)]
pub struct EntryVerdicts<'a> {
    /// The acceptance criteria.
    pub criteria: &'a [EntryVerdict],
    /// The Definition of Done.
    pub dod: &'a [EntryVerdict],
    /// What is worth handling later, one text for each Follow-up.
    pub follow_ups: &'a [String],
}

impl EntryVerdicts<'_> {
    fn to_json(verdicts: &[EntryVerdict]) -> Result<Option<String>, StoreError> {
        if verdicts.is_empty() {
            return Ok(None);
        }
        Ok(Some(serde_json::to_string(verdicts)?))
    }
}

/// The result of recording a reviewer verdict.
#[derive(Debug, Clone, Serialize)]
pub struct ReviewOutcome {
    pub review: ItemReview,
    #[serde(serialize_with = "ShownItem::of")]
    pub item: Item,
    /// All that there are on the item.
    pub follow_ups: Vec<FollowUp>,
}

/// End the item's Review visit: cancel open review, finalize and check rounds, which
/// takes the item out of the Merge Queue,
/// mark every round of the visit superseded, and end its Automatic Review.
///
/// These rounds belong to the Review column, so any path that takes
/// an item out of Review (a move, a sprint close carryover) must call this.
/// Rounds are stamped superseded because the item may come back to Review
/// after rework, and only rounds requested during *that* later visit may
/// surface as the active verdict (see `latest_review`).
pub(super) fn end_review_visit(
    tx: &rusqlite::Transaction<'_>,
    item_id: i64,
    now: &str,
    note: &str,
) -> Result<(), StoreError> {
    for table in ["item_review", "item_finalize", "item_check"] {
        tx.execute(
            &format!(
                "UPDATE {table}
                 SET state = 'cancelled', finished_at = ?1, note = COALESCE(note, ?3)
                 WHERE item_id = ?2 AND state IN ('queued', 'pending', 'running')"
            ),
            params![now, item_id, note],
        )?;
        tx.execute(
            &format!(
                "UPDATE {table} SET superseded_at = ?1
                 WHERE item_id = ?2 AND superseded_at IS NULL"
            ),
            params![now, item_id],
        )?;
    }
    tx.execute(
        "UPDATE auto_review SET superseded_at = ?1
         WHERE item_id = ?2 AND superseded_at IS NULL",
        params![now, item_id],
    )?;
    review_is_not_due(tx, item_id)?;
    Ok(())
}

pub(super) fn pending_review(
    conn: &Connection,
    item_id: i64,
) -> Result<Option<ItemReview>, StoreError> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {REVIEW_COLUMNS} FROM item_review
                 WHERE item_id = ?1 AND state = 'pending'"
            ),
            [item_id],
            map_review,
        )
        .optional()?)
}

/// The pending round of an item, for whoever shows with the `token` that they are its Reviewer.
pub(super) fn review_of(
    tx: &Transaction<'_>,
    item: &Item,
    token: &str,
) -> Result<ItemReview, StoreError> {
    let review =
        pending_review(tx, item.id)?.ok_or_else(|| StoreError::ReviewNotFound(item.key.clone()))?;
    if review.token != token {
        return Err(StoreError::ReviewTokenMismatch(item.key.clone()));
    }
    Ok(review)
}

/// The pending round that keeps a human from returning, accepting or reviewing
/// the item: its Reviewer is at work, or the human has asked for it.
///
/// One that Automatic Review has given up on does not. The human may wait for its
/// verdict or go on without, see [`Store::take_over_review`].
pub(super) fn blocking_review(
    conn: &Connection,
    item_id: i64,
) -> Result<Option<ItemReview>, StoreError> {
    let Some(review) = pending_review(conn, item_id)? else {
        return Ok(None);
    };
    let given_up: bool = conn.query_row(
        &format!(
            "SELECT EXISTS (SELECT 1 FROM auto_review a
                            WHERE a.review_id = ?1 AND {WITHOUT_VERDICT})"
        ),
        [review.id],
        |row| row.get(0),
    )?;
    Ok((!given_up).then_some(review))
}

/// Refuse to return, accept or review `item` while a Reviewer or a Finalizer is at
/// work on it.
pub(super) fn guard_unattended(conn: &Connection, item: &Item) -> Result<(), StoreError> {
    let key = item.key.clone();
    if let Some(review) = blocking_review(conn, item.id)? {
        let agent = review.reviewer_agent;
        return Err(StoreError::UnderReview { key, agent });
    }
    if let Some(finalize) = blocking_finalize(conn, item.id)? {
        let agent = finalize.agent;
        return Err(StoreError::BeingMerged { key, agent });
    }
    Ok(())
}

/// Latest round that still describes the item's current state.
///
/// While the item is in Review, only rounds requested during the current visit
/// count: leaving Review stamps `superseded_at` on the previous visit's
/// rounds, so an old verdict cannot reappear before a new round starts.
/// Outside Review the latest round is returned as context, so the details
/// panel can keep showing the verdict that sent the item here.
fn latest_review(conn: &Connection, item_id: i64) -> Result<Option<ItemReview>, StoreError> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {REVIEW_COLUMNS} FROM item_review
                 WHERE item_id = ?1
                   AND ((SELECT status FROM item WHERE id = ?1) <> 'review'
                        OR superseded_at IS NULL)
                 ORDER BY id DESC LIMIT 1"
            ),
            [item_id],
            map_review,
        )
        .optional()?)
}

fn map_review(row: &Row<'_>) -> rusqlite::Result<ItemReview> {
    let state: String = row.get("state")?;
    let instead_of: Option<String> = row.get("instead_of_json")?;
    Ok(ItemReview {
        id: row.get("id")?,
        item_id: row.get("item_id")?,
        reviewer_agent: row.get("reviewer_agent")?,
        agent_kind: row.get("agent_kind")?,
        instead_of: instead_of.and_then(|json| serde_json::from_str(&json).ok()),
        reviewer_pane: row.get("reviewer_pane")?,
        reviewer_workspace: row.get("reviewer_workspace")?,
        reviewer_tab: row.get("reviewer_tab")?,
        token: row.get("token")?,
        base_ref: row.get("base_ref")?,
        head_ref: row.get("head_ref")?,
        commit: row.get("head_commit")?,
        requested_at: row.get("requested_at")?,
        state: ReviewState::parse(&state).unwrap_or(ReviewState::Cancelled),
        note: row.get("note")?,
        finished_at: row.get("finished_at")?,
        dod: entry_verdicts(row, "dod_json")?,
        criteria: entry_verdicts(row, "criteria_json")?,
    })
}

fn entry_verdicts(row: &Row<'_>, column: &str) -> rusqlite::Result<Vec<EntryVerdict>> {
    let raw: Option<String> = row.get(column)?;
    let verdicts = raw.and_then(|raw| serde_json::from_str(&raw).ok());
    Ok(verdicts.unwrap_or_default())
}

/// `map_review` reads columns by name; the qualified form has the same names,
/// so the join in `abort_reviews_without` can reuse it.
fn map_review_qualified(row: &Row<'_>) -> rusqlite::Result<ItemReview> {
    map_review(row)
}

impl Store {
    /// Record a reviewer agent started for an item in Review.
    ///
    /// The reviewer may not be the implementing agent, and an item can have
    /// only one pending review at a time.
    pub fn start_review(&mut self, request: NewReview<'_>) -> Result<ItemReview, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, request.board_id, request.key)?
            .ok_or_else(|| StoreError::ItemNotFound(request.key.to_string()))?;
        if item.status != Status::Review {
            return Err(StoreError::ItemNotInReview(item.status));
        }
        if item.archived_at.is_some() {
            return Err(StoreError::ItemArchived(item.key.clone()));
        }
        if pending_finalize(&tx, item.id)?.is_some() {
            return Err(StoreError::PendingFinalizeBlocksReview(item.key.clone()));
        }
        // Agent names are the stable identity. A pane can be reused after the
        // implementing agent exits, so comparing panes would reject a valid
        // review in that case.
        if item.agent_name.as_deref() == Some(request.reviewer_agent) {
            return Err(StoreError::ReviewSelfAgent(item.key.clone()));
        }
        if pending_review(&tx, item.id)?.is_some() {
            return Err(StoreError::ReviewAlreadyPending(item.key.clone()));
        }
        // Whoever wants to know more does not want it merged meanwhile.
        leave_queue(&tx, item.id, event_note::UNQUEUED_BY_HUMAN)?;

        let now = now_rfc3339();
        let instead_of = request.instead_of.map(serde_json::to_string).transpose()?;
        tx.execute(
            "INSERT INTO item_review
               (item_id, reviewer_agent, reviewer_pane, reviewer_workspace,
                reviewer_tab, token, base_ref, head_ref, head_commit, requested_at, state,
                herdr_socket, dod_json, agent_kind, instead_of_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'pending', ?11, ?12, ?13, ?14)",
            params![
                item.id,
                request.reviewer_agent,
                request.reviewer_pane,
                request.reviewer_workspace,
                request.reviewer_tab,
                request.token,
                request.base_ref,
                request.head_ref,
                request.commit,
                now,
                this_server(),
                EntryVerdicts::to_json(request.settled)?,
                request.agent_kind,
                instead_of
            ],
        )?;
        let review_id = tx.last_insert_rowid();
        if let Some(id) = request.auto_review {
            // Right away: a pending round of its own must never look like that of
            // a human, and a new report has to find the Reviewer it cancels.
            let linked = tx.execute(
                "UPDATE auto_review SET review_id = ?1
                 WHERE id = ?2 AND step = 'asking' AND superseded_at IS NULL",
                params![review_id, id],
            )?;
            if linked == 0 {
                return Err(StoreError::AutoReviewOver(item.key.clone()));
            }
        } else {
            end_for_human(&tx, item.id)?;
        }
        let note = match request.instead_of {
            Some(shortage) => shortage.fallback(request.reviewer_agent, request.agent_kind),
            None => Message::new(event_note::VERDICT, [request.reviewer_agent.to_string()]),
        };
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note, payload_json)
             VALUES (?1, ?2, 'review_requested', 'review', 'review', ?3, ?4)",
            params![
                item.id,
                now,
                note.to_string(),
                EventPayload::ReviewRequested(ReviewRequestedPayload {
                    agent_kind: request.agent_kind.to_string(),
                })
                .to_json_for(EventKind::ReviewRequested),
            ],
        )?;
        tx.commit()?;

        self.review_by_id(review_id)?
            .ok_or_else(|| StoreError::ReviewNotFound(request.key.to_string()))
    }

    /// Record a reviewer verdict.
    ///
    /// The item stays in Review in any case. `auto_done` is the `review.auto_done`
    /// policy: when set, an approval is followed by [`AutoReviewStep::Accepting`],
    /// which some process that reaches Herdr carries out. Otherwise a human accepts
    /// the item with the `d` / `item move ... done` path.
    ///
    /// `entries` replaces what [`NewReview::settled`] had, see
    /// [`complete_verdicts`](crate::domain::complete_verdicts).
    ///
    /// [`AutoReviewStep::Accepting`]: crate::domain::AutoReviewStep::Accepting
    #[allow(clippy::too_many_arguments)]
    pub fn finish_review(
        &mut self,
        board_id: i64,
        key: &str,
        verdict: ReviewVerdict,
        note: Option<&str>,
        token: &str,
        auto_done: bool,
        entries: EntryVerdicts<'_>,
    ) -> Result<ReviewOutcome, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let review = review_of(&tx, &item, token)?;
        if item.status != Status::Review {
            return Err(StoreError::ItemNotInReview(item.status));
        }

        let now = now_rfc3339();
        let note = clean_text(note);
        let event_note = match note.as_deref() {
            Some(note) => Message::new(
                event_note::VERDICT_WITH_NOTE,
                [review.reviewer_agent.clone(), note.to_string()],
            ),
            None => Message::new(event_note::VERDICT, [review.reviewer_agent.clone()]),
        }
        .to_string();
        let state = verdict.state();
        let dod_json = EntryVerdicts::to_json(entries.dod)?;
        let criteria_json = EntryVerdicts::to_json(entries.criteria)?;
        tx.execute(
            "UPDATE item_review SET state = ?1, note = ?2, finished_at = ?3, dod_json = ?4,
                                    criteria_json = ?5
             WHERE id = ?6 AND state = 'pending'",
            params![
                state.as_str(),
                note,
                now,
                dod_json,
                criteria_json,
                review.id
            ],
        )?;

        let kind = match verdict {
            ReviewVerdict::Approved => EventKind::ReviewApproved,
            ReviewVerdict::Rejected => EventKind::ReviewRejected,
        };
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, ?3, 'review', 'review', ?4)",
            params![item.id, now, kind.as_str(), event_note],
        )?;
        record_follow_ups(
            &tx,
            item.id,
            FollowUpSource::Reviewer,
            Some(&review.reviewer_agent),
            entries.follow_ups,
        )?;
        if verdict == ReviewVerdict::Approved && auto_done {
            accept_next(&tx, &review)?;
        }
        tx.commit()?;

        let review = self
            .review_by_id(review.id)?
            .ok_or_else(|| StoreError::ReviewNotFound(key.to_string()))?;
        let item = self
            .get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let follow_ups = self.follow_ups_of_item(item.id)?;
        Ok(ReviewOutcome {
            review,
            item,
            follow_ups,
        })
    }

    /// Cancel a pending review without a verdict. `caller_pane` is the Herdr pane
    /// the request comes from: the human has to be notified if it was the Reviewer
    /// who gives up.
    pub fn cancel_review(
        &mut self,
        board_id: i64,
        key: &str,
        note: Option<&str>,
        caller_pane: Option<&str>,
    ) -> Result<ItemReview, StoreError> {
        let item = self
            .get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let not_found = || StoreError::ReviewNotFound(key.to_string());
        let review = pending_review(&self.conn, item.id)?.ok_or_else(not_found)?;
        if !self.cancel_review_round(review.id, note, caller_pane)? {
            return Err(not_found());
        }
        self.review_by_id(review.id)?.ok_or_else(not_found)
    }

    /// The same for the round `id`, and for no other: `false` if it was over already.
    pub fn cancel_review_round(
        &mut self,
        id: i64,
        note: Option<&str>,
        caller_pane: Option<&str>,
    ) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let now = now_rfc3339();
        let note = clean_text(note);
        let cancelled = tx.execute(
            "UPDATE item_review SET state = 'cancelled', note = ?1, finished_at = ?2
             WHERE id = ?3 AND state = 'pending'",
            params![note, now, id],
        )?;
        if cancelled == 0 {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             SELECT item_id, ?1, 'review_cancelled', 'review', 'review', ?2
             FROM item_review WHERE id = ?3",
            params![
                now,
                note.as_deref().unwrap_or(event_note::REVIEW_CANCELLED),
                id
            ],
        )?;
        let event = tx.last_insert_rowid();
        let reviewer_pane: Option<String> = tx.query_row(
            "SELECT reviewer_pane FROM item_review WHERE id = ?1",
            [id],
            |row| row.get(0),
        )?;
        if caller_pane.is_none() || caller_pane != reviewer_pane.as_deref() {
            mark_own(&tx, event)?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Take back a round whose Reviewer did not start, unless it is over already.
    pub fn abandon_review(&mut self, id: i64, note: &str) -> Result<(), StoreError> {
        // Whoever wanted it gets the error, and the item is where it was before. So
        // the human need not be told.
        self.cancel_review_round(id, Some(note), None)?;
        Ok(())
    }

    /// Latest review round for an item, pending or finished.
    ///
    /// In Review this is scoped to the current visit: a round from an earlier
    /// visit is superseded and not returned, even though it stays in
    /// [`Store::reviews_for_item`] history. Outside Review the latest round is
    /// returned so callers can still show the last verdict as context.
    pub fn current_review(&self, item_id: i64) -> Result<Option<ItemReview>, StoreError> {
        latest_review(&self.conn, item_id)
    }

    /// The pending review that a human has to wait for or cancel before they return,
    /// accept or review the item.
    pub fn blocking_review(&self, item_id: i64) -> Result<Option<ItemReview>, StoreError> {
        blocking_review(&self.conn, item_id)
    }

    /// The shortage that the latest review round with a fallback recorded, on any board.
    ///
    /// The quota belongs to the account, so a shortage recorded on one board counts on all of
    /// them. `None` if no round has been the fallback yet.
    pub fn last_shortage(&self) -> Result<Option<Shortage>, StoreError> {
        let recorded: Option<String> = self
            .conn
            .query_row(
                "SELECT instead_of_json FROM item_review
                 WHERE instead_of_json IS NOT NULL
                 ORDER BY requested_at DESC, id DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        Ok(recorded.and_then(|json| serde_json::from_str(&json).ok()))
    }

    /// Refuse to review or accept `item` while a Reviewer or a Finalizer is at work on
    /// it, as [`Store::ensure_reworkable`] does for a Rework.
    pub fn guard_unattended(&self, item: &Item) -> Result<(), StoreError> {
        guard_unattended(&self.conn, item)
    }

    /// Every review round for an item, oldest first.
    pub fn reviews_for_item(&self, item_id: i64) -> Result<Vec<ItemReview>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {REVIEW_COLUMNS} FROM item_review
             WHERE item_id = ?1 ORDER BY id ASC"
        ))?;
        let rows = stmt.query_map([item_id], map_review)?;
        let mut reviews = Vec::new();
        for row in rows {
            reviews.push(row?);
        }
        Ok(reviews)
    }

    /// Latest review per item for one board, keyed by item id.
    ///
    /// Like [`Store::current_review`], an item in Review only reports a round
    /// from the current visit; a finished round from an earlier visit stays in
    /// history but is not painted on the board.
    pub fn current_reviews(&self, board_id: i64) -> Result<HashMap<i64, ItemReview>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {REVIEW_COLUMNS_QUALIFIED} FROM item_review r
             JOIN item i ON i.id = r.item_id
             WHERE i.board_id = ?1
               AND (i.status <> 'review' OR r.superseded_at IS NULL)
               AND r.id = (
                 SELECT MAX(r2.id) FROM item_review r2 WHERE r2.item_id = r.item_id
               )"
        ))?;
        let rows = stmt.query_map([board_id], map_review)?;
        let mut reviews = HashMap::new();
        for row in rows {
            let review = row?;
            reviews.insert(review.item_id, review);
        }
        Ok(reviews)
    }

    /// Finished review rounds whose reviewer tab has not been closed yet.
    ///
    /// `reviewer_tab` is runtime bookkeeping, not history: the cleanup pass
    /// closes the tab and then nulls it, so a released round never comes back
    /// here on the next reload.
    pub fn reviews_with_open_tabs(&self, board_id: i64) -> Result<Vec<ItemReview>, StoreError> {
        let here = round_on_this_server("r.herdr_socket");
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {REVIEW_COLUMNS_QUALIFIED} FROM item_review r
             JOIN item i ON i.id = r.item_id
             WHERE i.board_id = ?1
               AND r.state <> 'pending'
               AND r.reviewer_tab IS NOT NULL
               AND {here}
             ORDER BY r.id ASC"
        ))?;
        let rows = stmt.query_map(params![board_id, this_server()], map_review)?;
        let mut reviews = Vec::new();
        for row in rows {
            reviews.push(row?);
        }
        Ok(reviews)
    }

    /// Forget a reviewer tab after it was closed (or was already gone).
    pub fn clear_review_tab(&self, review_id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE item_review SET reviewer_tab = NULL WHERE id = ?1",
            [review_id],
        )?;
        Ok(())
    }

    /// Cancel pending reviews whose reviewer agent has disappeared.
    ///
    /// Herdr only lists live agents, so a reviewer that exits without calling
    /// `item review finish` would otherwise leave the item permanently locked
    /// out of a second review round. Freshly requested reviews are protected
    /// by a settle window while the agent boots.
    pub fn abort_stale_reviews(
        &mut self,
        board_id: i64,
        live: &[AgentStateUpdate],
    ) -> Result<Vec<String>, StoreError> {
        self.abort_reviews_without(board_id, Agents::Here(live))
    }

    /// The same for the Reviewers that were in the Herdr session `socket`, which is gone.
    pub fn abort_reviews_of_gone_session(
        &mut self,
        board_id: i64,
        socket: &str,
    ) -> Result<Vec<String>, StoreError> {
        self.abort_reviews_without(board_id, Agents::Gone(socket))
    }

    fn abort_reviews_without(
        &mut self,
        board_id: i64,
        agents: Agents<'_>,
    ) -> Result<Vec<String>, StoreError> {
        let pending: Vec<(i64, String, ItemReview)> = {
            let theirs = in_session(&round_server("r.herdr_socket"));
            let mut stmt = self.conn.prepare(&format!(
                "SELECT i.key, {REVIEW_COLUMNS_QUALIFIED} FROM item_review r
                 JOIN item i ON i.id = r.item_id
                 WHERE i.board_id = ?1 AND r.state = 'pending' AND {theirs}"
            ))?;
            let session = params![board_id, agents.server(), this_server()];
            let rows = stmt.query_map(session, |row| {
                Ok((row.get::<_, String>(0)?, map_review_qualified(row)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
                .into_iter()
                .map(|(key, review)| (review.item_id, key, review))
                .collect()
        };

        let now = Timestamp::now();
        let now_text = now_rfc3339();
        let mut aborted = Vec::new();
        for (item_id, key, review) in pending {
            let fresh = review
                .requested_at
                .parse::<Timestamp>()
                .map(|at| now.duration_since(at) < review_settle_grace())
                .unwrap_or(true);
            if fresh {
                continue;
            }
            let alive = agents.listed().iter().any(|it| it.is_reviewer_of(&review));
            if alive {
                continue;
            }

            let tx = self.write_tx()?;
            let cancelled = tx.execute(
                "UPDATE item_review SET state = 'cancelled', note = ?3, finished_at = ?1
                 WHERE item_id = ?2 AND state = 'pending'",
                params![now_text, item_id, ItemReview::EXITED],
            )?;
            if cancelled == 0 {
                continue;
            }
            tx.execute(
                "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
                 VALUES (?1, ?2, 'review_aborted', 'review', 'review', ?3)",
                params![
                    item_id,
                    now_text,
                    Message::new(event_note::REVIEWER_EXITED, [review.reviewer_agent]).to_string()
                ],
            )?;
            tx.commit()?;
            aborted.push(key);
        }
        Ok(aborted)
    }

    pub fn review_by_id(&self, id: i64) -> Result<Option<ItemReview>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {REVIEW_COLUMNS} FROM item_review WHERE id = ?1"),
                [id],
                map_review,
            )
            .optional()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{AutoReviewStep, ReviewState, ReviewVerdict, Status};
    use crate::store::sqlite::error::StoreError;
    use crate::store::sqlite::test_support::*;

    #[test]
    fn review_approval_keeps_the_item_in_review_by_default() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "needs review");
        let review = start_test_review(&mut store, board.id, &item.key);
        assert_eq!(review.state, ReviewState::Pending);

        let outcome = store
            .finish_review(
                board.id,
                &item.key,
                ReviewVerdict::Approved,
                Some("tests pass"),
                "secret-token",
                false,
                EntryVerdicts::default(),
            )
            .expect("finish");
        assert_eq!(outcome.review.state, ReviewState::Approved);
        assert_eq!(outcome.item.status, Status::Review);

        let events = store.events_for_item(item.id).expect("events");
        assert!(
            events
                .iter()
                .any(|event| event.kind == "review_approved" && event.note.is_some()),
            "missing review_approved event: {events:?}"
        );

        // The human gate is unchanged: Review -> Done still works.
        let done = store
            .move_item(board.id, &item.key, Status::Done)
            .expect("human accept");
        assert_eq!(done.status, Status::Done);
    }

    #[test]
    fn done_clears_the_implementation_link() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "accept me");
        assert!(item.workspace_id.is_some());

        let done = store
            .move_item(board.id, &item.key, Status::Done)
            .expect("human accept");
        assert!(done.workspace_id.is_none());
        assert!(done.pane_id.is_none());
        assert!(done.tab_id.is_none());
        assert!(done.agent_name.is_none());
    }

    #[test]
    fn only_the_round_that_was_meant_is_cancelled() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "review me");
        let first = start_test_review(&mut store, board.id, &item.key);
        assert!(
            store
                .cancel_review_round(first.id, Some(" stuck "), None)
                .unwrap()
        );
        let cancelled = store.review_by_id(first.id).unwrap().unwrap();
        assert_eq!(cancelled.state, ReviewState::Cancelled);
        assert_eq!(cancelled.note.as_deref(), Some("stuck"));

        let second = start_test_review(&mut store, board.id, &item.key);
        let events = store.events_for_item(item.id).unwrap().len();
        assert!(!store.cancel_review_round(first.id, None, None).unwrap());

        let first = store.review_by_id(first.id).unwrap().unwrap();
        assert_eq!(first.finished_at, cancelled.finished_at);
        assert_eq!(first.note.as_deref(), Some("stuck"));
        assert!(store.review_by_id(second.id).unwrap().unwrap().is_pending());
        assert_eq!(store.events_for_item(item.id).unwrap().len(), events);
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::Review);
    }

    #[test]
    fn whoever_is_at_work_on_an_item_is_in_the_way() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "busy");
        store.guard_unattended(&item).expect("nobody");

        start_test_review(&mut store, board.id, &item.key);
        let error = store.guard_unattended(&item).expect_err("a Reviewer");
        assert!(matches!(error, StoreError::UnderReview { .. }), "{error}");
        store
            .cancel_review(board.id, &item.key, None, None)
            .unwrap();
        store.guard_unattended(&item).expect("nobody any more");

        start_test_finalize(&mut store, board.id, &item.key);
        let error = store.guard_unattended(&item).expect_err("a Finalizer");
        assert!(matches!(error, StoreError::BeingMerged { .. }), "{error}");
        store.cancel_finalize(board.id, &item.key, None).unwrap();
        store.guard_unattended(&item).expect("nobody any more");
    }

    #[test]
    fn finished_reviews_expose_their_tab_until_cleared() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "cleanup review");
        let review = start_test_review(&mut store, board.id, &item.key);
        store
            .finish_review(
                board.id,
                &item.key,
                ReviewVerdict::Approved,
                None,
                "secret-token",
                false,
                EntryVerdicts::default(),
            )
            .expect("finish");

        let open = store.reviews_with_open_tabs(board.id).expect("open tabs");
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].reviewer_tab.as_deref(), Some("w10:t1"));

        store.clear_review_tab(review.id).expect("clear tab");
        assert!(store.reviews_with_open_tabs(board.id).unwrap().is_empty());
    }

    #[test]
    fn auto_done_has_an_approved_item_accepted_next() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "auto done");
        let round = start_test_review(&mut store, board.id, &item.key);

        let outcome = store
            .finish_review(
                board.id,
                &item.key,
                ReviewVerdict::Approved,
                Some("looks good"),
                "secret-token",
                true,
                EntryVerdicts::default(),
            )
            .expect("finish");
        assert_eq!(outcome.review.state, ReviewState::Approved);
        assert_eq!(outcome.item.status, Status::Review);
        let accepting = store.current_auto_review(item.id).unwrap().expect("one");
        assert_eq!(accepting.step, AutoReviewStep::Accepting);
        assert_eq!(accepting.review_id, Some(round.id));
        assert!(accepting.is_waiting(), "for a process that reaches Herdr");
    }

    #[test]
    fn rejection_keeps_the_item_in_review_with_a_note() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "reject me");
        start_test_review(&mut store, board.id, &item.key);

        let outcome = store
            .finish_review(
                board.id,
                &item.key,
                ReviewVerdict::Rejected,
                Some("missing timeout test"),
                "secret-token",
                true,
                EntryVerdicts::default(),
            )
            .expect("finish");
        assert_eq!(outcome.review.state, ReviewState::Rejected);
        assert_eq!(outcome.item.status, Status::Review);
        assert!(outcome.review.note.as_deref().unwrap().contains("timeout"));

        let events = store.events_for_item(item.id).expect("events");
        let rejected = events
            .iter()
            .find(|event| event.kind == "review_rejected")
            .expect("review_rejected event");
        assert!(rejected.note.as_deref().unwrap().contains("review-s-1"));
    }

    #[test]
    fn finish_requires_the_reviewer_token() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "token guarded");
        start_test_review(&mut store, board.id, &item.key);

        let error = store
            .finish_review(
                board.id,
                &item.key,
                ReviewVerdict::Approved,
                None,
                "wrong-token",
                true,
                EntryVerdicts::default(),
            )
            .expect_err("wrong token must fail");
        assert!(
            matches!(error, StoreError::ReviewTokenMismatch(_)),
            "unexpected error: {error}"
        );
        let review = store
            .current_review(item.id)
            .unwrap()
            .expect("current review");
        assert_eq!(review.state, ReviewState::Pending);
    }

    #[test]
    fn review_rejects_self_review_and_a_second_pending_round() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "self review");

        let error = store
            .start_review(NewReview {
                auto_review: None,
                board_id: board.id,
                key: &item.key,
                reviewer_agent: "scrum-s-1",
                agent_kind: "claude",
                instead_of: None,
                reviewer_pane: Some("w11:p1"),
                reviewer_workspace: Some("w11"),
                reviewer_tab: None,
                token: "t1",
                base_ref: None,
                head_ref: None,
                commit: None,
                settled: &[],
            })
            .expect_err("self review must fail");
        assert!(
            matches!(error, StoreError::ReviewSelfAgent(_)),
            "unexpected error: {error}"
        );

        start_test_review(&mut store, board.id, &item.key);
        let error = store
            .start_review(NewReview {
                auto_review: None,
                board_id: board.id,
                key: &item.key,
                reviewer_agent: "review-s-1-2",
                agent_kind: "claude",
                instead_of: None,
                reviewer_pane: Some("w11:p1"),
                reviewer_workspace: Some("w11"),
                reviewer_tab: None,
                token: "t2",
                base_ref: None,
                head_ref: None,
                commit: None,
                settled: &[],
            })
            .expect_err("second pending review must fail");
        assert!(
            matches!(error, StoreError::ReviewAlreadyPending(_)),
            "unexpected error: {error}"
        );

        store
            .cancel_review(board.id, &item.key, Some("retry"), None)
            .expect("cancel");
        start_test_review(&mut store, board.id, &item.key);
    }

    #[test]
    fn leaving_review_cancels_the_pending_round() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "move away");
        start_test_review(&mut store, board.id, &item.key);

        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("changes requested");
        let review = store.current_review(item.id).unwrap().unwrap();
        assert_eq!(review.state, ReviewState::Cancelled);
    }

    #[test]
    fn a_finished_round_from_an_earlier_review_visit_is_not_current() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "rework after rejection");
        start_test_review(&mut store, board.id, &item.key);
        store
            .finish_review(
                board.id,
                &item.key,
                ReviewVerdict::Rejected,
                Some("missing tests"),
                "secret-token",
                false,
                EntryVerdicts::default(),
            )
            .expect("reject");

        // Request changes and send the item back through the flow. Coming back
        // to Review must not resurrect the rejection before a new round starts.
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("changes requested");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("back to ready");
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("restart");
        store
            .move_item(board.id, &item.key, Status::Review)
            .expect("finish work");

        assert!(store.current_review(item.id).unwrap().is_none());
        assert!(
            !store
                .current_reviews(board.id)
                .unwrap()
                .contains_key(&item.id)
        );
        // The old round is still available as history.
        assert_eq!(store.reviews_for_item(item.id).unwrap().len(), 1);

        let review = start_test_review(&mut store, board.id, &item.key);
        let current = store.current_review(item.id).unwrap().expect("new round");
        assert_eq!(current.id, review.id);
        assert_eq!(store.reviews_for_item(item.id).unwrap().len(), 2);
    }

    #[test]
    fn a_disappeared_reviewer_aborts_the_pending_round() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "gone reviewer");
        start_test_review(&mut store, board.id, &item.key);

        // Within the settle grace the round is left alone.
        let fresh = store
            .abort_stale_reviews(board.id, &[])
            .expect("abort fresh");
        assert!(fresh.is_empty());
        assert!(
            store
                .current_review(item.id)
                .unwrap()
                .is_some_and(|r| r.is_pending())
        );

        // Backdate the request so the settle grace has elapsed.
        store
            .conn
            .execute(
                "UPDATE item_review SET requested_at = '2026-01-01T00:00:00Z' WHERE item_id = ?1",
                [item.id],
            )
            .expect("backdate review");

        let aborted = store
            .abort_stale_reviews(board.id, &[])
            .expect("abort stale");
        assert_eq!(aborted, vec![item.key.clone()]);
        let review = store.current_review(item.id).unwrap().unwrap();
        assert_eq!(review.state, ReviewState::Cancelled);
        assert_eq!(review.note.as_deref(), Some("reviewer exited"));

        let events = store.events_for_item(item.id).expect("events");
        assert!(events.iter().any(|event| event.kind == "review_aborted"));
    }

    /// A human can start a Reviewer from another session than that of the item.
    #[test]
    fn a_reviewer_is_only_missed_and_its_tab_closed_in_its_own_session() {
        for (link, round, is_here) in whereabouts() {
            let mut store = store();
            let board = board(&mut store);
            let item = item_in_review(&mut store, board.id, "work");
            start_test_review(&mut store, board.id, &item.key);
            store
                .conn
                .execute(
                    "UPDATE item_review SET requested_at = '2026-01-01T00:00:00Z'",
                    [],
                )
                .expect("backdate review");
            link_in_session(&store, item.id, link.as_deref());
            rounds_in_session(&store, item.id, round.as_deref());

            let aborted = store.abort_stale_reviews(board.id, &[]).expect("abort");
            assert_eq!(!aborted.is_empty(), is_here, "{link:?} {round:?}");
            if !is_here {
                store
                    .cancel_review(board.id, &item.key, None, None)
                    .expect("cancel");
            }
            let open = store.reviews_with_open_tabs(board.id).expect("open tabs");
            assert_eq!(!open.is_empty(), is_here, "{link:?} {round:?}");
        }
    }

    #[test]
    fn requesting_a_review_requires_review_status() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("not ready for review", None), None)
            .expect("item");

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
            .expect_err("backlog item must not be reviewable");
        assert!(
            matches!(error, StoreError::ItemNotInReview(Status::Backlog)),
            "unexpected error: {error}"
        );
    }

    /// A verdict that another process records while the exit of the Reviewer is handled: the
    /// review did not exit without one, and the history must not say that it did.
    #[test]
    fn a_review_that_ends_while_the_exit_is_handled_is_not_reported_aborted() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, mpsc};

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "reviewed meanwhile");
        let review = start_test_review(&mut store, board.id, &item.key);
        store
            .conn
            .execute(
                "UPDATE item_review SET requested_at = '2026-01-01T00:00:00Z' WHERE id = ?1",
                [review.id],
            )
            .expect("age");

        let mut other = Store::open(&path).expect("other store");
        let (blocked_tx, blocked_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let sent = Arc::new(AtomicBool::new(false));
        let sent_in_handler = sent.clone();
        other
            .conn
            .busy_handler(Some(move |_| {
                if !sent_in_handler.swap(true, Ordering::SeqCst) {
                    let _ = blocked_tx.send(());
                    let _ = release_rx.recv();
                }
                true
            }))
            .expect("busy handler");

        store
            .conn
            .execute_batch("BEGIN IMMEDIATE")
            .expect("hold the write lock");
        let board_id = board.id;
        let handle = std::thread::spawn(move || {
            other
                .abort_stale_reviews(board_id, &[])
                .expect("abort stale reviews")
        });
        blocked_rx
            .recv()
            .expect("the exit wait reaches the write lock");
        store
            .conn
            .execute(
                "UPDATE item_review SET state = 'approved', finished_at = ?2 WHERE id = ?1",
                params![review.id, "2027-01-01T00:00:00Z"],
            )
            .expect("a verdict arrives meanwhile");
        store.conn.execute_batch("COMMIT").expect("commit");
        release_tx.send(()).expect("let the other one go on");
        let aborted = handle.join().expect("thread");

        assert!(aborted.is_empty(), "{aborted:?}");
        let events = store.events_for_item(item.id).expect("events");
        assert!(
            !events.iter().any(|event| event.kind == "review_aborted"),
            "{events:?}"
        );
    }

    #[test]
    fn the_last_shortage_counts_on_every_board() {
        let mut store = store();
        assert_eq!(store.last_shortage().expect("no shortage yet"), None);

        let shortage = |percent| Shortage {
            agent_kind: "codex".to_string(),
            used_up: false,
            used_percent: Some(percent),
            window_minutes: Some(300),
            resets_at: Some("2026-12-31T13:52:50Z".to_string()),
        };
        let first = shortage(90);
        let second = shortage(95);
        for (slug, name, shortage) in [("demo", "Demo", &first), ("other", "Other", &second)] {
            let board = store.get_or_create_board(slug, name, None).expect("board");
            let item = item_in_review(&mut store, board.id, "reviewed by the fallback");
            store
                .start_review(NewReview {
                    auto_review: None,
                    board_id: board.id,
                    key: &item.key,
                    reviewer_agent: "review-s-1",
                    agent_kind: "pi",
                    instead_of: Some(shortage),
                    reviewer_pane: Some("w10:p1"),
                    reviewer_workspace: Some("w10"),
                    reviewer_tab: None,
                    token: "token",
                    base_ref: None,
                    head_ref: None,
                    commit: None,
                    settled: &[],
                })
                .expect("start review");
            assert_eq!(
                store.last_shortage().expect("shortage"),
                Some(shortage.clone())
            );
        }
    }
}
