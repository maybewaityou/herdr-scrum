//! Finalize rounds that merge reviewed work and move it to Done.

use std::collections::HashMap;

use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;

use super::agents::{AgentStateUpdate, clear_link, on_this_server, this_server};
use super::auto_review::{accepted_by, end_for_human};
use super::error::StoreError;
use super::items::query_item;
use super::reviews::{REVIEW_SETTLE_GRACE_SECS, pending_review};
use super::transitions::apply_transition;
use super::{Store, clean_text, now_rfc3339};
use crate::domain::{EventKind, FinalizeState, Item, ItemFinalize, Status};

const FINALIZE_COLUMNS: &str = "id, item_id, agent, pane_id, workspace_id, tab_id, token, \
                                base_ref, head_ref, worktree_path, source_checkout, requested_at, \
                                state, note, finished_at, reviewed_commit, merge_commit";

const FINALIZE_COLUMNS_QUALIFIED: &str = "f.id, f.item_id, f.agent, f.pane_id, f.workspace_id, \
                                          f.tab_id, f.token, f.base_ref, f.head_ref, \
                                          f.worktree_path, f.source_checkout, f.requested_at, \
                                          f.state, f.note, f.finished_at, f.reviewed_commit, \
                                          f.merge_commit";

/// The link data created when a finalizer agent is started for an item.
#[derive(Debug, Clone)]
pub struct NewFinalize<'a> {
    pub board_id: i64,
    pub key: &'a str,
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
}

/// The result of completing a finalize round.
#[derive(Debug, Clone, Serialize)]
pub struct FinalizeOutcome {
    pub finalize: ItemFinalize,
    pub item: Item,
}

pub(super) fn pending_finalize(
    conn: &Connection,
    item_id: i64,
) -> Result<Option<ItemFinalize>, StoreError> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {FINALIZE_COLUMNS} FROM item_finalize
                 WHERE item_id = ?1 AND state = 'pending'"
            ),
            [item_id],
            map_finalize,
        )
        .optional()?)
}

fn latest_finalize(conn: &Connection, item_id: i64) -> Result<Option<ItemFinalize>, StoreError> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {FINALIZE_COLUMNS} FROM item_finalize
                 WHERE item_id = ?1
                   AND ((SELECT status FROM item WHERE id = ?1) <> 'review'
                        OR superseded_at IS NULL)
                 ORDER BY id DESC LIMIT 1"
            ),
            [item_id],
            map_finalize,
        )
        .optional()?)
}

fn map_finalize(row: &Row<'_>) -> rusqlite::Result<ItemFinalize> {
    let state: String = row.get("state")?;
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
        state: FinalizeState::parse(&state).unwrap_or(FinalizeState::Cancelled),
        note: row.get("note")?,
        finished_at: row.get("finished_at")?,
        reviewed_commit: row.get("reviewed_commit")?,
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
        let item = query_item(&tx, request.board_id, request.key)?
            .ok_or_else(|| StoreError::ItemNotFound(request.key.to_string()))?;
        if item.status != Status::Review {
            return Err(StoreError::ItemNotInReview(item.status));
        }
        if item.archived_at.is_some() {
            return Err(StoreError::ItemArchived(item.key.clone()));
        }
        if pending_review(&tx, item.id)?.is_some() {
            return Err(StoreError::PendingReviewBlocksFinalize(item.key.clone()));
        }
        if pending_finalize(&tx, item.id)?.is_some() {
            return Err(StoreError::FinalizeAlreadyPending(item.key.clone()));
        }

        let (reviewed_commit, grounds) = match request.auto_review {
            Some(id) => {
                let (commit, grounds) = accepted_by(&tx, &item, id)?;
                (commit, Some(grounds))
            }
            None => {
                end_for_human(&tx, item.id)?;
                (None, None)
            }
        };

        let now = now_rfc3339();
        tx.execute(
            "INSERT INTO item_finalize
               (item_id, agent, pane_id, workspace_id, tab_id, token, base_ref,
                head_ref, worktree_path, source_checkout, requested_at, state,
                reviewed_commit)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'pending', ?12)",
            params![
                item.id,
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
                reviewed_commit
            ],
        )?;
        let finalize_id = tx.last_insert_rowid();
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

    /// Complete a finalize round: clear the implementation link and move the
    /// item from Review to Done in one transaction.
    pub fn finish_finalize(
        &mut self,
        board_id: i64,
        key: &str,
        token: &str,
        note: Option<&str>,
        merge_commit: Option<&str>,
    ) -> Result<FinalizeOutcome, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let finalize = pending_finalize(&tx, item.id)?
            .ok_or_else(|| StoreError::FinalizeNotFound(key.to_string()))?;
        if finalize.token != token {
            return Err(StoreError::FinalizeTokenMismatch(key.to_string()));
        }
        if item.status != Status::Review {
            return Err(StoreError::ItemNotInReview(item.status));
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
        self.end_finalize(
            board_id,
            key,
            token,
            FinalizeState::Failed,
            note,
            "finalize_failed",
        )
    }

    /// Cancel a pending finalize round; the item stays in Review.
    pub fn cancel_finalize(
        &mut self,
        board_id: i64,
        key: &str,
        note: Option<&str>,
    ) -> Result<ItemFinalize, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let finalize = pending_finalize(&tx, item.id)?
            .ok_or_else(|| StoreError::FinalizeNotFound(key.to_string()))?;
        let now = now_rfc3339();
        let note = clean_text(note);
        tx.execute(
            "UPDATE item_finalize SET state = 'cancelled', note = ?1, finished_at = ?2
             WHERE id = ?3 AND state = 'pending'",
            params![note, now, finalize.id],
        )?;
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, 'finalize_cancelled', 'review', 'review', ?3)",
            params![
                item.id,
                now,
                note.unwrap_or_else(|| "finalize cancelled".to_string())
            ],
        )?;
        tx.commit()?;

        self.finalize_by_id(finalize.id)?
            .ok_or_else(|| StoreError::FinalizeNotFound(key.to_string()))
    }

    fn end_finalize(
        &mut self,
        board_id: i64,
        key: &str,
        token: &str,
        state: FinalizeState,
        note: Option<&str>,
        event_kind: &str,
    ) -> Result<ItemFinalize, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let finalize = pending_finalize(&tx, item.id)?
            .ok_or_else(|| StoreError::FinalizeNotFound(key.to_string()))?;
        if finalize.token != token {
            return Err(StoreError::FinalizeTokenMismatch(key.to_string()));
        }

        let now = now_rfc3339();
        let note = clean_text(note);
        tx.execute(
            "UPDATE item_finalize SET state = ?1, note = ?2, finished_at = ?3
             WHERE id = ?4 AND state = 'pending'",
            params![state.as_str(), note, now, finalize.id],
        )?;
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, ?3, 'review', 'review', ?4)",
            params![item.id, now, event_kind, note],
        )?;
        tx.commit()?;

        self.finalize_by_id(finalize.id)?
            .ok_or_else(|| StoreError::FinalizeNotFound(key.to_string()))
    }

    /// Latest finalize round for an item, pending or finished.
    ///
    /// Scoped to the current Review visit while the item is in Review, like
    /// [`Store::current_review`]; older rounds remain in the history.
    pub fn current_finalize(&self, item_id: i64) -> Result<Option<ItemFinalize>, StoreError> {
        latest_finalize(&self.conn, item_id)
    }

    /// Every finalize round for an item, oldest first.
    pub fn finalizes_for_item(&self, item_id: i64) -> Result<Vec<ItemFinalize>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {FINALIZE_COLUMNS} FROM item_finalize
             WHERE item_id = ?1 ORDER BY id ASC"
        ))?;
        let rows = stmt.query_map([item_id], map_finalize)?;
        let mut finalizes = Vec::new();
        for row in rows {
            finalizes.push(row?);
        }
        Ok(finalizes)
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
            "SELECT {FINALIZE_COLUMNS_QUALIFIED} FROM item_finalize f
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
        let here = on_this_server();
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {FINALIZE_COLUMNS_QUALIFIED} FROM item_finalize f
             JOIN item i ON i.id = f.item_id
             WHERE i.board_id = ?1
               AND f.state <> 'pending'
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

    /// Cancel pending finalize rounds whose finalizer agent disappeared.
    pub fn abort_stale_finalizes(
        &mut self,
        board_id: i64,
        live: &[AgentStateUpdate],
    ) -> Result<Vec<String>, StoreError> {
        let pending: Vec<(i64, String, ItemFinalize)> = {
            let here = on_this_server();
            let mut stmt = self.conn.prepare(&format!(
                "SELECT i.key, {FINALIZE_COLUMNS_QUALIFIED} FROM item_finalize f
                 JOIN item i ON i.id = f.item_id
                 WHERE i.board_id = ?1 AND f.state = 'pending' AND {here}"
            ))?;
            let rows = stmt.query_map(params![board_id, this_server()], |row| {
                Ok((row.get::<_, String>(0)?, map_finalize(row)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
                .into_iter()
                .map(|(key, finalize)| (finalize.item_id, key, finalize))
                .collect()
        };

        let now = Timestamp::now();
        let now_text = now_rfc3339();
        let mut aborted = Vec::new();
        for (item_id, key, finalize) in pending {
            let fresh = finalize
                .requested_at
                .parse::<Timestamp>()
                .map(|at| now.duration_since(at).as_secs() < REVIEW_SETTLE_GRACE_SECS)
                .unwrap_or(true);
            if fresh {
                continue;
            }
            let alive = live
                .iter()
                .any(|agent| agent.is(finalize.pane_id.as_deref(), &finalize.agent));
            if alive {
                continue;
            }

            let tx = self.write_tx()?;
            tx.execute(
                "UPDATE item_finalize
                 SET state = 'cancelled', note = 'finalizer exited', finished_at = ?1
                 WHERE item_id = ?2 AND state = 'pending'",
                params![now_text, item_id],
            )?;
            tx.execute(
                "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
                 VALUES (?1, ?2, 'finalize_aborted', 'review', 'review', ?3)",
                params![
                    item_id,
                    now_text,
                    format!("finalizer {} exited without finishing", finalize.agent)
                ],
            )?;
            tx.commit()?;
            aborted.push(key);
        }
        Ok(aborted)
    }

    fn finalize_by_id(&self, id: i64) -> Result<Option<ItemFinalize>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {FINALIZE_COLUMNS} FROM item_finalize WHERE id = ?1"),
                [id],
                map_finalize,
            )
            .optional()?)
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
            })
            .expect_err("review must finish first");
        assert!(
            matches!(error, StoreError::PendingReviewBlocksFinalize(_)),
            "unexpected error: {error}"
        );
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
                reviewer_pane: None,
                reviewer_workspace: None,
                reviewer_tab: None,
                token: "t",
                base_ref: None,
                head_ref: None,
                commit: None,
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
}
