//! The Merge Queue of a board: the rounds of `item_finalize` that are `queued`, in the
//! order of their ids. When the turn of one comes, [`Store::start_finalize`] makes the
//! same row the pending round.

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use super::agents::{round_on_this_server, this_server};
use super::auto_review::{forget_acceptance, review_is_not_due};
use super::error::StoreError;
use super::finalize::{
    FINALIZE_COLUMNS, MERGES, accept, acceptable_item, cancel_round, finalize_by_id, map_finalize,
};
use super::{Store, UnusedTab, clean_text, now_rfc3339};
use crate::domain::{ChosenAgent, Item, ItemFinalize, Message, event_note};

/// An item that was accepted and has to be merged.
#[derive(Debug, Clone)]
pub struct NewMerge<'a> {
    pub board_id: i64,
    pub key: &'a str,
    pub base_ref: Option<&'a str>,
    /// Without a branch there is nothing to merge, and the item does not queue.
    pub head_ref: Option<&'a str>,
    pub worktree_path: Option<&'a str>,
    pub source_checkout: Option<&'a str>,
    /// What the checkout of the item is at, if that is known.
    pub accepted_commit: Option<&'a str>,
    /// The Automatic Review that accepts the item; `None` for a human.
    pub auto_review: Option<i64>,
    pub chosen_agent: Option<&'a ChosenAgent>,
}

/// The place of an item in the Merge Queue, also while its Finalizer is being started.
pub(super) fn queued_finalize(
    conn: &Connection,
    item_id: i64,
) -> Result<Option<ItemFinalize>, StoreError> {
    let query = format!(
        "SELECT {FINALIZE_COLUMNS} FROM item_finalize f
         WHERE f.item_id = ?1 AND f.state = 'queued'"
    );
    Ok(conn.query_row(&query, [item_id], map_finalize).optional()?)
}

/// Take an item out of the Merge Queue, because of what the `note` says. `false` if it
/// is not in there: it was never accepted, or its Finalizer is at work.
pub(super) fn leave_queue(
    tx: &Transaction<'_>,
    item_id: i64,
    note: &str,
) -> Result<bool, StoreError> {
    match queued_finalize(tx, item_id)? {
        Some(queued) => cancel_round(tx, queued.id, Some(note)),
        None => Ok(false),
    }
}

/// The same without an entry in the history, for what has one of its own.
pub(super) fn drop_from_queue(
    tx: &Transaction<'_>,
    item_id: i64,
    note: Option<&str>,
) -> Result<bool, StoreError> {
    let dropped = tx.execute(
        "UPDATE item_finalize SET state = 'cancelled', note = ?1, finished_at = ?2
         WHERE item_id = ?3 AND state = 'queued'",
        params![note, now_rfc3339(), item_id],
    )?;
    Ok(dropped == 1)
}

/// Take an item out of the Merge Queue that is archived. Should it come back, a human
/// decides about it.
pub(super) fn archive_queued(tx: &Transaction<'_>, item_id: i64) -> Result<(), StoreError> {
    review_is_not_due(tx, item_id)?;
    if drop_from_queue(tx, item_id, None)? {
        forget_acceptance(tx, item_id)?;
    }
    Ok(())
}

/// Refuse to accept an item again that waits to be merged.
pub(super) fn guard_not_queued(conn: &Connection, item: &Item) -> Result<(), StoreError> {
    match queued_finalize(conn, item.id)? {
        Some(queued) => Err(StoreError::WaitsToBeMerged {
            key: item.key.clone(),
            standing: queued.standing(),
        }),
        None => Ok(()),
    }
}

impl Store {
    /// Accept an item in Review and put it at the end of the Merge Queue.
    ///
    /// If nobody is before it, it is its turn at once: the round then
    /// [is starting](ItemFinalize::is_starting), and the caller has to start the
    /// Finalizer. Two that are accepted at the same moment cannot both find that.
    pub fn queue_finalize(&mut self, request: NewMerge<'_>) -> Result<ItemFinalize, StoreError> {
        let tx = self.write_tx()?;
        let item = acceptable_item(&tx, request.board_id, request.key)?;
        guard_not_queued(&tx, &item)?;
        let (reviewed_commit, _) = accept(&tx, &item, request.auto_review)?;

        let now = now_rfc3339();
        let agent = request.chosen_agent;
        let args = agent.map(|agent| serde_json::to_string(&agent.args));
        tx.execute(
            "INSERT INTO item_finalize
               (item_id, agent, token, base_ref, head_ref, worktree_path, source_checkout,
                requested_at, state, reviewed_commit, agent_kind, agent_args, accepted_commit)
             VALUES (?1, '', '', ?2, ?3, ?4, ?5, ?6, 'queued', ?7, ?8, ?9, ?10)",
            params![
                item.id,
                request.base_ref,
                request.head_ref,
                request.worktree_path,
                request.source_checkout,
                now,
                reviewed_commit,
                agent.map(|agent| &agent.kind),
                args.transpose()?,
                request.accepted_commit,
            ],
        )?;
        let id = tx.last_insert_rowid();
        let ahead = finalize_by_id(&tx, id)?.and_then(|round| round.ahead);
        match ahead.filter(|ahead| *ahead > 0 && request.head_ref.is_some()) {
            Some(ahead) => {
                let note = Message::new(event_note::QUEUED, [ahead.to_string()]);
                tx.execute(
                    "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
                     VALUES (?1, ?2, 'finalize_queued', 'review', 'review', ?3)",
                    params![item.id, now, note.to_string()],
                )?;
            }
            None => {
                tx.execute(
                    "UPDATE item_finalize SET opened_at = ?1 WHERE id = ?2",
                    params![now, id],
                )?;
            }
        }
        let round = finalize_by_id(&tx, id)?;
        tx.commit()?;
        round.ok_or_else(|| StoreError::FinalizeNotFound(request.key.to_string()))
    }

    /// The items of a board that are accepted and not being merged yet, in the order of
    /// their turns, with their keys. The first one's Finalizer may be about to start.
    pub fn merge_queue(&self, board_id: i64) -> Result<Vec<(String, ItemFinalize)>, StoreError> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT i.key, {FINALIZE_COLUMNS} FROM item_finalize f
             JOIN item i ON i.id = f.item_id
             WHERE i.board_id = ?1 AND f.state = 'queued'
             ORDER BY f.id"
        ))?;
        let rows = stmt.query_map([board_id], |row| Ok((row.get("key")?, map_finalize(row)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The place of an item in the Merge Queue, also while its Finalizer is being
    /// started. It does not keep a human from returning the item or having it reviewed.
    pub fn queued_finalize(&self, item_id: i64) -> Result<Option<ItemFinalize>, StoreError> {
        queued_finalize(&self.conn, item_id)
    }

    /// Refuse to accept an item again that waits to be merged, or to cancel its review.
    pub fn guard_not_queued(&self, item: &Item) -> Result<(), StoreError> {
        guard_not_queued(&self.conn, item)
    }

    /// Whether an item of the board is being merged at the moment, so that the others
    /// have to wait.
    pub fn is_merging(&self, board_id: i64) -> Result<bool, StoreError> {
        let query = format!(
            "SELECT EXISTS (SELECT 1 FROM item_finalize m JOIN item i ON i.id = m.item_id
                            WHERE i.board_id = ?1 AND {MERGES})"
        );
        Ok(self.conn.query_row(&query, [board_id], |row| row.get(0))?)
    }

    /// Get to be the only process that starts the Finalizer of a queued round. `false`
    /// if another one was faster, or if an item of the board is being merged.
    pub fn claim_merge(&self, id: i64) -> Result<bool, StoreError> {
        // One statement, so nobody comes in between.
        let claimed = self.conn.execute(
            &format!(
                "UPDATE item_finalize SET opened_at = ?1
                 WHERE id = ?2 AND state = 'queued' AND opened_at IS NULL
                   AND NOT EXISTS (
                     SELECT 1 FROM item_finalize m JOIN item i ON i.id = m.item_id
                     WHERE i.board_id = (SELECT own.board_id FROM item own
                                         WHERE own.id = item_finalize.item_id)
                       AND {MERGES})"
            ),
            params![now_rfc3339(), id],
        )?;
        Ok(claimed == 1)
    }

    /// Give a claimed round back, because no tab could be opened.
    pub fn release_merge(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE item_finalize
             SET opened_at = NULL, start_workspace_id = NULL, start_tab_id = NULL,
                 herdr_socket = NULL
             WHERE id = ?1 AND state = 'queued'",
            [id],
        )?;
        Ok(())
    }

    /// Give a claimed round back to the Merge Queue while `config.toml` cannot be read,
    /// keeping the tab on record so that the next sync closes it.
    pub fn unclaim_merge(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE item_finalize SET opened_at = NULL, due_at = NULL
             WHERE id = ?1 AND state = 'queued' AND opened_at IS NOT NULL",
            [id],
        )?;
        Ok(())
    }

    /// Take down since when it is the turn of a round that this Herdr session does not
    /// start.
    pub fn merge_is_due(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE item_finalize SET due_at = ?1 WHERE id = ?2 AND due_at IS NULL",
            params![now_rfc3339(), id],
        )?;
        Ok(())
    }

    /// The tab that starts the Finalizer of a round.
    pub fn set_start_tab(
        &self,
        id: i64,
        workspace_id: &str,
        tab_id: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE item_finalize
             SET start_workspace_id = ?1, start_tab_id = ?2, herdr_socket = ?3
             WHERE id = ?4",
            params![workspace_id, tab_id, this_server(), id],
        )?;
        Ok(())
    }

    /// The tabs of this Herdr session in which a Finalizer was started, once that is
    /// done: the id of the round, the workspace and the tab.
    pub fn unused_start_tabs(&self, board_id: i64) -> Result<Vec<UnusedTab>, StoreError> {
        let here = round_on_this_server("f.herdr_socket");
        let mut stmt = self.conn.prepare(&format!(
            "SELECT f.id, f.item_id, f.start_workspace_id, f.start_tab_id FROM item_finalize f
             JOIN item i ON i.id = f.item_id
             WHERE i.board_id = ?1 AND f.start_tab_id IS NOT NULL
               AND (f.state <> 'queued' OR f.opened_at IS NULL) AND {here}
             ORDER BY f.id"
        ))?;
        let rows = stmt.query_map(params![board_id, this_server()], |row| {
            Ok(UnusedTab {
                id: row.get(0)?,
                item_id: row.get(1)?,
                workspace_id: row.get(2)?,
                tab_id: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Forget such a tab after it was closed (or was already gone).
    pub fn clear_start_tab(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE item_finalize SET start_tab_id = NULL WHERE id = ?1",
            [id],
        )?;
        Ok(())
    }

    /// End a round whose Finalizer did not start while nobody watched, unless it is over
    /// already. A human accepted the item, and hears of it now.
    pub fn fail_to_start(&mut self, id: i64, note: &str) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        let now = now_rfc3339();
        let note = clean_text(Some(note));
        let failed = tx.execute(
            "UPDATE item_finalize SET state = 'failed', note = ?1, finished_at = ?2
             WHERE id = ?3 AND state IN ('queued', 'pending')",
            params![note, now, id],
        )?;
        if failed == 1 {
            tx.execute(
                "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
                 SELECT item_id, ?1, 'finalize_failed', 'review', 'review', ?2
                 FROM item_finalize WHERE id = ?3",
                params![now, note, id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{AgentStatus, FinalizeState, ReviewVerdict, Status, StopCause};
    use crate::store::migrations;
    use crate::store::sqlite::finalize::NewFinalize;
    use crate::store::sqlite::reviews::EntryVerdicts;
    use crate::store::sqlite::test_support::*;
    use crate::store::{AgentStateUpdate, NextStep};

    /// Accept an item, as a human or for an Automatic Review.
    fn accept(
        store: &mut Store,
        item: &Item,
        auto_review: Option<i64>,
    ) -> Result<ItemFinalize, StoreError> {
        store.queue_finalize(NewMerge {
            board_id: item.board_id,
            key: &item.key,
            base_ref: Some("main"),
            head_ref: Some("scrum/demo/item"),
            worktree_path: Some("/tmp/wt"),
            source_checkout: Some("/tmp/repo"),
            accepted_commit: None,
            auto_review,
            chosen_agent: None,
        })
    }

    /// Start the Finalizer of a round whose turn it is.
    fn start(
        store: &mut Store,
        item: &Item,
        round: &ItemFinalize,
        auto_review: Option<i64>,
    ) -> Result<ItemFinalize, StoreError> {
        store.start_finalize(NewFinalize {
            queued: Some(round.id),
            board_id: item.board_id,
            key: &item.key,
            agent: &format!("finalize-{}", item.key),
            pane_id: Some(&format!("w20:p{}", item.id)),
            workspace_id: Some("w20"),
            tab_id: Some("w20:t1"),
            token: "token",
            base_ref: Some("main"),
            head_ref: Some("scrum/demo/item"),
            worktree_path: Some("/tmp/wt"),
            source_checkout: Some("/tmp/repo"),
            auto_review,
            ahead: None,
        })
    }

    /// Items in Review, the first of which is being merged while the others wait.
    fn queue(store: &mut Store, board_id: i64, items: usize) -> Vec<(Item, ItemFinalize)> {
        let items: Vec<Item> = (0..items)
            .map(|at| item_in_review(store, board_id, &format!("item {at}")))
            .collect();
        let mut queue = Vec::new();
        for item in items {
            let round = accept(store, &item, None).expect("accept");
            queue.push((item, round));
        }
        let (item, round) = &queue[0];
        assert!(round.is_starting());
        queue[0].1 = start(store, item, round, None).expect("start");
        queue
    }

    fn ahead(store: &Store, item: &Item) -> Option<u32> {
        let round = store.current_finalize(item.id).unwrap().expect("a round");
        round.ahead
    }

    fn keys(store: &Store, board_id: i64) -> Vec<String> {
        let queue = store.merge_queue(board_id).unwrap();
        queue.into_iter().map(|(key, _)| key).collect()
    }

    fn events(store: &Store, item: &Item, kind: &str) -> Vec<Option<String>> {
        let events = store.events_for_item(item.id).unwrap().into_iter();
        let events = events.filter(|event| event.kind == kind);
        events.map(|event| event.note).collect()
    }

    /// An item whose Reviewer has approved it, and the Automatic Review that accepts it.
    fn approved(store: &mut Store, board_id: i64, title: &str) -> (Item, i64) {
        let item = item_in_review(store, board_id, title);
        start_test_review(store, board_id, &item.key);
        let (approve, verdicts) = (ReviewVerdict::Approved, EntryVerdicts::default());
        store
            .finish_review(
                board_id,
                &item.key,
                approve,
                None,
                "secret-token",
                true,
                verdicts,
            )
            .expect("approve");
        let review = store.current_auto_review(item.id).unwrap();
        let review = review.expect("an acceptance");
        assert!(store.claim_auto_review(&review).unwrap());
        (item, review.id)
    }

    #[test]
    fn a_board_merges_one_item_at_a_time_in_the_order_of_acceptance() {
        let mut store = store();
        let board = board(&mut store);
        let queue = queue(&mut store, board.id, 3);
        let [(first, merging), (second, waiting), (third, last)] = &queue[..] else {
            unreachable!()
        };
        assert_eq!((merging.id, merging.ahead), (queue[0].1.id, None));
        assert_eq!([waiting.ahead, last.ahead], [Some(1), Some(2)]);
        assert_eq!(waiting.agent, "", "nobody merges it yet");
        assert_eq!(
            [
                events(&store, first, "finalize_queued"),
                events(&store, second, "finalize_queued"),
                events(&store, third, "finalize_queued"),
            ],
            [
                vec![],
                vec![Some("1 ahead".to_string())],
                vec![Some("2 ahead".to_string())]
            ]
        );
        assert_eq!(keys(&store, board.id), ["S-2", "S-3"]);
        assert!(!store.claim_merge(waiting.id).unwrap(), "S-1 is merged");
        let again = accept(&mut store, second, None).unwrap_err();
        assert!(
            again.to_string().contains("1 ahead")
                && matches!(again, StoreError::WaitsToBeMerged { .. }),
            "{again}"
        );

        let done = store.finish_finalize(board.id, &first.key, "finalize-token", None, None);
        done.expect_err("another token");
        store
            .finish_finalize(board.id, &first.key, "token", None, None)
            .expect("finish");
        assert_eq!(
            [ahead(&store, second), ahead(&store, third)],
            [Some(0), Some(1)]
        );
        assert!(store.claim_merge(waiting.id).unwrap());
        assert!(!store.claim_merge(waiting.id).unwrap(), "only once");
        assert!(!store.claim_merge(last.id).unwrap(), "one at a time");
        assert_eq!(ahead(&store, third), Some(1), "its Finalizer is starting");
        let started = start(&mut store, second, waiting, None).expect("start");
        assert_eq!(
            (started.id, started.state),
            (waiting.id, FinalizeState::Pending)
        );
        assert_eq!(keys(&store, board.id), ["S-3"]);
    }

    /// The process that has claimed a round may be gone, or the item is not to be merged.
    #[test]
    fn only_a_claimed_round_is_started() {
        let mut store = store();
        let board = board(&mut store);
        let queue = queue(&mut store, board.id, 2);
        let (second, waiting) = &queue[1];
        let early = start(&mut store, second, waiting, None).unwrap_err();
        assert!(matches!(early, StoreError::LeftMergeQueue(_)), "{early}");

        store
            .cancel_finalize(board.id, "S-1", None)
            .expect("cancel");
        assert!(store.claim_merge(waiting.id).unwrap());
        store
            .cancel_finalize(board.id, "S-2", None)
            .expect("cancel");
        let late = start(&mut store, second, waiting, None).unwrap_err();
        assert!(matches!(late, StoreError::LeftMergeQueue(_)), "{late}");
        assert_eq!(
            events(&store, second, "finalize_cancelled"),
            [Some("taken out of the Merge Queue".to_string())]
        );
        let again = accept(&mut store, second, None).expect("accept it again");
        assert!(again.is_starting() && again.id > waiting.id);
    }

    /// The item is in Blocked for a while, but what was decided about it stays.
    #[test]
    fn an_item_keeps_its_place_while_its_developer_agent_waits() {
        let mut store = store();
        let board = board(&mut store);
        let queue = queue(&mut store, board.id, 3);
        let (second, accepted) = &queue[1];
        store
            .link_item(board.id, &second.key, None, Some("w9:p2"), None, None)
            .expect("an agent of its own");
        for (status, column) in [
            (AgentStatus::Blocked, Status::Blocked),
            (AgentStatus::Working, Status::Review),
            (AgentStatus::Blocked, Status::Blocked),
        ] {
            let agent = [AgentStateUpdate {
                pane_id: Some("w9:p2".to_string()),
                agent_name: None,
                status,
            }];
            store.apply_agent_states(board.id, &agent).expect("sync");
            let now = store.get_item(board.id, &second.key).unwrap().unwrap();
            assert_eq!(now.column(), column);
            assert_eq!(ahead(&store, second), Some(1));
            assert_eq!(keys(&store, board.id), [&*second.key, &*queue[2].0.key]);
        }

        // It is merged once it is its turn.
        let (first, _) = &queue[0];
        let merged = store.finish_finalize(board.id, &first.key, "token", None, None);
        merged.expect("merge the first one");
        assert!(store.claim_merge(accepted.id).unwrap());
        let started = start(&mut store, second, accepted, None).expect("start");
        assert_eq!(started.id, accepted.id);
    }

    #[test]
    fn a_finalizer_that_needs_the_human_lets_the_others_pass() {
        for column in ["stopped_at", "waiting_since"] {
            let mut store = store();
            let board = board(&mut store);
            let queue = queue(&mut store, board.id, 2);
            let (second, waiting) = &queue[1];
            assert!(store.is_merging(board.id).unwrap());
            if column == "stopped_at" {
                assert!(store.finalizer_stops(&queue[0].1).unwrap());
            } else {
                let blocked = [AgentStateUpdate {
                    pane_id: queue[0].1.pane_id.clone(),
                    agent_name: None,
                    status: AgentStatus::Blocked,
                }];
                store.record_waiting_agents(board.id, &blocked).unwrap();
            }

            assert!(!store.is_merging(board.id).unwrap(), "{column}");
            assert_eq!(ahead(&store, second), Some(0), "{column}");
            assert!(store.claim_merge(waiting.id).unwrap(), "{column}");
            start(&mut store, second, waiting, None).expect("start");
            // The first one may finish all the same.
            store
                .finish_finalize(board.id, "S-1", "token", None, None)
                .expect("finish");
        }
    }

    #[test]
    fn boards_do_not_wait_for_each_other() {
        let mut store = store();
        let demo = board(&mut store);
        let other = store.get_or_create_board("other", "Other", None).unwrap();
        let waiting = queue(&mut store, demo.id, 2).remove(1).1;
        let there = item_in_review(&mut store, other.id, "elsewhere");
        let round = accept(&mut store, &there, None).expect("accept");
        assert!(round.is_starting());
        store
            .finish_finalize(demo.id, "S-1", "token", None, None)
            .unwrap();
        assert!(store.claim_merge(waiting.id).unwrap());
    }

    #[test]
    fn without_a_branch_an_item_neither_waits_nor_keeps_others_waiting() {
        let mut store = store();
        let board = board(&mut store);
        queue(&mut store, board.id, 1);
        let shared = item_in_review(&mut store, board.id, "shared");
        let accept_shared = |store: &mut Store| {
            let request = NewMerge {
                board_id: board.id,
                key: &shared.key,
                base_ref: None,
                head_ref: None,
                worktree_path: None,
                source_checkout: None,
                accepted_commit: None,
                auto_review: None,
                chosen_agent: None,
            };
            store.queue_finalize(request).expect("accept")
        };
        assert!(accept_shared(&mut store).is_starting());
        assert_eq!(events(&store, &shared, "finalize_queued"), []);

        store.cancel_finalize(board.id, "S-1", None).unwrap();
        assert!(!store.is_merging(board.id).unwrap());
    }

    /// Whatever happens to a queued item takes it out of the queue, and what it was
    /// accepted for is over.
    #[test]
    fn a_queued_item_that_changes_leaves_the_queue() {
        type Change = fn(&mut Store, &Item);
        let changes: [(&str, Change, Option<&str>); 7] = [
            (
                "moved back",
                |store, item| {
                    let to = Status::InProgress;
                    store.move_item(item.board_id, &item.key, to).unwrap();
                },
                None,
            ),
            (
                "done by force",
                |store, item| {
                    store.take_over_item(item.id).unwrap();
                    let to = Status::Done;
                    store.move_item(item.board_id, &item.key, to).unwrap();
                },
                Some("a human went on with it before its turn"),
            ),
            (
                "archived",
                |store, item| {
                    store.archive_item(item.board_id, &item.key).unwrap();
                },
                None,
            ),
            (
                "moved to another board",
                |store, item| {
                    let other = store.get_or_create_board("other", "Other", None).unwrap();
                    store
                        .transfer_item(item.board_id, other.id, &item.key, false)
                        .unwrap();
                },
                None,
            ),
            (
                "reported again",
                |store, item| {
                    store
                        .report_completion(item.board_id, &item.key, "more", None)
                        .unwrap();
                },
                Some("the item was reported again"),
            ),
            (
                "reviewed again",
                |store, item| {
                    start_test_review(store, item.board_id, &item.key);
                },
                Some("a human went on with it before its turn"),
            ),
            (
                "cancelled",
                |store, item| {
                    store
                        .cancel_finalize(item.board_id, &item.key, Some("not yet"))
                        .unwrap();
                },
                Some("not yet"),
            ),
        ];
        for (name, change, note) in changes {
            for automatic in [false, true] {
                let mut store = store();
                let board = board(&mut store);
                let first = item_in_review(&mut store, board.id, "first");
                let (item, review) = approved(&mut store, board.id, "second");
                let auto_review = automatic.then_some(review);
                accept(&mut store, &first, None).unwrap();
                let queued = accept(&mut store, &item, auto_review).unwrap();
                assert_eq!(queued.ahead, Some(1));

                change(&mut store, &item);

                let round = store.finalize_by_id(queued.id).unwrap().unwrap();
                assert_eq!(round.state, FinalizeState::Cancelled, "{name}");
                assert_eq!(round.ahead, None, "{name}");
                assert_eq!(keys(&store, board.id), ["S-1"], "{name}");
                let notes = events(&store, &item, "finalize_cancelled");
                let expected: Vec<_> = note
                    .map(|note| Some(note.to_string()))
                    .into_iter()
                    .collect();
                assert_eq!(notes, expected, "{name}, automatic: {automatic}");
                let accepting = store.is_accepting(review).unwrap();
                let again = automatic && name == "reported again";
                assert_eq!(accepting, again, "{name}, automatic: {automatic}");
            }
        }
    }

    /// What a Reviewer has approved is accepted once more after another report, at the
    /// end of the queue. Whether it has changed is for the acceptance to find out.
    #[test]
    fn an_item_reported_again_is_accepted_again_if_a_reviewer_had_approved_it() {
        let mut store = store();
        let board = board(&mut store);
        let first = item_in_review(&mut store, board.id, "first");
        accept(&mut store, &first, None).unwrap();
        let (item, review) = approved(&mut store, board.id, "second");
        accept(&mut store, &item, Some(review)).unwrap();
        store
            .report_completion(board.id, &item.key, "more", None)
            .unwrap();
        let review = store.current_auto_review(item.id).unwrap().unwrap();
        assert!(review.is_waiting(), "{review:?}");
    }

    #[test]
    fn an_acceptance_that_stops_takes_the_item_out_of_the_queue() {
        let mut store = store();
        let board = board(&mut store);
        let first = item_in_review(&mut store, board.id, "first");
        accept(&mut store, &first, None).unwrap();
        for (title, stops) in [("second", true), ("third", false)] {
            let (item, id) = approved(&mut store, board.id, title);
            let queued = accept(&mut store, &item, Some(id)).unwrap();
            assert_eq!(queued.ahead, Some(1));
            let review = store.current_auto_review(item.id).unwrap().unwrap();
            let next = match stops {
                true => NextStep::Stopped {
                    cause: StopCause::NotAccepted,
                    note: Some("it has changed"),
                },
                false => NextStep::Approved,
            };
            assert!(store.step_auto_review(&review, next, false).unwrap());

            assert_eq!(keys(&store, board.id), ["S-1"]);
            let cancelled = events(&store, &item, "finalize_cancelled");
            let failed = events(&store, &item, "auto_done_failed");
            // One of them says why.
            let changed = Some("it has changed".to_string());
            let settings = Some("it is not accepted automatically any more".to_string());
            let expected = if stops {
                (vec![], vec![changed])
            } else {
                (vec![settings], vec![])
            };
            assert_eq!((cancelled, failed), expected);
        }
    }

    /// A human accepted it a while ago, so only the history can tell them.
    #[test]
    fn a_finalizer_that_does_not_start_when_it_is_the_items_turn_has_failed() {
        let mut store = store();
        let board = board(&mut store);
        let (second, waiting) = queue(&mut store, board.id, 2).remove(1);
        store.cancel_finalize(board.id, "S-1", None).unwrap();
        for promoted in [false, true] {
            let round = if promoted {
                accept(&mut store, &second, None).unwrap()
            } else {
                assert!(store.claim_merge(waiting.id).unwrap());
                waiting.clone()
            };
            if promoted {
                start(&mut store, &second, &round, None).unwrap();
            }
            for _ in 0..2 {
                store.fail_to_start(round.id, "no agent").unwrap();
            }
            let round = store.finalize_by_id(round.id).unwrap().unwrap();
            assert_eq!(round.state, FinalizeState::Failed);
            assert_eq!(round.note.as_deref(), Some("no agent"));
        }
        let failed = events(&store, &second, "finalize_failed");
        assert_eq!(failed.len(), 2, "{failed:?}");
        assert!(!store.is_merging(board.id).unwrap());
    }

    #[test]
    fn a_claimed_round_can_be_given_back() {
        let mut store = store();
        let board = board(&mut store);
        let (item, waiting) = queue(&mut store, board.id, 2).remove(1);
        store.cancel_finalize(board.id, "S-1", None).unwrap();
        assert!(store.claim_merge(waiting.id).unwrap());
        store
            .set_start_tab(waiting.id, "w20", Some("w20:t2"))
            .unwrap();
        assert_eq!(store.unused_start_tabs(board.id).unwrap(), []);
        store.release_merge(waiting.id).unwrap();
        assert!(!store.is_merging(board.id).unwrap());
        assert!(store.claim_merge(waiting.id).unwrap());

        // Once the Finalizer is at work, nobody needs the tab that has started it.
        store
            .set_start_tab(waiting.id, "w20", Some("w20:t3"))
            .unwrap();
        start(&mut store, &item, &waiting, None).unwrap();
        let tab = UnusedTab {
            id: waiting.id,
            item_id: item.id,
            workspace_id: Some("w20".to_string()),
            tab_id: "w20:t3".to_string(),
        };
        assert_eq!(store.unused_start_tabs(board.id).unwrap(), [tab]);
        rounds_in_session(&store, item.id, ELSEWHERE);
        assert_eq!(store.unused_start_tabs(board.id).unwrap(), []);
        rounds_in_session(&store, item.id, Some(&this_server()));
        store.clear_start_tab(waiting.id).unwrap();
        assert_eq!(store.unused_start_tabs(board.id).unwrap(), []);
    }

    #[test]
    fn the_agent_that_the_human_chose_is_kept_until_the_turn_of_the_item() {
        let mut store = store();
        let board = board(&mut store);
        queue(&mut store, board.id, 1);
        let item = item_in_review(&mut store, board.id, "second");
        let chosen = ChosenAgent {
            kind: "codex".to_string(),
            args: vec!["--model".to_string(), "a \"b\"".to_string()],
        };
        store
            .queue_finalize(NewMerge {
                board_id: board.id,
                key: &item.key,
                base_ref: None,
                head_ref: Some("scrum/demo/s-2"),
                worktree_path: None,
                source_checkout: None,
                accepted_commit: None,
                auto_review: None,
                chosen_agent: Some(&chosen),
            })
            .unwrap();
        let queue = store.merge_queue(board.id).unwrap();
        assert_eq!(queue[0].1.chosen_agent.as_ref(), Some(&chosen));
    }

    /// The event hook of a Finalizer that could not reach Herdr goes on with the queue.
    #[test]
    fn a_finalizer_works_for_its_board_while_the_queue_waits_for_it() {
        let mut store = store();
        let board = board(&mut store);
        let queue = queue(&mut store, board.id, 2);
        let pane = queue[0].1.pane_id.clone().unwrap();
        store
            .finish_finalize(board.id, "S-1", "token", None, None)
            .unwrap();
        assert_eq!(store.boards_of_agent(&pane, None).unwrap().len(), 1);
        store.cancel_finalize(board.id, "S-2", None).unwrap();
        assert!(store.boards_of_agent(&pane, None).unwrap().is_empty());
    }

    #[test]
    fn migration_v32_keeps_the_merges_there_are() {
        let mut store = store();
        let board = board(&mut store);
        // Before, several were merged at the same time.
        let items: Vec<Item> = ["one", "two", "three"]
            .map(|title| item_in_review(&mut store, board.id, title))
            .into();
        for item in &items[..2] {
            start_test_finalize(&mut store, board.id, &item.key);
        }
        let rounds = |store: &Store| {
            let rounds = store.current_finalizes(board.id).unwrap();
            [&items[0], &items[1]].map(|item| format!("{:?}", rounds[&item.id]))
        };
        let before = rounds(&store);
        store
            .conn
            .execute_batch(
                "DROP INDEX one_open_finalize;
                 CREATE UNIQUE INDEX one_pending_finalize
                   ON item_finalize(item_id) WHERE state = 'pending';
                 ALTER TABLE item_finalize DROP COLUMN opened_at;
                 ALTER TABLE item_finalize DROP COLUMN due_at;
                 ALTER TABLE item_finalize DROP COLUMN agent_kind;
                 ALTER TABLE item_finalize DROP COLUMN agent_args;
                 ALTER TABLE item_finalize DROP COLUMN start_workspace_id;
                 ALTER TABLE item_finalize DROP COLUMN start_tab_id;
                 PRAGMA writable_schema = ON;
                 UPDATE sqlite_schema SET sql = replace(sql, '''queued'',', '')
                 WHERE name = 'item_finalize';
                 PRAGMA writable_schema = RESET;
                 PRAGMA user_version = 31;",
            )
            .expect("downgrade");
        let queued = "UPDATE item_finalize SET state = 'queued' WHERE id = 1";
        store.conn.execute(queued, []).expect_err("not in v31");

        migrations::migrate(&store.conn).expect("migrate");

        assert_eq!(rounds(&store), before);
        let third = accept(&mut store, &items[2], None).expect("accept");
        assert_eq!(third.ahead, Some(2));
        for key in ["S-1", "S-2"] {
            assert!(!store.claim_merge(third.id).unwrap());
            store
                .finish_finalize(board.id, key, "finalize-token", None, None)
                .expect("finish");
        }
        assert!(store.claim_merge(third.id).unwrap());
        // At most one of an item is open.
        let second = "INSERT INTO item_finalize (item_id, agent, token, requested_at)
                      SELECT item_id, '', '', '' FROM item_finalize WHERE state = 'queued'";
        store.conn.execute(second, []).expect_err("one is open");
    }
}
