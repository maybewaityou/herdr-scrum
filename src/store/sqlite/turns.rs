//! Which items need the human, and which process notifies them of it.
//!
//! The event hook, the Background Timer, every TUI and the commands of agents
//! may all find out at the same moment. Each event is therefore claimed before
//! somebody sends the notification.

use std::collections::HashSet;

use jiff::{SignedDuration, Timestamp};
use rusqlite::types::Type;
use rusqlite::{Row, ToSql, Transaction, params};

use super::auto_review::WITHOUT_VERDICT;
use super::dispatches::NOT_RECEIVED;
use super::error::StoreError;
use super::finalize::REPORTED_MEANWHILE;
use super::{Store, now_rfc3339, rfc3339};
use crate::domain::{Automation, EventKind, Status, TurnEvent};

/// How long an event is news. Whoever turns notifications on, or looks at a
/// board again after a while, does not get to hear all that has piled up.
pub(super) const NEWS_FOR: SignedDuration = SignedDuration::from_hours(24);

/// SQL condition: nobody but the human is at work on the item `i`, or about to be.
/// `?3` is whether Automatic Review is on.
///
/// A Reviewer or Finalizer that has stopped without a result is not at work. An item in
/// the Merge Queue is merged by itself once it is its turn, and one in the Start Queue is
/// started. What was reported while it was being merged is looked at once that is over, and what
/// was reported otherwise in a moment.
fn nobody_at_work() -> String {
    nobody_at_work_with("?3")
}

/// The same condition with the parameter that says whether Automatic Review is on.
fn nobody_at_work_with(review: &str) -> String {
    format!(
        "NOT EXISTS (SELECT 1 FROM queued_start q
                     WHERE q.item_id = i.id AND q.state = 'queued')
         AND NOT EXISTS (SELECT 1 FROM item_finalize f
                     WHERE f.item_id = i.id
                       AND (f.state = 'queued'
                            OR (f.state = 'pending' AND f.stopped_at IS NULL)
                            OR ({review} AND {REPORTED_MEANWHILE})))
         AND NOT EXISTS (SELECT 1 FROM item_review r
                         WHERE r.item_id = i.id AND r.state = 'pending'
                           AND NOT EXISTS (SELECT 1 FROM auto_review a
                                           WHERE a.review_id = r.id AND {WITHOUT_VERDICT}))
         AND NOT EXISTS (SELECT 1 FROM auto_review a
                         WHERE a.item_id = i.id AND a.superseded_at IS NULL
                           AND (a.step = 'accepting'
                                OR ({review} AND a.step IN ('checking', 'asking', 'reviewing',
                                                            'checking_quota', 'returning'))))
         AND NOT ({review} AND i.review_due)"
    )
}

/// Nobody has to notify the human of an event: they know of it.
pub(super) fn mark_known(tx: &Transaction<'_>, event_id: i64) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE item_event SET announced_at = at WHERE id = ?1",
        [event_id],
    )?;
    Ok(())
}

/// The human did what an event is about, or it only takes back what they or
/// Automatic Review had begun. They know of it, and it does not make it their turn.
///
/// `item.blocked_by` does not tell: it is `human` for every declared block, also for
/// one that the agent declared.
pub(super) fn mark_own(tx: &Transaction<'_>, event_id: i64) -> Result<(), StoreError> {
    mark_known(tx, event_id)?;
    tx.execute(
        "UPDATE item_event SET by_human = 1 WHERE id = ?1",
        [event_id],
    )?;
    Ok(())
}

fn map_turn(row: &Row<'_>) -> rusqlite::Result<TurnEvent> {
    let kind: String = row.get("kind")?;
    let kind = EventKind::parse(&kind)
        .ok_or_else(|| rusqlite::Error::InvalidColumnType(2, "kind".to_string(), Type::Text))?;
    let to: Option<String> = row.get("to_status")?;
    Ok(TurnEvent {
        id: row.get("id")?,
        key: row.get("key")?,
        kind,
        to: to.and_then(|to| to.parse::<Status>().ok()),
        note: row.get("note")?,
        machine: row.get("machine")?,
        by_human: row.get("by_human")?,
        automatic: row.get("is_automatic")?,
        accepting: row.get("is_accepting")?,
        returning: row.get("is_returning")?,
        reported: row.get("is_reported")?,
    })
}

impl Store {
    /// For every item in Review or Blocked, the last of the events of these `kinds`
    /// that is `decisive`, provided that the item and this event are `wanted`. A Ready
    /// item is among them only if that is what has kept its agent from being started.
    ///
    /// One that the Main Machine of its board has dispatched to this computer is never among
    /// them: the human is told there.
    ///
    /// The conditions are SQL. In them, `last` is any event of the item, `i` the item,
    /// `e` its last event and `?3` the `value`.
    ///
    /// The event and what Automatic Review does come from one query. With two, a
    /// verdict could look like one that nobody acts on.
    fn last_events(
        &self,
        board_id: i64,
        kinds: &[EventKind],
        decisive: &str,
        wanted: &str,
        value: &dyn ToSql,
    ) -> Result<Vec<TurnEvent>, StoreError> {
        let kinds: Vec<&str> = kinds.iter().map(|kind| kind.as_str()).collect();
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT e.id, i.key, e.kind, e.to_status, e.note, e.by_human,
                    json_extract(e.payload_json, '$.machine') AS machine,
                    EXISTS (SELECT 1 FROM auto_review a
                            WHERE a.item_id = i.id AND a.superseded_at IS NULL
                              AND a.review_id = (SELECT MAX(r.id) FROM item_review r
                                                 WHERE r.item_id = i.id)) AS is_automatic,
                    EXISTS (SELECT 1 FROM auto_review a
                            WHERE a.item_id = i.id AND a.superseded_at IS NULL
                              AND a.step = 'accepting') AS is_accepting,
                    EXISTS (SELECT 1 FROM auto_review a
                            WHERE a.item_id = i.id AND a.superseded_at IS NULL
                              AND a.step = 'returning') AS is_returning,
                    (i.review_due
                     OR EXISTS (SELECT 1 FROM item_finalize f
                                WHERE f.item_id = i.id AND {REPORTED_MEANWHILE})) AS is_reported
             FROM item i
             JOIN item_event e ON e.id = (
               SELECT MAX(last.id) FROM item_event last
               WHERE last.item_id = i.id
                 AND last.kind IN (SELECT value FROM json_each(?2))
                 AND ({decisive})
             )
             WHERE i.board_id = ?1 AND i.archived_at IS NULL AND {NOT_RECEIVED}
               AND (i.status IN ('review', 'blocked')
                    OR (i.status = 'ready'
                        AND e.kind IN ('queued_start_failed', 'dispatch_failed')))
               AND ({wanted})
             ORDER BY e.id"
        ))?;
        let kinds = serde_json::to_string(&kinds)?;
        let rows = stmt.query_map(params![board_id, kinds, value], map_turn)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// For every item that may need the human, the event that decides whose turn it
    /// is, unless it is known already. This only reads, so that a sync without
    /// any news writes nothing.
    pub fn undecided_turns(
        &self,
        board_id: i64,
        by: Automation,
    ) -> Result<Vec<TurnEvent>, StoreError> {
        let since = rfc3339(Timestamp::now() - NEWS_FOR);
        let news = "e.announced_at IS NULL AND e.at >= ?3";
        self.last_events(board_id, &by.decisive(), "TRUE", news, &since)
    }

    /// The keys of the items that wait for the human now, however long they have,
    /// and whether or not the human was notified.
    ///
    /// Any agent that is Waiting for Approval counts from the start, unlike for the
    /// Facilitator: one look at the board is no interruption.
    pub fn your_turns(&self, board_id: i64, by: Automation) -> Result<HashSet<String>, StoreError> {
        // What the human does changes whose turn it is only if they block the item.
        // Otherwise it still waits for what it waited for before.
        let decisive = "last.kind = 'blocked' OR NOT last.by_human";
        let kinds = Automation::lasting();
        let last = self.last_events(board_id, &kinds, decisive, &nobody_at_work(), &by.review)?;
        let waiting = self.waiting_agents(board_id)?;
        Ok(last
            .into_iter()
            .filter(TurnEvent::waits)
            .map(|event| event.key)
            .chain(waiting.into_iter().map(|agent| agent.key))
            .collect())
    }

    /// The items of `board_id` on which nobody else is at work, or about to be: no queued
    /// start, no review, checks or merge underway or queued, and no Automatic Review step
    /// that goes on without the human. `review` is whether Automatic Review is on for the
    /// board.
    pub fn items_with_nobody_at_work(
        &self,
        board_id: i64,
        review: bool,
    ) -> Result<HashSet<i64>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT i.id FROM item i
             WHERE i.board_id = ?1 AND {}
               AND NOT EXISTS (SELECT 1 FROM item_check c
                               WHERE c.item_id = i.id
                                 AND c.state IN ('pending', 'running'))",
            nobody_at_work_with("?2")
        ))?;
        let rows = stmt.query_map(params![board_id, review], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The ids of the events of a board that are what the human did, for a backup.
    pub fn events_by_human(&self, board_id: i64) -> Result<Vec<i64>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT e.id FROM item_event e JOIN item i ON i.id = e.item_id
             WHERE i.board_id = ?1 AND e.by_human
             ORDER BY e.id",
        )?;
        let rows = stmt.query_map([board_id], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Get to be the only process that notifies the human of an event.
    pub fn claim_announcement(&self, event_id: i64) -> Result<bool, StoreError> {
        let claimed = self.conn.execute(
            "UPDATE item_event SET announced_at = ?1 WHERE id = ?2 AND announced_at IS NULL",
            params![now_rfc3339(), event_id],
        )?;
        Ok(claimed == 1)
    }

    /// Leave it to another process after all.
    pub fn release_announcement(&self, event_id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE item_event SET announced_at = NULL WHERE id = ?1",
            [event_id],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{AgentStatus, AutoReview, Board, Item, ReviewVerdict, StopCause};
    use crate::store::migrations;
    use crate::store::sqlite::test_support::*;
    use crate::store::{AgentStateUpdate, EntryVerdicts, FirstStep, NextStep};

    const PANE: Option<&str> = Some("w9:p1");
    const REVIEW: Automation = Automation {
        review: true,
        facilitator: false,
    };

    /// S-1 in progress, with an agent in `PANE`.
    fn in_progress(store: &mut Store) -> (Board, Item) {
        let board = board(store);
        let item = item_in_review(store, board.id, "work");
        let item = store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("move");
        (board, item)
    }

    fn turns(store: &Store, board: &Board, by: Automation) -> Vec<EventKind> {
        let turns = store.undecided_turns(board.id, by).expect("turns");
        turns.into_iter().map(|turn| turn.kind).collect()
    }

    fn reject(store: &mut Store, board: &Board, key: &str) {
        store
            .finish_review(
                board.id,
                key,
                ReviewVerdict::Rejected,
                Some("no tests"),
                "secret-token",
                false,
                EntryVerdicts::default(),
            )
            .expect("verdict");
    }

    #[test]
    fn only_one_connection_gets_to_announce_an_event() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let other = Store::open(&path).expect("another process");
        let (board, item) = in_progress(&mut store);
        store
            .block_item(board.id, &item.key, Some("which key?"), PANE)
            .expect("block");

        let [turn] = &other.undecided_turns(board.id, REVIEW).unwrap()[..] else {
            panic!("one event");
        };
        assert_eq!(turn.kind, EventKind::Blocked);
        assert_eq!(turn.note.as_deref(), Some("which key?"));
        assert!(store.claim_announcement(turn.id).unwrap());
        assert!(!other.claim_announcement(turn.id).unwrap());
        assert_eq!(turns(&other, &board, REVIEW), []);

        store.release_announcement(turn.id).unwrap();
        assert!(other.claim_announcement(turn.id).unwrap());

        // Looking for news is not a write: it would make every TUI reload.
        let version = other.data_version().unwrap();
        assert_eq!(turns(&store, &board, REVIEW), []);
        assert_eq!(other.data_version().unwrap(), version);
    }

    #[test]
    fn what_the_human_did_is_known_from_the_start() {
        let mut store = store();
        let (board, item) = in_progress(&mut store);
        let by = Automation::default();
        for caller in [None, Some("w1:p1")] {
            store
                .block_item(board.id, &item.key, None, caller)
                .expect("block");
            assert_eq!(turns(&store, &board, by), []);
            store
                .unblock_item(board.id, &item.key, None, None)
                .expect("unblock");
            store
                .report_completion(board.id, &item.key, "done", caller)
                .expect("report");
            assert_eq!(turns(&store, &board, by), []);
            store
                .move_item(board.id, &item.key, Status::InProgress)
                .expect("move");
        }

        // The first report of the agent is news, and a better one is not.
        let report = |store: &mut Store| {
            store
                .report_completion(board.id, &item.key, "done", PANE)
                .expect("report");
            store.undecided_turns(board.id, by).expect("turns")
        };
        let first = report(&mut store);
        assert_eq!(first.len(), 1);
        store.claim_announcement(first[0].id).unwrap();
        assert_eq!(report(&mut store), []);
    }

    #[test]
    fn a_verdict_is_left_to_the_automatic_review_that_asked_for_it() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "work");
        let asking = store
            .start_auto_review(item.id, None, FirstStep::Asking)
            .unwrap();
        start_test_review_for(&mut store, board.id, &item.key, Some(asking.id));
        reject(&mut store, &board, &item.key);
        let read = |store: &Store| store.undecided_turns(board.id, REVIEW).unwrap();
        let rejected = read(&store);
        assert_eq!(rejected[0].kind, EventKind::ReviewRejected);
        assert!(rejected[0].automatic);

        // It stops there, and a new report without new work changes nothing.
        let next = NextStep::Stopped {
            cause: StopCause::ReworkLimit,
            note: Some("no tests"),
        };
        assert!(store.step_auto_review(&asking, next, false).unwrap());
        store
            .report_completion(board.id, &item.key, "again", PANE)
            .unwrap();
        assert_eq!(read(&store)[0].kind, EventKind::AutoReviewStopped);

        // The human asks somebody else.
        start_test_review(&mut store, board.id, &item.key);
        reject(&mut store, &board, &item.key);
        assert!(!read(&store)[0].automatic);
    }

    #[test]
    fn old_events_and_those_of_archived_items_are_no_news() {
        let mut store = store();
        let (board, item) = in_progress(&mut store);
        store
            .block_item(board.id, &item.key, None, PANE)
            .expect("block");
        let age = |store: &Store, hours: i64| {
            let at = rfc3339(Timestamp::now() - SignedDuration::from_hours(hours));
            store
                .conn
                .execute("UPDATE item_event SET at = ?1", [at])
                .expect("age");
            turns(store, &board, REVIEW).len()
        };
        assert_eq!(age(&store, 23), 1);
        assert_eq!(age(&store, 25), 0);
        assert_eq!(age(&store, 0), 1);
        store.archive_item(board.id, &item.key).expect("archive");
        assert_eq!(turns(&store, &board, REVIEW), []);
    }

    const NOBODY: Automation = Automation {
        review: false,
        facilitator: false,
    };
    /// Neither may hide an item that waits for the human.
    const EVERYBODY: Automation = Automation {
        review: true,
        facilitator: true,
    };

    /// Whether S-1 is the human's turn, whatever is automated.
    fn is_your_turn(store: &Store, board: &Board) -> bool {
        let [alone, automated] = [NOBODY, EVERYBODY]
            .map(|by| store.your_turns(board.id, by).expect("turns"))
            .map(|keys| keys.contains("S-1"));
        assert_eq!(alone, automated, "it depends on the settings");
        alone
    }

    fn agent(pane: &str, status: &str) -> [AgentStateUpdate; 1] {
        [AgentStateUpdate {
            pane_id: Some(pane.to_string()),
            agent_name: None,
            status: AgentStatus::parse(status),
        }]
    }

    /// What a sync does once the agents in `PANE`, or of a round, have this status.
    /// Nobody has just started.
    fn see(store: &mut Store, board: &Board, pane: &str, status: &str) {
        for (table, column) in [
            ("item", "updated_at"),
            ("item_review", "requested_at"),
            ("item_finalize", "requested_at"),
            ("item_finalize", "briefed_at"),
        ] {
            let age = format!("UPDATE {table} SET {column} = '2026-01-01T00:00:00Z'");
            store.conn.execute(&age, []).expect("age");
        }
        let live = agent(pane, status);
        if Some(pane) == PANE {
            store.apply_agent_states(board.id, &live).expect("sync");
        } else {
            store.record_waiting_agents(board.id, &live).expect("sync");
            let stopped = store.record_stopped_finalizers(board.id, &live);
            stopped.expect("sync");
        }
    }

    /// The agent reports, and there is nothing that Automatic Review would begin with.
    fn report(store: &mut Store, board: &Board, caller: Option<&str>) {
        let reported = store.report_completion(board.id, "S-1", "done", caller);
        let item = reported.expect("report");
        store.settle_due_review(item.id).expect("settle");
    }

    fn approve(store: &mut Store, board: &Board, auto_done: bool) {
        let entries = EntryVerdicts::default();
        let approved = ReviewVerdict::Approved;
        let token = "secret-token";
        let id = board.id;
        let verdict = store.finish_review(id, "S-1", approved, None, token, auto_done, entries);
        verdict.expect("verdict");
    }

    fn stopped(cause: StopCause) -> NextStep<'static> {
        NextStep::Stopped {
            cause,
            note: Some("why"),
        }
    }

    #[test]
    fn a_report_or_an_agent_that_stopped_waits_for_the_human() {
        let mut store = store();
        let (board, item) = in_progress(&mut store);
        assert!(!is_your_turn(&store, &board), "its agent is at work");
        report(&mut store, &board, PANE);
        assert!(is_your_turn(&store, &board));
        report(&mut store, &board, PANE);
        assert!(is_your_turn(&store, &board), "it was only corrected");

        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("return");
        assert!(!is_your_turn(&store, &board));
        see(&mut store, &board, "w9:p1", "working");
        see(&mut store, &board, "w9:p1", "done");
        assert_eq!(turns(&store, &board, NOBODY), [EventKind::AgentSync]);
        assert!(is_your_turn(&store, &board));
        store
            .move_item(board.id, &item.key, Status::Done)
            .expect("accept");
        assert!(!is_your_turn(&store, &board));
    }

    #[test]
    fn an_agent_that_is_stuck_waits_for_the_human() {
        let mut store = store();
        let (board, item) = in_progress(&mut store);
        see(&mut store, &board, "w9:p1", "blocked");
        // The Facilitator says nothing yet.
        assert!(is_your_turn(&store, &board));
        see(&mut store, &board, "w9:p1", "working");
        assert!(!is_your_turn(&store, &board));

        store
            .block_item(board.id, &item.key, Some("which key?"), PANE)
            .expect("block");
        assert!(is_your_turn(&store, &board));
    }

    /// An event that the human was notified of right away has the same times as one
    /// that they caused.
    #[test]
    fn being_notified_does_not_make_it_somebody_elses_turn() {
        let mut store = store();
        let (board, item) = in_progress(&mut store);
        store
            .block_item(board.id, &item.key, None, PANE)
            .expect("block");
        let news = store.undecided_turns(board.id, NOBODY).unwrap();
        assert!(store.claim_announcement(news[0].id).unwrap());
        store
            .conn
            .execute("UPDATE item_event SET announced_at = at", [])
            .expect("in the same second");
        assert!(is_your_turn(&store, &board));

        // Nor does time.
        let long_ago = "UPDATE item_event SET at = '2026-01-01T00:00:00Z', announced_at = NULL";
        store.conn.execute(long_ago, []).expect("age");
        assert_eq!(turns(&store, &board, NOBODY), []);
        assert!(is_your_turn(&store, &board));
        store.archive_item(board.id, &item.key).expect("archive");
        assert!(!is_your_turn(&store, &board));
    }

    #[test]
    fn what_the_human_does_is_not_their_turn() {
        for caller in [None, Some("w1:p1")] {
            let mut store = store();
            let (board, item) = in_progress(&mut store);
            let key = &item.key;
            // An earlier question of the agent is over.
            store.block_item(board.id, key, None, PANE).unwrap();
            store.unblock_item(board.id, key, None, None).unwrap();
            store.block_item(board.id, key, None, caller).unwrap();
            assert!(!is_your_turn(&store, &board), "blocked");
            store.unblock_item(board.id, key, None, None).unwrap();
            store.move_item(board.id, key, Status::Review).unwrap();
            assert!(!is_your_turn(&store, &board), "moved");
            store.move_item(board.id, key, Status::InProgress).unwrap();
            report(&mut store, &board, caller);
            assert!(!is_your_turn(&store, &board), "reported");
            start_test_review(&mut store, board.id, key);
            store.cancel_review(board.id, key, None, caller).unwrap();
            assert!(!is_your_turn(&store, &board), "cancelled");
        }
    }

    /// Go back to the schema that did not record what the human did, and upgrade.
    fn upgrade_from_v28(store: &Store) {
        store
            .conn
            .execute_batch(
                "ALTER TABLE item_event DROP COLUMN by_human;
                 PRAGMA user_version = 28;",
            )
            .expect("downgrade");
        migrations::migrate(&store.conn).expect("upgrade");
    }

    /// The human is told of everything there is, `seconds` after it happened.
    fn notify(store: &Store, seconds: i64) {
        let at = rfc3339(Timestamp::now() - SignedDuration::from_secs(seconds));
        store
            .conn
            .execute(
                "UPDATE item_event SET at = ?1 WHERE announced_at IS NULL",
                [at],
            )
            .expect("age");
        store
            .conn
            .execute(
                "UPDATE item_event SET announced_at = ?1 WHERE announced_at IS NULL",
                [now_rfc3339()],
            )
            .expect("notify");
    }

    #[test]
    fn what_the_human_did_before_an_upgrade_is_not_their_turn() {
        type Did = fn(&mut Store, &Board, &str);
        let not_theirs: [(&str, Did); 5] = [
            ("blocked", |store, board, key| {
                store.block_item(board.id, key, None, None).unwrap();
            }),
            ("blocked again", |store, board, key| {
                store.block_item(board.id, key, None, PANE).unwrap();
                notify(store, 5);
                store.unblock_item(board.id, key, None, None).unwrap();
                store.block_item(board.id, key, None, None).unwrap();
            }),
            ("cancelled a review", |store, board, key| {
                store.move_item(board.id, key, Status::Review).unwrap();
                start_test_review(store, board.id, key);
                store.cancel_review(board.id, key, None, None).unwrap();
            }),
            ("reported without an agent", |store, board, key| {
                store.unlink_item(board.id, key).unwrap();
                report(store, board, None);
            }),
            ("reported after reopening it", |store, board, key| {
                report(store, board, PANE);
                store.move_item(board.id, key, Status::Done).unwrap();
                store.move_item(board.id, key, Status::InProgress).unwrap();
                report(store, board, None);
            }),
        ];
        for (what, did) in not_theirs {
            let mut store = store();
            let (board, item) = in_progress(&mut store);
            did(&mut store, &board, &item.key);
            assert!(!is_your_turn(&store, &board), "{what}, before");
            upgrade_from_v28(&store);
            assert!(!is_your_turn(&store, &board), "{what}, after");
        }
    }

    #[test]
    fn what_waited_for_the_human_before_an_upgrade_still_does() {
        type Did = fn(&mut Store, &Board, &str);
        let theirs: [(&str, Did); 6] = [
            ("the agent is blocked", |store, board, key| {
                store.block_item(board.id, key, None, PANE).unwrap();
            }),
            ("they were told of that", |store, board, key| {
                store.block_item(board.id, key, None, PANE).unwrap();
                notify(store, 5);
            }),
            ("the agent reported", |store, board, _| {
                report(store, board, PANE);
            }),
            ("they were told of that at once", |store, board, _| {
                report(store, board, PANE);
                notify(store, 0);
            }),
            ("they cancelled the review of it", |store, board, key| {
                report(store, board, PANE);
                notify(store, 0);
                start_test_review(store, board.id, key);
                store.cancel_review(board.id, key, None, None).unwrap();
            }),
            ("the Reviewer gave up", |store, board, key| {
                store.move_item(board.id, key, Status::Review).unwrap();
                start_test_review(store, board.id, key);
                let reviewer = Some("w10:p1");
                store.cancel_review(board.id, key, None, reviewer).unwrap();
            }),
        ];
        for (what, did) in theirs {
            let mut store = store();
            let (board, item) = in_progress(&mut store);
            did(&mut store, &board, &item.key);
            assert!(is_your_turn(&store, &board), "{what}, before");
            upgrade_from_v28(&store);
            assert!(is_your_turn(&store, &board), "{what}, after");
        }
    }

    #[test]
    fn a_review_that_the_human_asked_for_is_their_turn_again_once_it_is_over() {
        for verdict in [ReviewVerdict::Approved, ReviewVerdict::Rejected] {
            let mut store = store();
            let (board, item) = in_progress(&mut store);
            report(&mut store, &board, PANE);
            start_test_review(&mut store, board.id, &item.key);
            assert!(!is_your_turn(&store, &board), "the Reviewer is at work");
            match verdict {
                ReviewVerdict::Approved => approve(&mut store, &board, false),
                ReviewVerdict::Rejected => reject(&mut store, &board, &item.key),
            }
            assert!(is_your_turn(&store, &board), "{verdict:?}");
        }

        // Without a verdict, whoever has ended it.
        let mut store = store();
        let (board, item) = in_progress(&mut store);
        report(&mut store, &board, PANE);
        for caller in [None, Some("w10:p1")] {
            start_test_review(&mut store, board.id, &item.key);
            assert!(!is_your_turn(&store, &board));
            store
                .cancel_review(board.id, &item.key, None, caller)
                .expect("cancel");
            assert!(is_your_turn(&store, &board), "{caller:?}");
        }
        let failed = start_test_review(&mut store, board.id, &item.key);
        store.abandon_review(failed.id, "no such agent").unwrap();
        assert!(is_your_turn(&store, &board));
        start_test_review(&mut store, board.id, &item.key);
        see(&mut store, &board, "w10:p1", "working");
        store.abort_stale_reviews(board.id, &[]).expect("abort");
        assert!(is_your_turn(&store, &board));
    }

    #[test]
    fn a_merge_is_the_humans_turn_once_it_fails_or_its_finalizer_stops() {
        let mut store = store();
        let (board, item) = in_progress(&mut store);
        report(&mut store, &board, PANE);
        let accept = |store: &mut Store| {
            start_test_finalize(store, board.id, &item.key);
            assert!(!is_your_turn(store, &board), "the Finalizer is at work");
        };
        accept(&mut store);
        store
            .fail_finalize(board.id, &item.key, "finalize-token", None)
            .expect("fail");
        assert!(is_your_turn(&store, &board), "failed");

        accept(&mut store);
        see(&mut store, &board, "w20:p1", "idle");
        assert!(is_your_turn(&store, &board), "stopped");
        see(&mut store, &board, "w20:p1", "working");
        assert!(!is_your_turn(&store, &board), "it goes on");
        store
            .cancel_finalize(board.id, &item.key, None)
            .expect("cancel");
        assert!(is_your_turn(&store, &board), "it still waits");

        accept(&mut store);
        see(&mut store, &board, "w20:p1", "working");
        store.abort_stale_finalizes(board.id, &[]).expect("abort");
        assert!(is_your_turn(&store, &board), "gone");
    }

    /// Automatic Review looks at that first. Without it, a failed merge is up to them.
    #[test]
    fn a_merge_that_failed_waits_for_the_human_unless_something_new_was_reported() {
        let yours = |store: &Store, board: &Board, by: Automation| {
            let is_yours = store.your_turns(board.id, by).expect("turns");
            let told: Vec<Option<String>> = store
                .undecided_turns(board.id, by)
                .expect("turns")
                .iter()
                .map(|turn| turn.reason(by))
                .collect();
            let failed = |why: &Option<String>| why.as_deref() == Some("the merge failed");
            let is_told = told.iter().any(failed);
            assert_eq!(is_yours.contains("S-1"), is_told, "{told:?}");
            is_told
        };
        for is_new in [true, false] {
            let mut store = store();
            let (board, item) = in_progress(&mut store);
            report(&mut store, &board, PANE);
            start_test_finalize(&mut store, board.id, &item.key);
            report(&mut store, &board, PANE);
            store
                .fail_finalize(board.id, &item.key, "finalize-token", None)
                .expect("fail");
            assert!(yours(&store, &board, NOBODY));
            assert!(!yours(&store, &board, REVIEW), "nobody has looked yet");

            let (_, merge, _) = store.reports_after_merge(board.id).unwrap().remove(0);
            if is_new {
                let first = FirstStep::Checking { commit: None };
                store.start_reported_review(&merge, None, first).unwrap();
            } else {
                store.settle_report(merge.id).unwrap();
            }
            assert_eq!(yours(&store, &board, REVIEW), !is_new);
        }
    }

    /// The item stays in Review meanwhile, and the human had moved it there.
    #[test]
    fn a_reviewer_or_finalizer_that_waits_for_approval_waits_for_the_human() {
        for pane in ["w10:p1", "w20:p1"] {
            let mut store = store();
            let board = board(&mut store);
            let item = item_in_review(&mut store, board.id, "work");
            if pane == "w10:p1" {
                start_test_review(&mut store, board.id, &item.key);
            } else {
                start_test_finalize(&mut store, board.id, &item.key);
            }
            for (status, waits) in [("working", false), ("blocked", true), ("working", false)] {
                see(&mut store, &board, pane, status);
                assert_eq!(is_your_turn(&store, &board), waits, "{pane} {status}");
            }
        }
    }

    #[test]
    fn an_automatic_review_is_the_humans_turn_once_it_stops_or_approves() {
        let mut store = store();
        let (board, item) = in_progress(&mut store);
        let is_your_turn = |store: &Store| {
            let keys = store.your_turns(board.id, EVERYBODY).expect("turns");
            keys.contains(&item.key)
        };
        let current = |store: &Store| -> AutoReview {
            let current = store.current_auto_review(item.id).expect("read");
            current.expect("an Automatic Review")
        };
        let go_on = |store: &mut Store, next| {
            let review = current(store);
            assert!(store.step_auto_review(&review, next, false).unwrap());
        };

        // The agent stopped first, and reported only when it was asked to.
        see(&mut store, &board, "w9:p1", "working");
        see(&mut store, &board, "w9:p1", "done");
        assert!(is_your_turn(&store));
        report(&mut store, &board, PANE);
        let checking = FirstStep::Checking { commit: None };
        store.start_auto_review(item.id, None, checking).unwrap();
        assert!(!is_your_turn(&store), "checking");
        go_on(&mut store, stopped(StopCause::NoCheckResult));
        assert!(is_your_turn(&store), "no result");

        // It has something new to judge, which ends that.
        report(&mut store, &board, PANE);
        assert!(is_your_turn(&store), "nobody begins with it");
        store.start_auto_review(item.id, None, checking).unwrap();
        assert!(!is_your_turn(&store), "checking again");
        go_on(&mut store, NextStep::Asking);
        assert!(!is_your_turn(&store), "starting a Reviewer");
        let asking = current(&store).id;
        start_test_review_for(&mut store, board.id, &item.key, Some(asking));
        go_on(&mut store, NextStep::Reviewing { commit: None });
        assert!(!is_your_turn(&store), "reviewing");
        go_on(&mut store, stopped(StopCause::NoVerdict));
        assert!(is_your_turn(&store), "the Reviewer has stopped");

        // Its verdict comes after all.
        let round = current(&store).review_id.expect("a round");
        reject(&mut store, &board, &item.key);
        store.resume_auto_review(round).unwrap();
        assert!(!is_your_turn(&store), "about to be returned");
        let reason = "no tests";
        let returning = NextStep::Returning {
            reason,
            commit: None,
        };
        go_on(&mut store, returning);
        assert!(!is_your_turn(&store), "returning");
        go_on(&mut store, stopped(StopCause::ReworkLimit));
        assert!(is_your_turn(&store), "no Rework is left");

        // The human has another Reviewer look at it.
        start_test_review(&mut store, board.id, &item.key);
        assert!(!is_your_turn(&store), "that one is at work");
        approve(&mut store, &board, true);
        assert!(!is_your_turn(&store), "it is accepted next");
        go_on(&mut store, stopped(StopCause::NotAccepted));
        assert!(is_your_turn(&store), "it could not be accepted");
    }

    /// Whoever should begin may be gone. The next sync does it instead, so the human does not hear
    /// of the report before it is reviewed.
    #[test]
    fn what_is_about_to_be_reviewed_is_not_the_humans_turn() {
        let mut store = store();
        let (board, item) = in_progress(&mut store);
        let is_your_turn = |store: &Store, by| {
            let keys = store.your_turns(board.id, by).expect("turns");
            keys.contains(&item.key)
        };
        let is_reported = |store: &Store| {
            let news = store.undecided_turns(board.id, NOBODY).expect("turns");
            news.last().expect("the report").reported
        };
        let reported = store.report_completion(board.id, &item.key, "done", PANE);
        reported.expect("report");
        assert!(!is_your_turn(&store, EVERYBODY));
        assert!(is_your_turn(&store, NOBODY), "Automatic Review is off");
        assert!(is_reported(&store));

        store.settle_due_review(item.id).expect("settle");
        assert!(is_your_turn(&store, EVERYBODY));
        assert!(!is_reported(&store));
    }

    /// Whoever accepts an item but does not get through with it still has it to do.
    #[test]
    fn an_item_that_the_human_took_over_waits_until_it_is_done() {
        for auto_done in [false, true] {
            let mut store = store();
            let (board, item) = in_progress(&mut store);
            report(&mut store, &board, PANE);
            start_test_review(&mut store, board.id, &item.key);
            approve(&mut store, &board, auto_done);
            store.take_over_item(item.id).expect("take over");
            assert!(is_your_turn(&store, &board), "{auto_done}");
        }

        // The Reviewer had stopped, and is cancelled now.
        let mut store = store();
        let (board, item) = in_progress(&mut store);
        report(&mut store, &board, PANE);
        let asking = store
            .start_auto_review(item.id, None, FirstStep::Asking)
            .unwrap();
        start_test_review_for(&mut store, board.id, &item.key, Some(asking.id));
        let next = NextStep::Reviewing { commit: None };
        assert!(store.step_auto_review(&asking, next, false).unwrap());
        let reviewing = store.current_auto_review(item.id).unwrap().unwrap();
        let next = stopped(StopCause::NoVerdict);
        assert!(store.step_auto_review(&reviewing, next, false).unwrap());
        store.take_over_item(item.id).expect("take over");
        assert!(
            store
                .current_review(item.id)
                .unwrap()
                .is_some_and(|it| !it.is_pending())
        );
        assert!(is_your_turn(&store, &board));
    }
}
