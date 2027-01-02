//! Completion Reports, kept as `completion_reported` item events.

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use super::agents::is_own_agent;
use super::auto_review::{accept_again, review_is_due};
use super::error::StoreError;
use super::finalize::report_during_merge;
use super::follow_ups::record_follow_ups;
use super::goals::insert_dod_check;
use super::items::query_item;
use super::merge_queue::leave_queue;
use super::rework_elsewhere::is_reported_meanwhile;
use super::saved_progress::report_replaces_progress;
use super::sent_progress::progress_is_reported;
use super::told_agents::tell_rest;
use super::transitions::move_in_tx;
use super::turns::{mark_known, mark_own};
use super::waiting::developer_waits;
use super::{Store, now_rfc3339};
use crate::domain::dispatch::ReceivedStep;
use crate::domain::{
    AgentStatus, Completion, CompletionPayload, DodCheckResult, EventKind, EventPayload,
    FollowUpSource, Item, NewMessage, OpenCheck, SeenReport, Status, event_note,
};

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

/// A Completion Report that has come from another Machine, with the checks that ran there.
#[derive(Debug, Clone, Copy)]
pub struct IncomingReport<'a> {
    /// The id of the message that brought it.
    pub message: &'a str,
    /// The number of the Dispatch that it belongs to.
    pub dispatch: &'a str,
    pub report: NewReport<'a>,
    pub checks: &'a [DodCheckResult],
}

/// What is on record about an [`IncomingReport`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordedReport {
    /// Its `completion_reported` event.
    pub event_id: i64,
    /// Whether the item was handed on to its review, see [`Store::settle_incoming`].
    pub is_settled: bool,
}

/// The payload of the event names the message.
fn recorded_report(
    conn: &Connection,
    item_id: i64,
    message: &str,
) -> Result<Option<RecordedReport>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT id, COALESCE(json_extract(payload_json, '$.settled'), 0) AS settled
             FROM item_event
             WHERE item_id = ?1 AND kind = ?2 AND json_extract(payload_json, '$.message') = ?3",
            params![item_id, EventKind::CompletionReported.as_str(), message],
            |row| {
                Ok(RecordedReport {
                    event_id: row.get("id")?,
                    is_settled: row.get("settled")?,
                })
            },
        )
        .optional()?)
}

/// Record a Completion Report on `item` and move it to Review. Returns the id of the event.
fn record_report(
    tx: &Transaction<'_>,
    item: &Item,
    report: NewReport<'_>,
    by_agent: bool,
) -> Result<i64, StoreError> {
    if item.status != Status::Review {
        let (board_id, kind) = (item.board_id, EventKind::Moved);
        move_in_tx(tx, board_id, &item.key, Status::Review, kind)?;
    } else if by_agent {
        // It may have needed approval for this, and got as far as running the command.
        developer_waits(tx, item, false, AgentStatus::Working.as_str(), None)?;
    }
    // Whoever accepted it did not know of this report.
    if leave_queue(tx, item.id, event_note::REPORTED_AGAIN)? {
        accept_again(tx, item.id)?;
    }
    // Together with the report: otherwise it could be merged without anybody knowing of it.
    report_during_merge(tx, item.id)?;
    let corrects = latest_report(tx, item.id)?.is_some();
    tx.execute(
        "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, ?3, ?4)",
        params![
            item.id,
            now_rfc3339(),
            EventKind::CompletionReported.as_str(),
            report.summary
        ],
    )?;
    let event_id = tx.last_insert_rowid();
    if !by_agent {
        mark_own(tx, event_id)?;
    } else if corrects {
        mark_known(tx, event_id)?;
    }
    let agent = item.agent_name.as_deref().filter(|_| by_agent);
    let source = FollowUpSource::Developer;
    record_follow_ups(tx, item.id, source, agent, report.follow_ups)?;
    Ok(event_id)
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
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let by_agent = is_own_agent(&item, caller_pane);
        record_report(&tx, &item, report.into(), by_agent)?;
        // Together with the report: nobody would review it if this process was killed now.
        review_is_due(&tx, item.id)?;
        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    /// The same for a report that has come from another Machine. The human hears of it like
    /// of one that an agent gives here, although it comes from no pane.
    ///
    /// Its checks count like a run of them here, once the item is in Review.
    ///
    /// All of that is one transaction and happens once for each message: if the report is on
    /// record already, nothing changes. [`StoreError::DispatchOver`] if it is not, and the
    /// Dispatch has ended meanwhile.
    pub fn report_incoming(
        &mut self,
        board_id: i64,
        key: &str,
        incoming: IncomingReport<'_>,
    ) -> Result<Item, StoreError> {
        self.in_one_transaction(|handling| {
            let tx = &handling.0;
            let find = || {
                let item = query_item(tx, board_id, key)?;
                item.ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
            };
            let item = find()?;
            if recorded_report(tx, item.id, incoming.message)?.is_some() {
                return Ok(item);
            }
            handling.dispatch_reported(incoming.dispatch)?;
            report_replaces_progress(tx, item.id, incoming.message)?;
            let event_id = record_report(tx, &item, incoming.report, true)?;
            tx.execute(
                "UPDATE item_event SET payload_json = ?1 WHERE id = ?2",
                params![
                    EventPayload::Completion(CompletionPayload {
                        message: incoming.message.to_string(),
                        settled: None,
                    })
                    .to_json_for(EventKind::CompletionReported),
                    event_id
                ],
            )?;
            if !incoming.checks.is_empty() {
                insert_dod_check(tx, item.id, incoming.checks, 0)?;
            }
            find()
        })
    }

    /// [`Self::report_completion`] on the Machine that the Main Machine has dispatched the item
    /// to: `message` tells that one of the report, and is written with it or not at all. The
    /// Follow-ups are only in there, because it is the Main Machine where somebody decides
    /// about them. What that one does not know yet about the Steps and the checks goes first;
    /// `check` are those that are under way.
    ///
    /// Whoever calls this has to call `live_connection::wake` afterwards.
    pub fn report_to_main_machine(
        &mut self,
        board_id: i64,
        key: &str,
        summary: &str,
        message: &NewMessage<'_>,
        check: Option<OpenCheck>,
        caller_pane: Option<&str>,
    ) -> Result<Item, StoreError> {
        self.in_one_transaction(|handling| {
            let find = || {
                let item = query_item(&handling.0, board_id, key)?;
                item.ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
            };
            let item = find()?;
            let dispatch = message.payload["dispatch"].as_str().unwrap_or_default();
            tell_rest(&handling.0, item.id, check)?;
            handling.set_received_step(dispatch, ReceivedStep::Reported)?;
            handling.0.execute(
                "UPDATE received_dispatch SET reported_commit = ?2 WHERE id = ?1",
                params![dispatch, message.payload["commit"].as_str()],
            )?;
            progress_is_reported(&handling.0, dispatch, message.payload["commit"].as_str())?;
            is_reported_meanwhile(&handling.0, dispatch)?;
            let by_agent = is_own_agent(&item, caller_pane);
            record_report(&handling.0, &item, summary.into(), by_agent)?;
            handling.send(message)?;
            find()
        })
    }

    /// The last report on the current work of an item in Review, if it has come from another
    /// Machine and its worktree is not ready yet, see [`Self::settle_incoming`]: the id of its
    /// message and the summary.
    pub fn unsettled_report(&self, item: &Item) -> Result<Option<(String, String)>, StoreError> {
        let latest = match self.completion(item)? {
            Some(Completion::Reported { event_id, .. }) if item.status == Status::Review => {
                event_id
            }
            _ => return Ok(None),
        };
        Ok(self
            .conn
            .query_row(
                "SELECT json_extract(payload_json, '$.message'), COALESCE(note, '')
                 FROM item_event
                 WHERE id = ?1 AND json_extract(payload_json, '$.message') IS NOT NULL
                   AND json_extract(payload_json, '$.settled') IS NULL",
                [latest],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    /// Whether the report that came with `message` is on record.
    pub fn incoming_report(
        &self,
        item_id: i64,
        message: &str,
    ) -> Result<Option<RecordedReport>, StoreError> {
        recorded_report(&self.conn, item_id, message)
    }

    /// Nothing is left to do for the report that came with `message`: its worktree is ready,
    /// and the item was handed on to its review.
    pub fn settle_incoming(&self, item_id: i64, message: &str) -> Result<(), StoreError> {
        let ids: Vec<i64> = {
            let mut stmt = self.conn.prepare(
                "SELECT id FROM item_event
                 WHERE item_id = ?1 AND kind = ?2
                   AND json_extract(payload_json, '$.message') = ?3",
            )?;
            let rows = stmt.query_map(
                params![item_id, EventKind::CompletionReported.as_str(), message],
                |row| row.get(0),
            )?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for id in ids {
            self.conn.execute(
                "UPDATE item_event SET payload_json = ?1 WHERE id = ?2",
                params![
                    EventPayload::Completion(CompletionPayload {
                        message: message.to_string(),
                        settled: Some(1),
                    })
                    .to_json_for(EventKind::CompletionReported),
                    id
                ],
            )?;
        }
        Ok(())
    }

    /// What the board shows of an item in Review to whoever decides about it. Another Machine that
    /// has looked at a copy says what it has seen, and both read it here.
    pub fn seen_report(&self, item: &Item) -> Result<SeenReport, StoreError> {
        let since = "SELECT at FROM item_event
                     WHERE item_id = ?1 AND to_status = 'review' AND from_status IS NOT 'review'
                     ORDER BY id DESC LIMIT 1";
        let mut since = self.conn.prepare_cached(since)?;
        let since = since.query_row([item.id], |row| row.get(0)).optional()?;
        let reported_at = match latest_report(&self.conn, item.id)? {
            Some(Completion::Reported { at, .. }) => Some(at),
            _ => None,
        };
        Ok(SeenReport {
            status: item.status,
            since,
            reported_at,
        })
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

    use crate::domain::dispatch::StopReason;
    use crate::domain::{AgentStatus, Automation, Board, LARGEST_PAYLOAD, REPORT};
    use crate::store::AgentStateUpdate;
    use crate::store::sqlite::test_support::*;
    use crate::test_dispatch::{self, TestDispatch};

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

    #[test]
    fn a_report_from_another_machine_is_recorded_once_for_each_message() {
        let mut store = store();
        let board = board(&mut store);
        let TestDispatch { id, key, .. } = dispatched_to_mini(&mut store, &board);
        let nobody_goes_on = Automation {
            review: false,
            facilitator: false,
        };
        let check = |passed: bool| DodCheckResult {
            text: "Tests pass".to_string(),
            command: "true".to_string(),
            passed,
            exit_code: None,
            output: String::new(),
            commit: Some("abc".to_string()),
            machine: None,
        };
        let follow_ups = ["later".to_string()];
        let report = |message, checks| IncomingReport {
            message,
            dispatch: &id,
            report: NewReport {
                summary: "done",
                follow_ups: &follow_ups,
            },
            checks,
        };
        let state = |store: &Store, item: &Item| {
            let passed = store.passed_checks(item.id, "abc").expect("checks");
            let follow_ups = store.follow_ups_of_item(item.id).expect("follow-ups");
            let events = store.events_for_item(item.id).expect("events");
            (passed.len(), follow_ups.len(), events.len())
        };

        let checks = [check(true)];
        let first = report("m-1", &checks);
        let item = store.report_incoming(board.id, &key, first).expect("first");
        assert_eq!(item.status, Status::Review);
        assert_eq!(summary(&store, &board, &key).as_deref(), Some("done"));
        // It comes from no pane, but it is not the human who says so.
        let turns = store.your_turns(board.id, nobody_goes_on).expect("turns");
        assert!(turns.contains(&key));
        let recorded = |store: &Store, message: &str| {
            let recorded = store.incoming_report(item.id, message).expect("query");
            recorded.map(|it| it.is_settled)
        };
        assert_eq!(recorded(&store, "m-1"), Some(false));
        assert_eq!(recorded(&store, "m-2"), None);

        let before = state(&store, &item);
        assert_eq!((before.0, before.1), (1, 1));
        let (_, shown) = store.latest_dod_check(item.id).unwrap().expect("a run");
        assert_eq!(shown, checks);
        let dispatch = store.open_dispatch(item.id).unwrap().expect("it goes on");
        assert!(dispatch.reported_at.is_some());
        store.report_incoming(board.id, &key, first).expect("again");
        assert_eq!(state(&store, &item), before);
        let unsettled = |store: &Store| {
            let item = store.get_item(board.id, &key).unwrap().unwrap();
            let report = store.unsettled_report(&item).expect("query");
            report.map(|(message, _)| message)
        };
        assert_eq!(unsettled(&store).as_deref(), Some("m-1"));

        // Another message can say the same.
        store.settle_incoming(item.id, "m-1").expect("settle");
        assert_eq!(unsettled(&store), None);
        let failed = [check(false)];
        let second = report("m-2", &failed);
        store
            .report_incoming(board.id, &key, second)
            .expect("second");
        assert_eq!(recorded(&store, "m-1"), Some(true));
        assert_eq!(recorded(&store, "m-2"), Some(false));
        let after = state(&store, &item);
        // The item has this Follow-up already, and the check has failed.
        assert_eq!((after.0, after.1), (1, 1));
        assert!(after.2 > before.2);

        // One that cannot be recorded leaves nothing behind.
        store.move_item(board.id, &key, Status::Done).expect("done");
        let before = state(&store, &item);
        let third = report("m-3", &checks);
        let refused = store.report_incoming(board.id, &key, third);
        let over = |error: &StoreError| matches!(error, StoreError::DispatchOver(it) if *it == id);
        assert!(refused.as_ref().is_err_and(over), "{refused:?}");
        assert_eq!(state(&store, &item), before);
    }

    #[test]
    fn a_report_to_the_main_machine_is_recorded_together_with_its_message() {
        let mut store = store();
        let board = board(&mut store);
        let dispatch = received_from_mac(&mut store, &board);
        let key = &dispatch.key;
        let report = |store: &mut Store, summary: &str| {
            let mut payload = dispatch.payload();
            payload["summary"] = summary.into();
            let message = NewMessage {
                board: &dispatch.board,
                to: &dispatch.main_machine,
                kind: REPORT,
                payload,
                file: None,
            };
            let pane = Some(test_dispatch::PANE);
            store.report_to_main_machine(board.id, key, summary, &message, None, pane)
        };
        let step = |store: &Store, item: &Item| {
            let received = store.received_dispatch(item.id).expect("query");
            received.map(|received| received.step)
        };

        let long = "long ".repeat(LARGEST_PAYLOAD / 4);
        assert!(
            report(&mut store, &long).is_err(),
            "the hub would refuse it"
        );
        let item = store.get_item(board.id, key).unwrap().unwrap();
        assert_eq!(item.status, Status::InProgress);
        assert_eq!(step(&store, &item), Some(ReceivedStep::Started));

        let item = report(&mut store, "done").expect("report");
        assert_eq!(item.status, Status::Review);
        assert_eq!(step(&store, &item), Some(ReceivedStep::Reported));
        assert_eq!(summary(&store, &board, key).as_deref(), Some("done"));
        let sent = store.outgoing_messages().expect("messages");
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].kind, REPORT);
        assert_eq!(sent[0].to, dispatch.main_machine);

        // The Main Machine does not wait for it any more.
        let over = ReceivedStep::Ended(StopReason::TakenBack);
        store
            .in_one_transaction(|handling| handling.set_received_step(&dispatch.id, over))
            .expect("stop");
        let refused = report(&mut store, "done after all");
        assert!(matches!(refused, Err(StoreError::DispatchOver(_))));
        assert_eq!(store.outgoing_messages().expect("messages").len(), 1);
    }
}
