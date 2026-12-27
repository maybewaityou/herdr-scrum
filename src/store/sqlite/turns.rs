//! Which items need the human, and which process notifies them of it.
//!
//! The event hook, the Background Timer, every TUI and the commands of agents
//! may all find out at the same moment. Each event is therefore claimed before
//! somebody sends the notification.

use jiff::{SignedDuration, Timestamp};
use rusqlite::types::Type;
use rusqlite::{Transaction, params};

use super::error::StoreError;
use super::{Store, now_rfc3339, rfc3339};
use crate::domain::{Automation, EventKind, Status, TurnEvent};

/// How long an event is news. Whoever turns notifications on, or looks at a
/// board again after a while, does not get to hear all that has piled up.
const NEWS_FOR: SignedDuration = SignedDuration::from_hours(24);

/// Nobody has to notify the human of an event: they caused it, or know of it.
pub(super) fn mark_known(tx: &Transaction<'_>, event_id: i64) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE item_event SET announced_at = at WHERE id = ?1",
        [event_id],
    )?;
    Ok(())
}

impl Store {
    /// For every item in Review or Blocked, the event that decides whose turn it
    /// is, unless it is known already. This only reads, so that a sync without
    /// any news writes nothing.
    ///
    /// The event and what Automatic Review does come from one query. With two, a
    /// verdict could look like one that nobody acts on.
    pub fn undecided_turns(
        &self,
        board_id: i64,
        by: Automation,
    ) -> Result<Vec<TurnEvent>, StoreError> {
        let kinds = by.decisive();
        let kinds: Vec<&str> = kinds.iter().map(|kind| kind.as_str()).collect();
        let mut stmt = self.conn.prepare_cached(
            "SELECT e.id, i.key, e.kind, e.to_status, e.note,
                    EXISTS (SELECT 1 FROM auto_review a
                            WHERE a.item_id = i.id AND a.superseded_at IS NULL
                              AND a.review_id = (SELECT MAX(r.id) FROM item_review r
                                                 WHERE r.item_id = i.id)),
                    EXISTS (SELECT 1 FROM auto_review a
                            WHERE a.item_id = i.id AND a.superseded_at IS NULL
                              AND a.step = 'accepting'),
                    EXISTS (SELECT 1 FROM auto_review a
                            WHERE a.item_id = i.id AND a.superseded_at IS NULL
                              AND a.step = 'returning')
             FROM item i
             JOIN item_event e ON e.id = (
               SELECT MAX(last.id) FROM item_event last
               WHERE last.item_id = i.id
                 AND last.kind IN (SELECT value FROM json_each(?2))
             )
             WHERE i.board_id = ?1 AND i.archived_at IS NULL
               AND i.status IN ('review', 'blocked')
               AND e.announced_at IS NULL AND e.at >= ?3
             ORDER BY e.id",
        )?;
        let since = rfc3339(Timestamp::now() - NEWS_FOR);
        let rows = stmt.query_map(
            params![board_id, serde_json::to_string(&kinds)?, since],
            |row| {
                let kind: String = row.get(2)?;
                let kind = EventKind::parse(&kind).ok_or_else(|| {
                    rusqlite::Error::InvalidColumnType(2, "kind".to_string(), Type::Text)
                })?;
                let to: Option<String> = row.get(3)?;
                Ok(TurnEvent {
                    id: row.get(0)?,
                    key: row.get(1)?,
                    kind,
                    to: to.and_then(|to| to.parse::<Status>().ok()),
                    note: row.get(4)?,
                    automatic: row.get(5)?,
                    accepting: row.get(6)?,
                    returning: row.get(7)?,
                })
            },
        )?;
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

    use crate::domain::{Board, Item, ReviewVerdict, StopCause};
    use crate::store::sqlite::test_support::*;
    use crate::store::{EntryVerdicts, FirstStep, NextStep};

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
}
