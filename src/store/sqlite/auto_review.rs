//! How far Automatic Review has come with the items in Review.
//!
//! Like for check rounds, several processes may want to do the same thing at
//! once. Every change therefore only takes effect while the row is in the step
//! it was seen in, and says whether it did.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, Row, Transaction, params};

use super::agents::{on_this_server, this_server};
use super::checks::{end_checks, request_check};
use super::error::StoreError;
use super::reviews::blocking_review;
use super::{Store, now_rfc3339};
use crate::domain::{AutoReview, AutoReviewStep, EventKind, ReworkBy, StopCause};

const COLUMNS: &str = "a.id, a.item_id, a.step, a.requested_at, a.head_commit, a.review_id, \
                       a.reason, a.stop_cause, a.note, a.opened_at, a.workspace_id, a.tab_id";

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
    })
}

/// Where an Automatic Review begins.
#[derive(Debug, Clone, Copy)]
pub enum FirstStep<'a> {
    /// With the checks. `commit` is all that the checkout holds, if it is one.
    Checking {
        commit: Option<&'a str>,
    },
    /// With the Reviewer: there are no checks.
    Asking,
    Stopped(StopCause),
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
    Returning {
        reason: &'a str,
        /// What was found wanting, if that is not what the step before judged.
        commit: Option<&'a str>,
    },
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
            NextStep::Returning { .. } => AutoReviewStep::Returning,
            NextStep::Approved => AutoReviewStep::Approved,
            NextStep::Stopped { .. } => AutoReviewStep::Stopped,
        }
    }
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
             reason = COALESCE(?4, reason), stop_cause = ?5, note = ?6, announced_at = NULL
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
    if changed == 1
        && let Some(cause) = cause
    {
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, ?3, ?4)",
            params![
                review.item_id,
                now,
                EventKind::AutoReviewStopped.as_str(),
                cause.template().replace("{}", note.unwrap_or_default())
            ],
        )?;
    }
    Ok(changed == 1)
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
    }
    Ok(())
}

/// SQL condition: the Automatic Review `a` is one that stopped because its
/// Reviewer gave no verdict, as in [`AutoReview::gave_up_on`].
pub(super) const WITHOUT_VERDICT: &str =
    "a.step = 'stopped' AND a.stop_cause = 'no_verdict' AND a.superseded_at IS NULL";

/// End an Automatic Review that has no verdict, now that a human has started
/// somebody who sees to the item. It does not need them any more.
pub(super) fn end_without_verdict(tx: &Transaction<'_>, item_id: i64) -> Result<(), StoreError> {
    tx.execute(
        &format!(
            "UPDATE auto_review AS a SET superseded_at = ?1
             WHERE a.item_id = ?2 AND {WITHOUT_VERDICT}"
        ),
        params![now_rfc3339(), item_id],
    )?;
    Ok(())
}

impl Store {
    /// Begin the Automatic Review of an item in Review, whose checkout is at
    /// `commit`.
    ///
    /// It takes the place of the current one, whose Reviewer would judge
    /// something outdated and is therefore cancelled. All of that is one
    /// transaction, or another process could go on with it by the results of
    /// earlier checks.
    pub fn start_auto_review(
        &mut self,
        item_id: i64,
        commit: Option<&str>,
        first: FirstStep<'_>,
    ) -> Result<AutoReview, StoreError> {
        let tx = self.write_tx()?;
        let now = now_rfc3339();
        cancel_its_review(&tx, item_id, "the item was reported again")?;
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
        let find = |tx: &Transaction<'_>| {
            let query = format!("SELECT {COLUMNS} FROM auto_review a WHERE a.id = ?1");
            tx.query_row(&query, [id], map_auto_review)
        };
        let review = find(&tx)?;
        match first {
            FirstStep::Checking { commit } => {
                request_check(&tx, item_id, commit)?;
            }
            FirstStep::Asking => {
                end_checks(&tx, item_id)?;
                step(&tx, &review, NextStep::Asking, false)?;
            }
            FirstStep::Stopped(cause) => {
                let next = NextStep::Stopped { cause, note: None };
                step(&tx, &review, next, false)?;
            }
        }
        let review = find(&tx)?;
        tx.commit()?;
        Ok(review)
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

    /// Leave an item to the human who has cancelled its review.
    pub fn end_auto_review(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE auto_review SET superseded_at = ?1 WHERE id = ?2 AND superseded_at IS NULL",
            params![now_rfc3339(), id],
        )?;
        Ok(())
    }

    /// A Reviewer that seemed to have given up has a verdict after all.
    ///
    /// For any other cause, some process has seen that verdict already, and this
    /// one would only stop once more.
    pub fn resume_auto_review(&self, review_id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            &format!(
                "UPDATE auto_review AS a
                 SET step = 'reviewing', stop_cause = NULL, note = NULL, announced_at = NULL
                 WHERE a.review_id = ?1 AND {WITHOUT_VERDICT}"
            ),
            [review_id],
        )?;
        Ok(())
    }

    /// A human goes on with an item whose Reviewer has given up. What that one
    /// says from now on comes too late.
    ///
    /// The Automatic Review stays as it is: it needs the human until they have
    /// done what they set out to.
    pub fn take_over_review(&mut self, item_id: i64) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        if blocking_review(&tx, item_id)?.is_none() {
            cancel_its_review(&tx, item_id, "a human went on without its verdict")?;
        }
        tx.commit()?;
        Ok(())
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
            "UPDATE auto_review SET opened_at = NULL, workspace_id = NULL, tab_id = NULL
             WHERE id = ?1 AND step = ?2",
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
            "UPDATE auto_review SET workspace_id = ?1, tab_id = ?2 WHERE id = ?3",
            params![workspace_id, tab_id, id],
        )?;
        Ok(())
    }

    /// Forget a tab after it was closed (or was already gone).
    pub fn clear_auto_review_tab(&self, id: i64) -> Result<(), StoreError> {
        self.conn
            .execute("UPDATE auto_review SET tab_id = NULL WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Get to be the only process that tells the human why it stopped.
    pub fn claim_announcement(&self, id: i64) -> Result<bool, StoreError> {
        let claimed = self.conn.execute(
            "UPDATE auto_review SET announced_at = ?1
             WHERE id = ?2 AND step = 'stopped' AND announced_at IS NULL
               AND superseded_at IS NULL",
            params![now_rfc3339(), id],
        )?;
        Ok(claimed == 1)
    }

    /// Leave telling the human to another process.
    pub fn release_announcement(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE auto_review SET announced_at = NULL WHERE id = ?1",
            [id],
        )?;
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

    /// Those with which this Herdr session may have something to do, with the keys
    /// of their items.
    pub fn open_auto_reviews(
        &self,
        board_id: i64,
    ) -> Result<Vec<(String, AutoReview)>, StoreError> {
        self.auto_reviews_where(
            board_id,
            Some(this_server()),
            "a.superseded_at IS NULL AND i.archived_at IS NULL AND i.status = 'review'
             AND a.step <> 'approved' AND (a.step <> 'stopped' OR a.announced_at IS NULL)",
        )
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
            Some(this_server()),
            "a.tab_id IS NOT NULL
             AND (a.step IN ('reviewing', 'approved')
                  OR a.superseded_at IS NOT NULL OR i.archived_at IS NOT NULL)",
        )?;
        Ok(reviews.into_iter().map(|(_, review)| review).collect())
    }

    /// With a `server`, only those of the items that it can know about.
    fn auto_reviews_where(
        &self,
        board_id: i64,
        server: Option<String>,
        condition: &str,
    ) -> Result<Vec<(String, AutoReview)>, StoreError> {
        let here = on_this_server();
        let mut stmt = self.conn.prepare(&format!(
            "SELECT i.key, {COLUMNS} FROM auto_review a
             JOIN item i ON i.id = a.item_id
             WHERE i.board_id = ?1 AND ({condition}) AND (?2 IS NULL OR {here})
             ORDER BY a.id"
        ))?;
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

    use crate::domain::{Board, CheckState, Item, ItemReview, ReviewState, Status};
    use crate::store::sqlite::test_support::*;
    use crate::store::{NewReview, NewRework};

    const CHECKING: FirstStep = FirstStep::Checking { commit: None };

    fn in_review() -> (Store, Board, Item) {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "work");
        (store, board, item)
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
    fn a_stop_is_recorded_and_announced_once() {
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

        assert_eq!(store.open_auto_reviews(board.id).unwrap().len(), 1);
        assert!(store.claim_announcement(stopped.id).unwrap());
        assert!(!store.claim_announcement(stopped.id).unwrap());
        assert!(store.open_auto_reviews(board.id).unwrap().is_empty());
        store.release_announcement(stopped.id).unwrap();
        assert_eq!(store.open_auto_reviews(board.id).unwrap().len(), 1);
    }

    #[test]
    fn another_session_shows_it_and_leaves_it_alone() {
        let (mut store, board, item) = in_review();
        let review = store.start_auto_review(item.id, None, CHECKING).unwrap();
        store
            .set_auto_review_tab(review.id, "w9", Some("w9:t2"))
            .unwrap();
        run_in_another_session(&store, item.id);
        assert!(store.open_auto_reviews(board.id).unwrap().is_empty());
        let shown = store.current_auto_reviews(board.id).unwrap();
        assert_eq!(shown[&item.id].step, AutoReviewStep::Checking);

        for step in [NextStep::Asking, NextStep::Approved] {
            let review = current(&store, &item);
            assert!(store.step_auto_review(&review, step, false).unwrap());
        }
        let unused = store.auto_reviews_with_unused_tabs(board.id).unwrap();
        assert!(unused.is_empty(), "that tab is somebody else's");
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

    #[test]
    fn a_verdict_only_resumes_what_stopped_without_one() {
        for cause in StopCause::ALL {
            let (mut store, board, item) = in_review();
            let round = stopped(&mut store, &board, &item, cause);
            let review = current(&store, &item);
            assert!(store.claim_announcement(review.id).unwrap());
            store.resume_auto_review(round.id).unwrap();

            let resumed = cause == StopCause::NoVerdict;
            let step = current(&store, &item).step;
            assert_eq!(step == AutoReviewStep::Reviewing, resumed, "{cause:?}");
            let again = store.claim_announcement(review.id).unwrap();
            assert!(!again, "{cause:?} was announced already");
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
            reviewer_pane: None,
            reviewer_workspace: None,
            reviewer_tab: None,
            token: "t",
            base_ref: None,
            head_ref: None,
            auto_review,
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
        assert!(store.finish_check(&round, &[]).unwrap());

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

        let first = FirstStep::Stopped(StopCause::NoNewCommit);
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
        store.block_item(board.id, &item.key, Some("why?")).unwrap();
        store.unblock_item(board.id, &item.key, None, None).unwrap();
        assert_eq!(last(&store).as_deref(), Some("abc"));
        for status in [Status::Review, Status::InProgress] {
            store.move_item(board.id, &item.key, status).unwrap();
        }
        assert_eq!(last(&store).as_deref(), Some("abc"), "nor is a mere move");
    }
}
