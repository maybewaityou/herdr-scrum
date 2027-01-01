//! What the human tells agents on other Machines: what the Main Machine has on record about it,
//! and what waits on the other one until the agent has it.

use jiff::Timestamp;
use rusqlite::{OptionalExtension, Row, Transaction, params};

use super::dispatches::open_dispatch;
use super::error::StoreError;
use super::hub::hub_link;
use super::items::query_item;
use super::messages::{Handling, send_in_tx};
use super::shared_boards::shared_board;
use super::turns::NEWS_FOR;
use super::{Store, now_rfc3339, rfc3339};
use crate::domain::dispatch::{Dispatch, ReceivedDispatch};
use crate::domain::{
    EventKind, EventPayload, Item, MESSAGE_FORMAT, NOT_DELIVERED, NewMessage, NotDeliveredPayload,
    PROMPT, PromptNotDeliveredPayload, PromptPayload, PromptedPayload, Undeliverable,
};

/// What the human has written on the Main Machine for an agent of this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivedPrompt {
    /// The id of the message that brought it.
    pub id: String,
    pub item_id: i64,
    /// The id of its Dispatch.
    pub dispatch: String,
    /// What the Hub calls the board.
    pub board: String,
    /// The id of the Main Machine.
    pub main_machine: String,
    pub key: String,
    pub text: String,
}

/// What an agent on another Machine did not get, from the history of the Main Machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndeliveredPrompt {
    pub event_id: i64,
    pub key: String,
    /// Why, and how it begins; made by [`Undeliverable::note`].
    pub note: String,
    /// All of it.
    pub text: Option<String>,
}

const RECEIVED: &str = "SELECT p.id, p.item_id, p.dispatch, p.text, d.hub_board_id,
                               d.main_machine, d.key
                        FROM received_prompt p JOIN received_dispatch d ON d.id = p.dispatch";

/// SQL condition: the Dispatch `d` is the one that counts for its item, and is not over.
const COUNTS: &str = "d.superseded_at IS NULL AND d.step NOT IN ('not_started', 'ended')";

const UNDELIVERED: &str = "SELECT e.id, i.key, e.note, (
                             SELECT json_extract(sent.payload_json, '$.text')
                             FROM item_event sent
                             WHERE sent.item_id = e.item_id AND sent.kind = 'prompted'
                               AND json_extract(sent.payload_json, '$.message')
                                   = json_extract(e.payload_json, '$.message')
                           ) AS text
                           FROM item_event e JOIN item i ON i.id = e.item_id
                           WHERE i.board_id = ?1 AND e.kind = 'prompt_not_delivered'";

fn map_received(row: &Row<'_>) -> rusqlite::Result<ReceivedPrompt> {
    Ok(ReceivedPrompt {
        id: row.get("id")?,
        item_id: row.get("item_id")?,
        dispatch: row.get("dispatch")?,
        board: row.get("hub_board_id")?,
        main_machine: row.get("main_machine")?,
        key: row.get("key")?,
        text: row.get("text")?,
    })
}

fn map_undelivered(row: &Row<'_>) -> rusqlite::Result<UndeliveredPrompt> {
    let note: Option<String> = row.get("note")?;
    Ok(UndeliveredPrompt {
        event_id: row.get("id")?,
        key: row.get("key")?,
        note: note.unwrap_or_default(),
        text: row.get("text")?,
    })
}

/// It does not wait any more. `false` if another process was faster.
fn is_taken(tx: &Transaction<'_>, prompt: &ReceivedPrompt) -> Result<bool, StoreError> {
    let deleted = tx.execute("DELETE FROM received_prompt WHERE id = ?1", [&prompt.id])?;
    Ok(deleted == 1)
}

/// On the Main Machine.
impl Handling<'_> {
    /// The Dispatch of an item that is not over.
    pub fn open_dispatch(&self, item_id: i64) -> Result<Option<Dispatch>, StoreError> {
        open_dispatch(&self.0, item_id)
    }

    /// Write the message that passes `text` on to the agent of a Dispatch, and record it in the
    /// history of its item, where it begins with `preview`.
    pub fn send_prompt(
        &self,
        item: &Item,
        dispatch: &Dispatch,
        text: &str,
        preview: &str,
    ) -> Result<(), StoreError> {
        let tx = &self.0;
        let (Some(board), Some(hub)) = (shared_board(tx, item.board_id)?, hub_link(tx)?) else {
            return Err(StoreError::BoardNotShared(item.key.clone()));
        };
        if !hub.machines.iter().any(|it| it.id == dispatch.machine_id) {
            let registered = hub.machines.iter().map(|machine| machine.name.clone());
            return Err(StoreError::MachineNotRegistered {
                name: dispatch.machine.clone(),
                registered: registered.collect(),
            });
        }
        let payload = PromptPayload {
            format: MESSAGE_FORMAT,
            key: item.key.clone(),
            dispatch: dispatch.id.clone(),
            text: text.to_string(),
        };
        let message = NewMessage {
            board: &board.hub_id,
            to: &dispatch.machine_id,
            kind: PROMPT,
            payload: serde_json::to_value(payload)?,
            file: None,
        };
        let id = send_in_tx(tx, &message)?;
        // All of the text: the human gets it back if the agent does not get it.
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, note, payload_json)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                item.id,
                now_rfc3339(),
                EventKind::Prompted.as_str(),
                preview,
                EventPayload::Prompted(PromptedPayload {
                    message: id,
                    machine: dispatch.machine.clone(),
                    text: text.to_string(),
                })
                .to_json_for(EventKind::Prompted),
            ],
        )?;
        Ok(())
    }

    /// Record in the history of the item that the agent of this Dispatch did not get what the
    /// message `id` has brought. Returns the note.
    ///
    /// `None`, and nothing is recorded, if no such message was sent or that is known already.
    pub fn prompt_not_delivered(
        &self,
        dispatch: &str,
        id: &str,
        reason: &Undeliverable,
    ) -> Result<Option<String>, StoreError> {
        let tx = &self.0;
        let sent = "SELECT e.item_id, e.note, d.machine
                    FROM dispatch d JOIN item_event e ON e.item_id = d.item_id
                    WHERE d.id = ?1 AND e.kind = 'prompted'
                      AND json_extract(e.payload_json, '$.message') = ?2
                      AND NOT EXISTS (SELECT 1 FROM item_event known
                                      WHERE known.item_id = d.item_id
                                        AND known.kind = 'prompt_not_delivered'
                                        AND json_extract(known.payload_json, '$.message') = ?2)";
        let sent: Option<(i64, Option<String>, String)> = tx
            .prepare_cached(sent)?
            .query_row([dispatch, id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .optional()?;
        let Some((item, preview, machine)) = sent else {
            return Ok(None);
        };
        let note = reason.note(&machine, &preview.unwrap_or_default());
        let note = note.to_string();
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, note, payload_json)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                item,
                now_rfc3339(),
                EventKind::PromptNotDelivered.as_str(),
                note,
                EventPayload::PromptNotDelivered(PromptNotDeliveredPayload {
                    message: id.to_string(),
                })
                .to_json_for(EventKind::PromptNotDelivered),
            ],
        )?;
        Ok(Some(note))
    }
}

/// On the Machine that an item is dispatched to.
impl Handling<'_> {
    /// Keep what the message `id` has brought for the agent of an item, until it has it.
    pub fn keep_prompt(
        &self,
        id: &str,
        dispatch: &ReceivedDispatch,
        item_id: i64,
        text: &str,
    ) -> Result<(), StoreError> {
        self.0.execute(
            "INSERT INTO received_prompt (id, dispatch, item_id, text, received_at)
             VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (id) DO NOTHING",
            params![id, dispatch.id, item_id, text, now_rfc3339()],
        )?;
        Ok(())
    }
}

impl Store {
    /// The Machine that has worked on an item last, if that is over and no agent was linked to
    /// the item since: whatever is linked to it then is still the agent there.
    pub fn ended_dispatch(&self, item: &Item) -> Result<Option<String>, StoreError> {
        if item.pane_id.is_some() {
            return Ok(None);
        }
        let mut stmt = self.conn.prepare_cached(
            "SELECT d.machine FROM dispatch d
             WHERE d.seq = (SELECT max(seq) FROM dispatch WHERE item_id = ?1)
               AND d.ended_at IS NOT NULL
               AND NOT EXISTS (SELECT 1 FROM item_event e WHERE e.item_id = ?1
                                 AND ((e.kind = 'linked' AND e.at >= d.ended_at)
                                      OR (e.kind = 'started' AND e.at > d.ended_at)))",
        )?;
        Ok(stmt.query_row([item.id], |row| row.get(0)).optional()?)
    }

    /// The items for whose agents something waits here.
    pub fn items_with_prompts(&self) -> Result<Vec<i64>, StoreError> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT item_id FROM received_prompt GROUP BY item_id")?;
        let items = stmt.query_map([], |row| row.get(0))?;
        Ok(items.collect::<rusqlite::Result<_>>()?)
    }

    /// What the agent of an item has to get next, in the order in which it was written.
    ///
    /// What belongs to a Dispatch that is over is dropped: the human has ended the work, and
    /// the Main Machine expects no answer any more.
    pub fn next_prompt(&mut self, item_id: i64) -> Result<Option<ReceivedPrompt>, StoreError> {
        let tx = self.write_tx()?;
        tx.execute(
            &format!(
                "DELETE FROM received_prompt WHERE item_id = ?1 AND dispatch NOT IN
                   (SELECT d.id FROM received_dispatch d WHERE {COUNTS})"
            ),
            [item_id],
        )?;
        let next = format!("{RECEIVED} WHERE p.item_id = ?1 ORDER BY p.seq LIMIT 1");
        let next = tx.query_row(&next, [item_id], map_received).optional()?;
        tx.commit()?;
        Ok(next)
    }

    pub fn item_of_prompt(&self, prompt: &ReceivedPrompt) -> Result<Item, StoreError> {
        let select = "SELECT board_id, key FROM item WHERE id = ?1";
        let item: Option<(i64, String)> = self
            .conn
            .query_row(select, [prompt.item_id], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()?;
        let item = match item {
            Some((board, key)) => query_item(&self.conn, board, &key)?,
            None => None,
        };
        item.ok_or_else(|| StoreError::ItemNotFound(prompt.key.clone()))
    }

    /// The agent has it. The history of the item here says so, as for what is written here.
    pub fn prompt_is_delivered(
        &mut self,
        prompt: &ReceivedPrompt,
        preview: &str,
    ) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        if is_taken(&tx, prompt)? {
            tx.execute(
                "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, ?3, ?4)",
                params![
                    prompt.item_id,
                    now_rfc3339(),
                    EventKind::Prompted.as_str(),
                    preview
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The agent does not get it, and the Main Machine has to hear why.
    ///
    /// Whoever calls this has to call `live_connection::wake` afterwards.
    pub fn prompt_is_not_delivered(
        &mut self,
        prompt: &ReceivedPrompt,
        reason: &Undeliverable,
    ) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        if is_taken(&tx, prompt)? {
            let payload = NotDeliveredPayload {
                format: MESSAGE_FORMAT,
                key: prompt.key.clone(),
                dispatch: prompt.dispatch.clone(),
                message: prompt.id.clone(),
                reason: reason.as_str().to_string(),
            };
            let answer = NewMessage {
                board: &prompt.board,
                to: &prompt.main_machine,
                kind: NOT_DELIVERED,
                payload: serde_json::to_value(payload)?,
                file: None,
            };
            send_in_tx(&tx, &answer)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// What agents on other Machines did not get and nobody has notified the human of.
    pub fn unannounced_prompts(&self, board_id: i64) -> Result<Vec<UndeliveredPrompt>, StoreError> {
        let since = rfc3339(Timestamp::now() - NEWS_FOR);
        let mut stmt = self.conn.prepare_cached(&format!(
            "{UNDELIVERED} AND e.announced_at IS NULL AND e.at >= ?2 ORDER BY e.id"
        ))?;
        let prompts = stmt.query_map(params![board_id, since], map_undelivered)?;
        Ok(prompts.collect::<rusqlite::Result<_>>()?)
    }

    /// What agents on other Machines did not get, from the events after the one with this id.
    pub fn undelivered_prompts_after(
        &self,
        board_id: i64,
        event_id: i64,
    ) -> Result<Vec<UndeliveredPrompt>, StoreError> {
        let mut stmt = self
            .conn
            .prepare_cached(&format!("{UNDELIVERED} AND e.id > ?2 ORDER BY e.id"))?;
        let prompts = stmt.query_map([board_id, event_id], map_undelivered)?;
        Ok(prompts.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::{Value, json};

    use crate::domain::dispatch::{DispatchEnd, ReceivedStep, StopReason};
    use crate::domain::{Board, Status};
    use crate::store::migrations;
    use crate::store::sqlite::test_support::*;
    use crate::test_dispatch::TestDispatch;

    fn item(store: &Store, board: &Board, key: &str) -> Item {
        let item = store.get_item(board.id, key).expect("look up");
        item.expect("the item")
    }

    /// The Main Machine, whose item is at `mini`.
    fn main_machine() -> (Store, Board, TestDispatch) {
        let mut store = store();
        let board = board(&mut store);
        let dispatch = dispatched_to_mini(&mut store, &board);
        (store, board, dispatch)
    }

    /// `mini`, with the item from there.
    fn other_machine() -> (Store, Board, TestDispatch) {
        let mut store = store();
        let board = board(&mut store);
        let dispatch = received_from_mac(&mut store, &board);
        (store, board, dispatch)
    }

    fn send(store: &mut Store, item: &Item, text: &str) -> Result<(), StoreError> {
        store.in_one_transaction(|handling| {
            let dispatch = handling.open_dispatch(item.id)?.expect("a dispatch");
            handling.send_prompt(item, &dispatch, text, &text[..5])
        })
    }

    fn not_delivered(store: &mut Store, dispatch: &str, id: &str) -> Option<String> {
        let reason = Undeliverable::Exited;
        let recorded = store
            .in_one_transaction(|handling| handling.prompt_not_delivered(dispatch, id, &reason));
        recorded.expect("record")
    }

    fn keep(store: &mut Store, dispatch: &TestDispatch, id: &str, text: &str) {
        let item = store.items_of(dispatch);
        let received = store.received_dispatch(item).expect("look up");
        let received = received.expect("the dispatch");
        let kept =
            store.in_one_transaction(|handling| handling.keep_prompt(id, &received, item, text));
        kept.expect("keep");
    }

    impl Store {
        fn items_of(&self, dispatch: &TestDispatch) -> i64 {
            let select = "SELECT id FROM item WHERE key = ?1";
            let id = self
                .conn
                .query_row(select, [&dispatch.key], |row| row.get(0));
            id.expect("the item")
        }
    }

    /// `kind: note` of what happened to an item since it has started.
    fn history(store: &Store, item: i64) -> Vec<String> {
        let events = store.events_for_item(item).expect("events").into_iter();
        let events = events.skip_while(|event| !event.is(EventKind::Started));
        let events = events.skip(1);
        let texts =
            events.map(|event| format!("{}: {}", event.kind, event.note.unwrap_or_default()));
        texts.collect()
    }

    #[test]
    fn a_database_from_before_gets_the_table_and_keeps_the_rest() {
        let (mut store, _, dispatch) = other_machine();
        let before = "DROP TABLE received_prompt; PRAGMA user_version = 43;";
        store
            .conn
            .execute_batch(before)
            .expect("the version before");
        migrations::migrate(&store.conn).expect("upgrade");
        let version = migrations::schema_version(&store.conn).expect("version");
        assert_eq!(version, migrations::SCHEMA_VERSION);
        keep(&mut store, &dispatch, "1", "go on");
        assert_eq!(store.items_with_prompts().expect("list").len(), 1);
    }

    #[test]
    fn the_message_and_the_history_are_written_together_or_not_at_all() {
        let (mut store, board, dispatch) = main_machine();
        let item = item(&store, &board, &dispatch.key);
        send(&mut store, &item, "commit first").expect("send");
        let messages = store.outgoing_messages().expect("list");
        assert_eq!(messages.len(), 1);
        let message = &messages[0];
        assert_eq!(
            (
                &*message.kind,
                &*message.to,
                &*message.board,
                message.key.as_deref()
            ),
            ("prompt", "m_mini", "b_1", Some(&*item.key))
        );
        let payload: Value = serde_json::from_str(&message.payload).expect("json");
        let mut expected = dispatch.payload();
        expected["text"] = json!("commit first");
        assert_eq!(payload, expected);
        assert_eq!(history(&store, item.id), ["prompted: commi"]);

        let full = "CREATE TRIGGER full BEFORE INSERT ON item_event
                    BEGIN SELECT RAISE(ABORT, 'disk full'); END";
        store.conn.execute_batch(full).expect("trigger");
        assert!(send(&mut store, &item, "again").is_err());
        store.conn.execute_batch("DROP TRIGGER full").expect("drop");
        assert_eq!(store.outgoing_messages().expect("list").len(), 1);

        let too_long = "x".repeat(300 * 1024);
        let refused = send(&mut store, &item, &too_long);
        assert!(matches!(refused, Err(StoreError::MessageTooLong { .. })));

        // Nobody would pick it up.
        store
            .conn
            .execute("DELETE FROM machine WHERE name = 'mini'", [])
            .expect("revoke");
        let refused = send(&mut store, &item, "again");
        assert!(
            matches!(refused, Err(StoreError::MachineNotRegistered { name, .. })
            if name == "mini")
        );
        store.unshare_board(board.id).expect("unshare");
        let refused = send(&mut store, &item, "again");
        assert!(matches!(refused, Err(StoreError::BoardNotShared(_))));
        assert_eq!(history(&store, item.id), ["prompted: commi"]);
    }

    #[test]
    fn what_was_not_delivered_is_recorded_once_and_only_if_it_was_sent() {
        let (mut store, board, dispatch) = main_machine();
        let item = item(&store, &board, &dispatch.key);
        send(&mut store, &item, "first text").expect("send");
        send(&mut store, &item, "second text").expect("send");
        let [first, second] = &store.outgoing_messages().expect("list")[..] else {
            panic!("two messages");
        };
        assert_eq!(not_delivered(&mut store, &dispatch.id, "another"), None);
        assert_eq!(not_delivered(&mut store, "another", &first.id), None);
        let note = "not delivered by mini, the agent has exited: secon";
        let recorded = not_delivered(&mut store, &dispatch.id, &second.id);
        assert_eq!(recorded.as_deref(), Some(note));
        assert_eq!(not_delivered(&mut store, &dispatch.id, &second.id), None);
        let expected = [
            "prompted: first",
            "prompted: secon",
            &format!("prompt_not_delivered: {note}"),
        ];
        assert_eq!(history(&store, item.id), expected);

        let news = store.unannounced_prompts(board.id).expect("list");
        assert_eq!(news.len(), 1);
        assert_eq!((&*news[0].key, &*news[0].note), (&*item.key, note));
        assert_eq!(news[0].text.as_deref(), Some("second text"), "all of it");
        let after = |id| store.undelivered_prompts_after(board.id, id).expect("list");
        assert_eq!(after(0), news);
        assert_eq!(after(news[0].event_id), []);
        assert!(store.claim_announcement(news[0].event_id).expect("claim"));
        assert_eq!(store.unannounced_prompts(board.id).expect("list"), []);
    }

    #[test]
    fn an_agent_gets_one_after_the_other_until_the_work_is_over() {
        let (mut store, _, dispatch) = other_machine();
        let item = store.items_of(&dispatch);
        for (id, text) in [
            ("b", "first"),
            ("a", "second"),
            ("c", "third"),
            ("b", "again"),
        ] {
            keep(&mut store, &dispatch, id, text);
        }
        assert_eq!(store.items_with_prompts().expect("list"), [item]);
        let next = |store: &mut Store| store.next_prompt(item).expect("look up");
        let first = next(&mut store).expect("the first");
        assert_eq!(first.text, "first");
        assert_eq!((&*first.board, &*first.main_machine), ("b_1", "m_mac"));
        assert_eq!(store.item_of_prompt(&first).expect("look up").id, item);
        assert_eq!(
            next(&mut store).as_ref(),
            Some(&first),
            "until somebody has it"
        );
        for _ in 0..2 {
            store.prompt_is_delivered(&first, "first").expect("record");
        }
        assert_eq!(history(&store, item), ["prompted: first"]);

        let second = next(&mut store).expect("the second");
        for _ in 0..2 {
            let reason = Undeliverable::Other("no".to_string());
            let recorded = store.prompt_is_not_delivered(&second, &reason);
            recorded.expect("record");
        }
        let answers = store.outgoing_messages().expect("list");
        assert_eq!(answers.len(), 1);
        assert_eq!(
            (&*answers[0].kind, &*answers[0].to),
            ("not_delivered", "m_mac")
        );
        let payload: Value = serde_json::from_str(&answers[0].payload).expect("json");
        let mut expected = dispatch.payload();
        expected["message"] = json!("a");
        expected["reason"] = json!("no");
        assert_eq!(payload, expected);
        assert_eq!(history(&store, item).len(), 1, "the main machine has it");

        assert_eq!(next(&mut store).expect("the third").text, "third");
        let stopped = store.in_one_transaction(|handling| {
            handling.set_received_step(&dispatch.id, ReceivedStep::Ended(StopReason::TakenBack))
        });
        stopped.expect("stop");
        assert_eq!(next(&mut store), None);
        assert!(store.items_with_prompts().expect("list").is_empty());
    }

    #[test]
    fn an_item_was_at_a_machine_last_until_an_agent_works_on_it_here() {
        let (mut store, board, dispatch) = main_machine();
        let ended = |store: &Store| {
            let item = item(store, &board, &dispatch.key);
            store.ended_dispatch(&item).expect("look up")
        };
        assert_eq!(ended(&store), None);
        let end = DispatchEnd::Stopped(StopReason::TakenBack);
        let done = store.in_one_transaction(|handling| handling.end_dispatch(&dispatch.id, &end));
        done.expect("end");
        assert_eq!(ended(&store).as_deref(), Some("mini"));

        let id = item(&store, &board, &dispatch.key).id;
        let earlier = "UPDATE dispatch SET ended_at = '2026-12-01T00:00:00Z' WHERE item_id = ?1";
        store.conn.execute(earlier, [id]).expect("backdate");
        let started = "UPDATE item_event SET at = '2026-11-30T00:00:00Z' WHERE item_id = ?1";
        store.conn.execute(started, [id]).expect("backdate");
        assert_eq!(ended(&store).as_deref(), Some("mini"));
        store.unlink_item(board.id, &dispatch.key).expect("unlink");
        assert_eq!(ended(&store).as_deref(), Some("mini"));
        store
            .move_item(board.id, &dispatch.key, Status::Ready)
            .expect("ready");
        let start = store.start_item_link(board.id, &dispatch.key, "w1", "w1:p1", None, "dev");
        start.expect("start here");
        assert_eq!(ended(&store), None);
        store.unlink_item(board.id, &dispatch.key).expect("unlink");
        assert_eq!(ended(&store), None, "it has no agent, and was here last");

        let own = ready_item(&mut store, board.id);
        let own = item(&store, &board, &own);
        assert_eq!(store.ended_dispatch(&own).expect("look up"), None);
    }
}
