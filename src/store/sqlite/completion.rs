//! Completion Reports, kept as `completion_reported` item events.

use rusqlite::{Connection, OptionalExtension, params};

use super::agents::is_own_agent;
use super::auto_review::accept_again;
use super::error::StoreError;
use super::follow_ups::record_follow_ups;
use super::items::query_item;
use super::merge_queue::leave_queue;
use super::transitions::move_in_tx;
use super::turns::{mark_known, mark_own};
use super::{Store, now_rfc3339};
use crate::domain::{Completion, EventKind, FollowUpSource, Item, Status, event_note};

/// What a Completion Report says. A summary alone is one as well.
#[derive(Debug, Clone, Copy)]
pub struct NewReport<'a> {
    pub summary: &'a str,
    /// What is worth handling later, one text for each Follow-up.
    pub follow_ups: &'a [String],
}

impl<'a> From<&'a str> for NewReport<'a> {
    fn from(summary: &'a str) -> Self {
        Self {
            summary,
            follow_ups: &[],
        }
    }
}

/// The last Completion Report on the item's current work.
fn latest_report(conn: &Connection, item_id: i64) -> Result<Option<Completion>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT id, at, note FROM item_event
             WHERE item_id = ?1 AND kind = ?2
               AND id > COALESCE((
                 SELECT MAX(id) FROM item_event
                 WHERE item_id = ?1 AND to_status = 'in_progress'
               ), 0)
             ORDER BY id DESC LIMIT 1",
            params![item_id, EventKind::CompletionReported.as_str()],
            |row| {
                Ok(Completion::Reported {
                    event_id: row.get(0)?,
                    at: row.get(1)?,
                    summary: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                })
            },
        )
        .optional()?)
}

impl Store {
    /// Record a Completion Report and move the item to Review.
    ///
    /// An item that is already in Review only gets the report: an agent that
    /// stopped to ask a question is there before it finishes, and a finished
    /// one may correct its summary.
    ///
    /// `caller_pane` is the Herdr pane the report comes from. The human has to be
    /// notified of the first report on the current work, if it is that of the
    /// item's own agent.
    pub fn report_completion<'a>(
        &mut self,
        board_id: i64,
        key: &str,
        report: impl Into<NewReport<'a>>,
        caller_pane: Option<&str>,
    ) -> Result<Item, StoreError> {
        let NewReport {
            summary,
            follow_ups,
        } = report.into();
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if item.status != Status::Review {
            move_in_tx(&tx, board_id, key, Status::Review, EventKind::Moved)?;
        }
        // Whoever accepted it did not know of this report.
        if leave_queue(&tx, item.id, event_note::REPORTED_AGAIN)? {
            accept_again(&tx, item.id)?;
        }
        let corrects = latest_report(&tx, item.id)?.is_some();
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, ?3, ?4)",
            params![
                item.id,
                now_rfc3339(),
                EventKind::CompletionReported.as_str(),
                summary
            ],
        )?;
        let by_agent = is_own_agent(&item, caller_pane);
        if !by_agent {
            mark_own(&tx, tx.last_insert_rowid())?;
        } else if corrects {
            mark_known(&tx, tx.last_insert_rowid())?;
        }
        let agent = item.agent_name.as_deref().filter(|_| by_agent);
        let source = FollowUpSource::Developer;
        record_follow_ups(&tx, item.id, source, agent, follow_ups)?;
        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    /// How the item's current work ended: with a Completion Report, or only
    /// with its agent stopping. `None` while the work is not finished and for
    /// an item that someone moved to Review without a report.
    pub fn completion(&self, item: &Item) -> Result<Option<Completion>, StoreError> {
        if !matches!(item.status, Status::Review | Status::Blocked | Status::Done) {
            return Ok(None);
        }
        let report = latest_report(&self.conn, item.id)?;
        if report.is_some() || item.status != Status::Review {
            return Ok(report);
        }

        let entered_by: Option<String> = self
            .conn
            .query_row(
                "SELECT kind FROM item_event
                 WHERE item_id = ?1 AND to_status = 'review' AND from_status <> 'review'
                 ORDER BY id DESC LIMIT 1",
                [item.id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(
            (entered_by.as_deref() == Some(EventKind::AgentSync.as_str()))
                .then_some(Completion::Missing),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{AgentStatus, Board};
    use crate::store::AgentStateUpdate;
    use crate::store::sqlite::test_support::*;

    /// A started item whose agent runs in pane `w9:p1`.
    fn started() -> (Store, Board, String) {
        let mut store = store();
        let board = board(&mut store);
        let key = store
            .create_item(board.id, &new_item("work", Some(2)), None)
            .expect("item")
            .key;
        store.move_item(board.id, &key, Status::Ready).unwrap();
        store
            .start_item_link(board.id, &key, "w9", "w9:p1", None, "scrum-s-1")
            .expect("start");
        (store, board, key)
    }

    fn sync(store: &mut Store, board: &Board, status: AgentStatus) {
        store
            .apply_agent_states(
                board.id,
                &[AgentStateUpdate {
                    pane_id: Some("w9:p1".to_string()),
                    agent_name: Some("scrum-s-1".to_string()),
                    status,
                }],
            )
            .expect("sync");
    }

    fn completion(store: &Store, board: &Board, key: &str) -> Option<Completion> {
        let item = store.get_item(board.id, key).unwrap().unwrap();
        store.completion(&item).expect("completion")
    }

    fn summary(store: &Store, board: &Board, key: &str) -> Option<String> {
        match completion(store, board, key) {
            Some(Completion::Reported { summary, .. }) => Some(summary),
            _ => None,
        }
    }

    #[test]
    fn a_report_moves_the_item_to_review_and_is_kept() {
        let (mut store, board, key) = started();
        assert_eq!(completion(&store, &board, &key), None);

        let item = store
            .report_completion(board.id, &key, "added the retry\ntests pass", None)
            .expect("report");
        assert_eq!(item.status, Status::Review);

        let expected = Some("added the retry\ntests pass".to_string());
        assert_eq!(summary(&store, &board, &key), expected);
        // The agent stops after its report.
        sync(&mut store, &board, AgentStatus::Done);
        assert_eq!(summary(&store, &board, &key), expected);
        store.move_item(board.id, &key, Status::Done).unwrap();
        assert_eq!(summary(&store, &board, &key), expected);
    }

    #[test]
    fn an_agent_that_only_stops_has_no_report() {
        let (mut store, board, key) = started();
        sync(&mut store, &board, AgentStatus::Done);
        assert_eq!(
            completion(&store, &board, &key),
            Some(Completion::Missing),
            "in Review, but marked"
        );

        // It had asked a question, got its answer and is finished now.
        store
            .report_completion(board.id, &key, "done after the answer", None)
            .expect("report from Review");
        assert_eq!(
            summary(&store, &board, &key).as_deref(),
            Some("done after the answer")
        );
    }

    #[test]
    fn a_move_to_review_by_hand_is_not_marked() {
        let (mut store, board, key) = started();
        store.move_item(board.id, &key, Status::Review).unwrap();
        assert_eq!(completion(&store, &board, &key), None);
    }

    #[test]
    fn rework_leaves_the_old_report_in_the_history_only() {
        let (mut store, board, key) = started();
        store
            .report_completion(board.id, &key, "first", None)
            .unwrap();
        store.move_item(board.id, &key, Status::InProgress).unwrap();
        assert_eq!(completion(&store, &board, &key), None);

        sync(&mut store, &board, AgentStatus::Working);
        sync(&mut store, &board, AgentStatus::Done);
        assert_eq!(completion(&store, &board, &key), Some(Completion::Missing));

        store
            .report_completion(board.id, &key, "second", None)
            .unwrap();
        assert_eq!(summary(&store, &board, &key).as_deref(), Some("second"));

        let item = store.get_item(board.id, &key).unwrap().unwrap();
        let reports: Vec<_> = store
            .events_for_item(item.id)
            .unwrap()
            .into_iter()
            .filter(|event| event.is(EventKind::CompletionReported))
            .filter_map(|event| event.note)
            .collect();
        assert_eq!(reports, ["first", "second"]);
    }

    #[test]
    fn a_report_needs_a_legal_move_to_review() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("not started", None), None)
            .unwrap();
        assert!(
            store
                .report_completion(board.id, &item.key, "done", None)
                .is_err()
        );
        let events = store.events_for_item(item.id).unwrap();
        assert!(!events.iter().any(|e| e.is(EventKind::CompletionReported)));
    }
}
