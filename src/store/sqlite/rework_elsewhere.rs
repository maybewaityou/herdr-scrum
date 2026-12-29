//! The Rework of an item that is at another Machine: what the Main Machine and the other one
//! keep of it.
//!
//! The Main Machine returns the item and writes the `rework` message in one transaction, and
//! does not wait for the other one, which may be Offline. It keeps what the message contained
//! until something comes back. If no agent can go on with the item, that is as if the item had
//! never been returned: it is in Review again, and up to the human.
//!
//! An agent may have exited after its report. That is no news to the Main Machine once the item
//! is returned, because a new one starts for the Rework then, but the message may come late. So
//! the Main Machine forgets how the agent was, and does not believe that it has exited until it
//! has heard anything else: the other Machine says so of an agent that has got the reason.
//!
//! The other Machine records what it has to begin, and a process of its own does that. The
//! answer goes together with the end of that record.

use rusqlite::{Transaction, params};

use super::dispatches::{map_dispatch, map_received, open_dispatch, set_received_step};
use super::error::StoreError;
use super::items::{ITEM_COLUMNS, map_item};
use super::messages::{Handling, send_in_tx};
use super::received::answer;
use super::rework::{NewRework, return_in_tx};
use super::shared_boards::shared_board;
use super::told_agents::tell_status;
use super::transitions::{apply_transition, await_linked_agent};
use super::{Store, clean_text, now_rfc3339};
use crate::domain::agent_message::ToldStatus;
use crate::domain::dispatch::{
    Dispatch, NOT_STARTED, REWORK, ReceivedDispatch, ReceivedStep, ReworkPayload, STARTED,
};
use crate::domain::{EventKind, Item, Message, NewMessage, Status, event_note};

// ---------------------------------------------------------------------------
// On the Main Machine
// ---------------------------------------------------------------------------

/// A Rework that the other Machine has got, or is about to get, and has not answered yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRework {
    pub dispatch: Dispatch,
    pub board_id: i64,
    pub rework: ReworkPayload,
    /// Why the Hub will never take the message.
    pub refused: Option<String>,
    /// The Machine has answered that it cannot use the Bundle, because it lacks commits.
    pub lacks_commits: bool,
    /// It was sent for the same reason before.
    pub is_second_attempt: bool,
}

fn item_of(tx: &Transaction<'_>, dispatch: &Dispatch) -> Result<Item, StoreError> {
    let select = format!("SELECT {ITEM_COLUMNS} FROM item WHERE id = ?1");
    Ok(tx.query_row(&select, [dispatch.item_id], map_item)?)
}

/// Write the message, and remember what is in it.
fn send(
    tx: &Transaction<'_>,
    dispatch: &Dispatch,
    item: &Item,
    payload: &ReworkPayload,
    file: Option<&str>,
) -> Result<(), StoreError> {
    let board = shared_board(tx, item.board_id)?
        .ok_or_else(|| StoreError::BoardNotShared(item.key.clone()))?;
    let content = serde_json::to_value(payload)?;
    let message = NewMessage {
        board: &board.hub_id,
        to: &dispatch.machine_id,
        kind: REWORK,
        payload: content.clone(),
        file,
    };
    let id = send_in_tx(tx, &message)?;
    tx.execute(
        "UPDATE dispatch SET rework = ?2, rework_message = ?3, reworks_sent = reworks_sent + 1,
                             lacks_commits = 0
         WHERE id = ?1",
        params![dispatch.id, content.to_string(), id],
    )?;
    Ok(())
}

/// Nothing is to be sent once more any more. Returns whether there was anything.
fn forget(tx: &Transaction<'_>, dispatch: &Dispatch) -> Result<bool, StoreError> {
    let changed = tx.execute(
        "UPDATE dispatch SET rework = NULL, rework_message = NULL, reworks_sent = 0,
                             lacks_commits = 0
         WHERE id = ?1 AND rework IS NOT NULL",
        [&dispatch.id],
    )?;
    Ok(changed > 0)
}

/// Whatever the Machine has said about the agent is not about the one that does the Rework.
fn forget_status(tx: &Transaction<'_>, dispatch: &Dispatch) -> Result<(), StoreError> {
    let forget = "UPDATE dispatch SET agent_status = NULL WHERE id = ?1";
    tx.execute(forget, [&dispatch.id])?;
    Ok(())
}

impl Handling<'_> {
    /// Whether nothing has come yet from the agent that is to do the Rework.
    pub(super) fn agent_lacks_rework(&self, dispatch: &Dispatch) -> Result<bool, StoreError> {
        let mut stmt = self.0.prepare_cached(
            "SELECT 1 FROM dispatch
             WHERE id = ?1 AND rework IS NOT NULL AND agent_status IS NULL",
        )?;
        Ok(stmt.exists([&dispatch.id])?)
    }

    /// Return an item from Review to the Machine that has worked on it. `payload` is what that
    /// one gets, with the Bundle `file` if it lacks commits.
    pub fn return_to_machine(
        &self,
        dispatch: &Dispatch,
        rework: NewRework<'_>,
        payload: &ReworkPayload,
        file: Option<&str>,
    ) -> Result<(), StoreError> {
        let tx = &self.0;
        if open_dispatch(tx, dispatch.item_id)?.is_none_or(|open| open.id != dispatch.id) {
            return Err(StoreError::DispatchOver(dispatch.id.clone()));
        }
        let item = item_of(tx, dispatch)?;
        return_in_tx(tx, &item, rework, true)?;
        await_linked_agent(tx, &item)?;
        forget(tx, dispatch)?;
        forget_status(tx, dispatch)?;
        send(tx, dispatch, &item, payload, file)
    }

    /// Send the same Rework once more, now with a Bundle that has what the Machine lacks.
    pub fn send_rework_again(
        &self,
        dispatch: &Dispatch,
        payload: &ReworkPayload,
        file: Option<&str>,
    ) -> Result<(), StoreError> {
        let item = item_of(&self.0, dispatch)?;
        send(&self.0, dispatch, &item, payload, file)
    }

    /// The Machine has started a new `agent` for the Rework. Nothing happens if it was not
    /// waited for.
    pub fn rework_has_begun(&self, dispatch: &Dispatch, agent: &str) -> Result<(), StoreError> {
        if !forget(&self.0, dispatch)? {
            return Ok(());
        }
        forget_status(&self.0, dispatch)?;
        let values = [agent.to_string(), dispatch.machine.clone()];
        let note = Message::new(event_note::STARTED_ON, values).to_string();
        let item = item_of(&self.0, dispatch)?;
        if item.status == Status::Review {
            // The earlier agent has stopped before the Rework got there.
            let (to, kind) = (Status::InProgress, EventKind::Started);
            apply_transition(&self.0, &item, to, None, kind, Some(&note))?;
        } else {
            self.0.execute(
                "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, ?3, ?4)",
                params![
                    item.id,
                    now_rfc3339(),
                    EventKind::Started.as_str(),
                    clean_text(Some(&note))
                ],
            )?;
        }
        // Its brief starts the work, so it does not have to pick that up first.
        self.0.execute(
            "UPDATE item SET agent_name = ?2, awaiting_agent_work = 0 WHERE id = ?1",
            params![dispatch.item_id, clean_text(Some(agent))],
        )?;
        Ok(())
    }

    /// No agent goes on with the item, which `note` says why: it is in Review again, as if the
    /// Rework had failed here. The Dispatch goes on. `false` if no Rework was waited for.
    pub fn rework_has_failed(
        &self,
        dispatch: &Dispatch,
        note: &Message,
    ) -> Result<bool, StoreError> {
        if !forget(&self.0, dispatch)? {
            return Ok(false);
        }
        let item = item_of(&self.0, dispatch)?;
        let note = clean_text(Some(&note.to_string()));
        // The human may have done something else with it since.
        if matches!(item.status, Status::InProgress | Status::Blocked) {
            let (to, kind) = (Status::Review, EventKind::DispatchFailed);
            apply_transition(&self.0, &item, to, None, kind, note.as_deref())?;
        }
        Ok(true)
    }

    /// The same if `message` is the one that the Rework was sent with.
    pub fn rework_has_failed_with(
        &self,
        dispatch: &Dispatch,
        message: &str,
        note: &Message,
    ) -> Result<bool, StoreError> {
        let is_it = "SELECT 1 FROM dispatch WHERE id = ?1 AND rework_message = ?2";
        let is_it = self.0.prepare_cached(is_it)?;
        if !{ is_it }.exists([&*dispatch.id, message])? {
            return Ok(false);
        }
        self.rework_has_failed(dispatch, note)
    }
}

impl Store {
    /// The Reworks of all boards that are to be looked after: those that are not answered.
    pub fn open_reworks(&self) -> Result<Vec<OpenRework>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT d.*, i.board_id, CASE WHEN m.refused THEN m.problem END AS refusal
             FROM dispatch d
             JOIN item i ON i.id = d.item_id
             LEFT JOIN outgoing_message m ON m.id = d.rework_message
             WHERE d.ended_at IS NULL AND d.rework IS NOT NULL
             ORDER BY d.seq",
        )?;
        let mut rows = stmt.query([])?;
        let mut open = Vec::new();
        while let Some(row) = rows.next()? {
            let payload: String = row.get("rework")?;
            open.push(OpenRework {
                dispatch: map_dispatch(row)?,
                board_id: row.get("board_id")?,
                rework: serde_json::from_str(&payload)?,
                refused: row.get("refusal")?,
                lacks_commits: row.get("lacks_commits")?,
                is_second_attempt: row.get::<_, i64>("reworks_sent")? > 1,
            });
        }
        Ok(open)
    }
}

// ---------------------------------------------------------------------------
// On the Machine that the item is at
// ---------------------------------------------------------------------------

/// SQL condition: a Rework of this `received_dispatch` is still to be begun, and wanted.
const TO_BEGIN: &str = "rework IS NOT NULL AND superseded_at IS NULL
                        AND step NOT IN ('not_started', 'ended')";

/// A Rework that has come from the Main Machine, and whose agent does not have it yet.
#[derive(Debug, Clone)]
pub struct ReceivedRework {
    pub received: ReceivedDispatch,
    /// On the board of this computer.
    pub item: Item,
    pub rework: ReworkPayload,
    /// The SHA-256 of the Bundle that came with it.
    pub file: Option<String>,
    /// When a process set out to begin it.
    pub begun_at: Option<String>,
}

/// Nothing is to be begun any more, and the item is `Started` or `Reported` again. Returns
/// whether there was anything.
fn is_begun(
    tx: &Transaction<'_>,
    received: &ReceivedDispatch,
    step: ReceivedStep,
) -> Result<bool, StoreError> {
    let changed = tx.execute(
        &format!(
            "UPDATE received_dispatch
             SET rework = NULL, rework_file = NULL, rework_begun_at = NULL
             WHERE id = ?1 AND {TO_BEGIN}"
        ),
        [&received.id],
    )?;
    if changed == 0 {
        return Ok(false);
    }
    set_received_step(tx, &received.id, step)?;
    Ok(true)
}

/// Where a Dispatch is without the Rework.
fn step_before(received: &ReceivedDispatch) -> ReceivedStep {
    match received.reported {
        Some(_) => ReceivedStep::Reported,
        None => ReceivedStep::Started,
    }
}

impl Handling<'_> {
    /// Record that an item is to be worked on again. `false` if the last Rework of it is not
    /// begun yet.
    pub fn receive_rework(
        &self,
        received: &ReceivedDispatch,
        rework: &ReworkPayload,
        file: Option<&str>,
    ) -> Result<bool, StoreError> {
        let changed = self.0.execute(
            "UPDATE received_dispatch
             SET rework = ?2, rework_file = ?3, rework_begun_at = NULL
             WHERE id = ?1 AND rework IS NULL",
            params![received.id, serde_json::to_string(rework)?, file],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        // Its agent may report again as soon as it has the reason.
        set_received_step(&self.0, &received.id, ReceivedStep::Started)?;
        Ok(true)
    }

    /// An agent goes on with the item. The Main Machine hears of a `new` one, by its name. If
    /// it is the one that has done the work before, how it is will be told as if that had
    /// changed, because until then the Main Machine takes it that nobody has the reason.
    pub fn rework_is_begun(
        &self,
        received: &ReceivedDispatch,
        new: Option<&str>,
    ) -> Result<(), StoreError> {
        // It may have reported already.
        let step = self.received_step(&received.id)?.unwrap_or(received.step);
        if !is_begun(&self.0, received, step)? {
            return Ok(());
        }
        if let Some(name) = new {
            let forget = "UPDATE received_dispatch SET told_status = NULL WHERE id = ?1";
            self.0.execute(forget, [&received.id])?;
            answer(&self.0, received, (step, STARTED), ("agent_name", name))?;
        } else {
            let select = format!("SELECT {ITEM_COLUMNS} FROM item WHERE id = ?1");
            let item = self.0.query_row(&select, [received.item_id], map_item)?;
            tell_status(&self.0, &item, ToldStatus::Unknown)?;
        }
        Ok(())
    }

    /// No agent goes on with the item, and the Main Machine hears why.
    pub fn rework_is_not_begun(
        &self,
        received: &ReceivedDispatch,
        reason: &str,
    ) -> Result<(), StoreError> {
        let step = step_before(received);
        if is_begun(&self.0, received, step)? {
            answer(&self.0, received, (step, NOT_STARTED), ("reason", reason))?;
        }
        Ok(())
    }

    /// The Bundle builds on commits that are not here. `has` says which ones are, and the Main
    /// Machine sends the Rework once more after that.
    pub fn rework_lacks_commits(
        &self,
        received: &ReceivedDispatch,
        has: &NewMessage<'_>,
    ) -> Result<(), StoreError> {
        if is_begun(&self.0, received, step_before(received))? {
            send_in_tx(&self.0, has)?;
        }
        Ok(())
    }

    fn received_step(&self, id: &str) -> Result<Option<ReceivedStep>, StoreError> {
        let mut stmt = self
            .0
            .prepare_cached("SELECT * FROM received_dispatch WHERE id = ?1")?;
        let mut rows = stmt.query([id])?;
        let received = rows.next()?.map(map_received).transpose()?;
        Ok(received.map(|received| received.step))
    }
}

impl Store {
    /// The Reworks that are still to be begun here, in the order in which their items came.
    pub fn reworks_to_begin(&self) -> Result<Vec<ReceivedRework>, StoreError> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT * FROM received_dispatch
             WHERE item_id IS NOT NULL AND {TO_BEGIN} ORDER BY seq"
        ))?;
        let select = format!("SELECT {ITEM_COLUMNS} FROM item WHERE id = ?1");
        let mut item = self.conn.prepare_cached(&select)?;
        let mut rows = stmt.query([])?;
        let mut reworks = Vec::new();
        while let Some(row) = rows.next()? {
            let payload: String = row.get("rework")?;
            let received = map_received(row)?;
            reworks.push(ReceivedRework {
                item: item.query_row([received.item_id], map_item)?,
                received,
                rework: serde_json::from_str(&payload)?,
                file: row.get("rework_file")?,
                begun_at: row.get("rework_begun_at")?,
            });
        }
        Ok(reworks)
    }

    /// Get to be the only process that starts another one for this.
    pub fn claim_rework(&self, received: &ReceivedDispatch) -> Result<bool, StoreError> {
        let claimed = self.conn.execute(
            &format!(
                "UPDATE received_dispatch SET rework_begun_at = ?2
                 WHERE id = ?1 AND rework_begun_at IS NULL AND {TO_BEGIN}"
            ),
            params![received.id, now_rfc3339()],
        )?;
        Ok(claimed > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use jiff::Timestamp;

    use crate::domain::dispatch::ReturnedBy;
    use crate::domain::{Board, Outcome, ReworkBy};
    use crate::store::sqlite::test_support::*;
    use crate::test_dispatch::{AGENT, TestDispatch};

    const REWORK: NewRework<'_> = NewRework {
        by: ReworkBy::Human,
        reason: "no tests",
        commit: None,
        unmerged_base: None,
    };

    fn payload(dispatch: &TestDispatch) -> ReworkPayload {
        ReworkPayload {
            format: 1,
            key: dispatch.key.clone(),
            dispatch: dispatch.id.clone(),
            by: ReturnedBy::Human,
            reason: REWORK.reason.to_string(),
            head: "9b2d7f3e5a1c4d6e8f0a2b4c6d8e0f1a3b5c7d9e".to_string(),
        }
    }

    fn item(store: &Store, board: &Board) -> Item {
        let item = store.get_item(board.id, "S-1").expect("look up");
        item.expect("the item")
    }

    /// The kinds of what is still to be sent.
    fn sent(store: &Store) -> Vec<String> {
        let messages = store.outgoing_messages().expect("list").into_iter();
        messages.map(|message| message.kind).collect()
    }

    /// The Main Machine, which has just returned the item to `mini`.
    fn returned() -> (Store, Board, Dispatch) {
        let mut store = store();
        let board = board(&mut store);
        let sample = dispatched_to_mini(&mut store, &board);
        let dispatch = store.open_dispatch(item(&store, &board).id);
        let dispatch = dispatch.expect("look up").expect("a dispatch");
        give_back(&mut store, &board, &dispatch, &payload(&sample));
        (store, board, dispatch)
    }

    fn give_back(store: &mut Store, board: &Board, dispatch: &Dispatch, payload: &ReworkPayload) {
        // What has happened to its agent after the report is known by then.
        is(store, dispatch, ToldStatus::Gone);
        if item(store, board).status != Status::Review {
            store
                .move_item(board.id, "S-1", Status::Review)
                .expect("move");
        }
        store
            .in_one_transaction(|handling| {
                handling.return_to_machine(dispatch, REWORK, payload, None)
            })
            .expect("return");
        assert_eq!(item(store, board).status, Status::InProgress);
    }

    fn is(store: &mut Store, dispatch: &Dispatch, status: ToldStatus) -> Outcome {
        let now = Timestamp::now();
        let outcome = store.in_one_transaction(|handling| handling.agent_is(dispatch, status, now));
        outcome.expect("handle")
    }

    fn has_failed(store: &mut Store, dispatch: &Dispatch) -> bool {
        let note = Message::verbatim("no space left");
        let failed =
            store.in_one_transaction(|handling| handling.rework_has_failed(dispatch, &note));
        failed.expect("fail")
    }

    #[test]
    fn news_of_the_earlier_agent_do_not_end_a_rework() {
        let (mut store, board, dispatch) = returned();
        let late = is(&mut store, &dispatch, ToldStatus::Gone);
        assert!(matches!(late, Outcome::Ignored(_)), "{late:?}");
        assert_eq!(item(&store, &board).status, Status::InProgress);
        // It has the reason now, and has yet to pick it up.
        for status in [ToldStatus::Unknown, ToldStatus::Idle] {
            is(&mut store, &dispatch, status);
            assert_eq!(item(&store, &board).status, Status::InProgress);
        }
        is(&mut store, &dispatch, ToldStatus::Gone);
        assert_eq!(item(&store, &board).status, Status::Review);

        // Another one starts all the same: the first had only seemed to be there still.
        let begin = |store: &mut Store| {
            store.in_one_transaction(|handling| handling.rework_has_begun(&dispatch, "scrum-2"))
        };
        begin(&mut store).expect("begin");
        let begun = item(&store, &board);
        assert_eq!(begun.status, Status::InProgress);
        assert_eq!(begun.agent_name.as_deref(), Some("scrum-2"));
        assert!(!begun.awaiting_agent_work);
        // This is about the new one.
        is(&mut store, &dispatch, ToldStatus::Gone);
        assert_eq!(item(&store, &board).status, Status::Review);
        begin(&mut store).expect("nothing to do");
        assert_eq!(item(&store, &board).status, Status::Review);
    }

    #[test]
    fn a_rework_is_open_until_something_comes_back() {
        let (mut store, board, dispatch) = returned();
        let [open] = &store.open_reworks().expect("list")[..] else {
            panic!("one");
        };
        assert!(!open.lacks_commits && !open.is_second_attempt);
        assert_eq!(sent(&store), ["rework"]);
        let rework = open.rework.clone();
        store
            .in_one_transaction(|handling| {
                handling.commits_are_missing(&dispatch)?;
                handling.send_rework_again(&dispatch, &rework, None)
            })
            .expect("send again");
        let [again] = &store.open_reworks().expect("list")[..] else {
            panic!("one");
        };
        assert!(!again.lacks_commits && again.is_second_attempt);
        assert_eq!(sent(&store), ["rework", "rework"]);

        assert!(has_failed(&mut store, &dispatch));
        assert_eq!(item(&store, &board).status, Status::Review);
        assert!(!has_failed(&mut store, &dispatch), "nobody waits for it");
        assert_eq!(store.open_reworks().expect("list"), []);
        assert!(store.open_dispatch(dispatch.item_id).unwrap().is_some());

        // Its report says that an agent there has gone on with it.
        give_back(&mut store, &board, &dispatch, &rework);
        assert!(!store.open_reworks().expect("list")[0].is_second_attempt);
        store
            .in_one_transaction(|handling| handling.dispatch_reported(&dispatch.id))
            .expect("report");
        assert_eq!(store.open_reworks().expect("list"), []);
        assert!(!has_failed(&mut store, &dispatch));
        assert_eq!(item(&store, &board).status, Status::InProgress);
    }

    /// `mini`, which has got a Rework for the item that it has reported.
    fn got() -> (Store, Board, ReceivedRework) {
        let mut store = store();
        let board = board(&mut store);
        let sample = received_from_mac(&mut store, &board);
        let received = store.received_dispatch(item(&store, &board).id);
        let mut received = received.expect("look up").expect("a dispatch");
        received.reported = Some("9b2d7f3".to_string());
        let receive = |store: &mut Store| {
            store.in_one_transaction(|handling| {
                handling.receive_rework(&received, &payload(&sample), None)
            })
        };
        assert!(receive(&mut store).expect("receive"));
        assert!(!receive(&mut store).expect("receive"), "one at a time");
        let mut reworks = store.reworks_to_begin().expect("list");
        let mut rework = reworks.pop().expect("a rework");
        rework.received = received;
        (store, board, rework)
    }

    fn step(store: &Store, rework: &ReceivedRework) -> ReceivedStep {
        let received = store.received_dispatch(rework.item.id).expect("look up");
        received.expect("a dispatch").step
    }

    #[test]
    fn the_main_machine_hears_what_becomes_of_a_rework() {
        for (new, kind) in [(Some("scrum-2"), "started"), (None, "agent")] {
            let (mut store, _, rework) = got();
            assert!(store.claim_rework(&rework.received).expect("claim"));
            assert!(!store.claim_rework(&rework.received).expect("claim"));
            for _ in 0..2 {
                store
                    .in_one_transaction(|handling| handling.rework_is_begun(&rework.received, new))
                    .expect("begin");
            }
            assert_eq!(sent(&store), [kind]);
            assert_eq!(step(&store, &rework), ReceivedStep::Started);
            assert!(store.reworks_to_begin().expect("list").is_empty());
        }

        let (mut store, board, rework) = got();
        store
            .in_one_transaction(|handling| handling.rework_is_not_begun(&rework.received, "why"))
            .expect("fail");
        assert_eq!(sent(&store), ["not_started"]);
        assert_eq!(step(&store, &rework), ReceivedStep::Reported);
        assert_eq!(item(&store, &board).agent_name.as_deref(), Some(AGENT));
    }

    #[test]
    fn nobody_begins_a_rework_of_an_item_that_was_taken_back() {
        let (mut store, _, rework) = got();
        store
            .in_one_transaction(|handling| {
                set_received_step(
                    &handling.0,
                    &rework.received.id,
                    ReceivedStep::Ended(crate::domain::dispatch::StopReason::TakenBack),
                )
            })
            .expect("stop");
        assert!(store.reworks_to_begin().expect("list").is_empty());
        assert!(!store.claim_rework(&rework.received).expect("claim"));
        store
            .in_one_transaction(|handling| handling.rework_is_not_begun(&rework.received, "why"))
            .expect("nothing to do");
        assert_eq!(sent(&store), [""; 0]);
    }
}
