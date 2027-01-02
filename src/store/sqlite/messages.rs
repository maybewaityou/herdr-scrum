//! Messages between this computer and the other Machines: those that wait to be sent, and
//! what has become of those that have arrived.

use std::collections::HashSet;

use jiff::{SignedDuration, Timestamp};
use rusqlite::{OptionalExtension, Row, Transaction, params};

use super::dispatch_progress::dispatch_is_sent;
use super::error::StoreError;
use super::hub::machine_name;
use super::rework_elsewhere::TO_BEGIN;
use super::sent_progress::progress_is_sent;
use super::{Store, now_rfc3339, parse_rfc3339, rfc3339};
use crate::domain::dispatch::PROGRESS;
use crate::domain::{
    Failure, FailureKind, Incoming, LARGEST_PAYLOAD, MessageStatus, NewMessage, Outcome, Outgoing,
    is_awaited_by_human,
};

/// For how long it is known which messages were handled, which has to be longer than one can
/// have an effect. The protocol wants 31 days at least.
pub(super) const REMEMBERED_FOR: SignedDuration = SignedDuration::from_hours(32 * 24);

/// For how long the file of a message stays after that was handled.
const FILES_KEPT_FOR: SignedDuration = SignedDuration::from_hours(7 * 24);

/// The transaction in which a message takes effect.
///
/// Whoever handles one gets nothing else, so that all it does is there exactly once, however
/// often the message comes, and other messages do not have to wait for long. What a command
/// changes together with a message or a Dispatch goes through one as well, see
/// [`Store::in_one_transaction`].
pub struct Handling<'a>(pub(super) Transaction<'a>);

impl Handling<'_> {
    /// Write another message, such as an answer. Returns its id.
    pub fn send(&self, message: &NewMessage<'_>) -> Result<String, StoreError> {
        send_in_tx(&self.0, message)
    }

    /// The name of the Machine with this id, if the Hub knows it.
    pub fn machine_name(&self, id: &str) -> Result<Option<String>, StoreError> {
        machine_name(&self.0, id)
    }
}

/// Write a message in the transaction of the change that it tells of, so that there is
/// either both or none. Returns its id, which is new.
///
/// Whoever has committed that has to call `live_connection::wake`.
pub(super) fn send_in_tx(
    tx: &Transaction<'_>,
    message: &NewMessage<'_>,
) -> Result<String, StoreError> {
    send_written_at(tx, message, &now_rfc3339())
}

/// [`send_in_tx`] for a message that has to say more exactly when it was written.
pub(super) fn send_written_at(
    tx: &Transaction<'_>,
    message: &NewMessage<'_>,
    sent_at: &str,
) -> Result<String, StoreError> {
    let payload = message.payload.to_string();
    if payload.len() > LARGEST_PAYLOAD {
        return Err(StoreError::MessageTooLong {
            size: payload.len().div_ceil(1024),
        });
    }
    // A random UUID, whose version and variant are in the 13th and the 17th digit.
    let id: String = tx.query_row(
        "WITH random AS (SELECT lower(hex(randomblob(16))) AS digits)
         SELECT substr(digits, 1, 8) || '-' || substr(digits, 9, 4) || '-4' ||
                substr(digits, 14, 3) || '-8' || substr(digits, 18, 3) || '-' ||
                substr(digits, 21)
         FROM random",
        [],
        |row| row.get(0),
    )?;
    tx.execute(
        "INSERT INTO outgoing_message
           (id, hub_board_id, to_machine, kind, key, sent_at, file, payload)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            id,
            message.board,
            message.to,
            message.kind,
            message.payload["key"].as_str(),
            sent_at,
            message.file,
            payload,
        ],
    )?;
    Ok(id)
}

/// Forget what was to be sent for a board, or for all, what other Machines have said about it,
/// how its Base Branch gets to them, that this computer has told its Main Machine to be away, and
/// all Focus Requests.
pub(super) fn forget_messages(
    tx: &Transaction<'_>,
    hub_board_id: Option<&str>,
) -> Result<(), StoreError> {
    for (table, those) in [
        ("outgoing_message", ""),
        ("machine_commits", ""),
        ("sent_base", ""),
        ("received_base", ""),
        ("said_away", ""),
        ("asked_focus", ""),
        ("asked_change", ""),
        ("received_focus", ""),
        ("received_change", ""),
        ("incoming_message", "state = 'waiting' AND"),
    ] {
        let delete = format!("DELETE FROM {table} WHERE {those} (?1 IS NULL OR hub_board_id = ?1)");
        tx.execute(&delete, [hub_board_id])?;
    }
    Ok(())
}

pub(super) fn time(row: &Row<'_>, column: &str) -> rusqlite::Result<Option<Timestamp>> {
    let text: Option<String> = row.get(column)?;
    Ok(text.as_deref().and_then(parse_rfc3339))
}

pub(super) fn failure(row: &Row<'_>, text: &str, at: &str) -> rusqlite::Result<Option<Failure>> {
    let text: Option<String> = row.get(text)?;
    let times = time(row, at)?.zip(time(row, "retry_at")?);
    Ok(text
        .zip(times)
        .map(|(text, (at, retry_at))| Failure { text, at, retry_at }))
}

/// Messages of a kind for which this is less go before others.
fn in_turn(kind: &str) -> u8 {
    match kind {
        kind if is_awaited_by_human(kind) => 0,
        PROGRESS => 2,
        _ => 1,
    }
}

fn map_outgoing(row: &Row<'_>) -> rusqlite::Result<Outgoing> {
    Ok(Outgoing {
        id: row.get("id")?,
        board: row.get("hub_board_id")?,
        to: row.get("to_machine")?,
        kind: row.get("kind")?,
        key: row.get("key")?,
        sent_at: row.get("sent_at")?,
        file: row.get("file")?,
        payload: row.get("payload")?,
        problem: failure(row, "problem", "failed_at")?,
    })
}

fn map_incoming(row: &Row<'_>) -> rusqlite::Result<Incoming> {
    let payload: String = row.get("payload")?;
    Ok(Incoming {
        id: row.get("id")?,
        board: row.get("hub_board_id")?,
        from: row.get("from_machine")?,
        kind: row.get("kind")?,
        sent_at: row.get("sent_at")?,
        file: row.get("file")?,
        payload: serde_json::from_str(&payload).unwrap_or_default(),
        problem: failure(row, "note", "at")?,
    })
}

/// Forget what is so old that it does not matter any more.
fn forget_old(tx: &Transaction<'_>) -> Result<(), StoreError> {
    let before = rfc3339(Timestamp::now() - REMEMBERED_FOR);
    // The clock of the other Machine may be ahead: its message could have an effect for longer
    // than one that was written here.
    tx.execute(
        "DELETE FROM incoming_message WHERE state <> 'waiting' AND at < ?1 AND sent_at < ?1",
        [&before],
    )?;
    tx.execute(
        "DELETE FROM outgoing_message WHERE refused AND failed_at < ?1",
        [&before],
    )?;
    Ok(())
}

impl Store {
    /// Write a message that no other change belongs to. Returns its id.
    pub fn send_message(&mut self, message: &NewMessage<'_>) -> Result<String, StoreError> {
        let tx = self.write_tx()?;
        let id = send_in_tx(&tx, message)?;
        tx.commit()?;
        Ok(id)
    }

    /// Those that the Hub does not have yet, in the order in which they were written. What is
    /// about a Focus Request goes first, because a human waits for it. How far the work on an item
    /// has come goes last, because nothing else is to wait for it.
    pub fn outgoing_messages(&self) -> Result<Vec<Outgoing>, StoreError> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT * FROM outgoing_message WHERE NOT refused ORDER BY seq")?;
        let messages = stmt.query_map([], map_outgoing)?;
        let mut messages = messages.collect::<rusqlite::Result<Vec<_>>>()?;
        messages.sort_by_key(|message| in_turn(&message.kind));
        Ok(messages)
    }

    /// Record that the Hub has the message.
    pub fn message_is_sent(&mut self, id: &str) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        tx.execute("DELETE FROM outgoing_message WHERE id = ?1", [id])?;
        dispatch_is_sent(&tx, id)?;
        progress_is_sent(&tx, id)?;
        tx.commit()?;
        Ok(())
    }

    /// Record why the Hub does not have the message yet.
    pub fn message_is_not_sent(&mut self, id: &str, problem: &Failure) -> Result<(), StoreError> {
        self.end_attempt(id, problem, false)
    }

    /// Record that the Hub will never take the message, and why. Nobody tries again.
    pub fn message_is_refused(&mut self, id: &str, why: String) -> Result<(), StoreError> {
        self.end_attempt(
            id,
            &Failure::after(None, Timestamp::now(), why, FailureKind::Permanent),
            true,
        )
    }

    fn end_attempt(
        &mut self,
        id: &str,
        problem: &Failure,
        refused: bool,
    ) -> Result<(), StoreError> {
        let Failure { text, at, retry_at } = problem;
        self.conn.execute(
            "UPDATE outgoing_message SET problem = ?2, failed_at = ?3, retry_at = ?4, refused = ?5
             WHERE id = ?1",
            params![id, text, at.to_string(), retry_at.to_string(), refused],
        )?;
        Ok(())
    }

    /// Keep messages that have arrived, in this order, until they are handled. Those that have
    /// arrived before stay as they are.
    pub fn take_in_messages(&mut self, messages: &[Incoming]) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        for message in messages {
            tx.execute(
                "INSERT INTO incoming_message
                   (id, hub_board_id, from_machine, kind, key, sent_at, file, payload, state, at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'waiting', ?9)
                 ON CONFLICT (id) WHERE state <> 'forged' DO NOTHING",
                params![
                    message.id,
                    message.board,
                    message.from,
                    message.kind,
                    message.key(),
                    message.sent_at,
                    message.file,
                    message.payload.to_string(),
                    now_rfc3339(),
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Those that have arrived and were not handled yet, in the order in which they came, and
    /// with the same exceptions.
    pub fn waiting_messages(&self) -> Result<Vec<Incoming>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT * FROM incoming_message WHERE state = 'waiting' ORDER BY seq",
        )?;
        let messages = stmt.query_map([], map_incoming)?;
        let mut messages = messages.collect::<rusqlite::Result<Vec<_>>>()?;
        messages.sort_by_key(|message| in_turn(&message.kind));
        Ok(messages)
    }

    /// Have a waiting message take effect, and record in the same transaction that it has.
    /// `None` if it is not waiting any more.
    ///
    /// If `handle` returns an error, [`Outcome::Later`] or [`Outcome::UnderWay`], nothing that it
    /// did is kept.
    pub fn handle_message(
        &mut self,
        id: &str,
        handle: impl FnOnce(&Handling<'_>) -> Result<Outcome, StoreError>,
    ) -> Result<Option<Outcome>, StoreError> {
        let handling = Handling(self.write_tx()?);
        let waits = "SELECT 1 FROM incoming_message WHERE id = ?1 AND state = 'waiting'";
        if !handling.0.prepare_cached(waits)?.exists([id])? {
            return Ok(None);
        }
        let outcome = handle(&handling)?;
        let (state, note) = match &outcome {
            Outcome::Done => ("done", None),
            Outcome::Ignored(why) => ("ignored", Some(why.as_str())),
            Outcome::NotUnderstood => ("problem", None),
            Outcome::Problem(text) => ("problem", Some(text.as_str())),
            Outcome::Later(_) | Outcome::UnderWay => return Ok(Some(outcome)),
        };
        handling.0.execute(
            "UPDATE incoming_message
             SET state = ?2, note = ?3, at = ?4, payload = NULL, retry_at = NULL
             WHERE id = ?1 AND state = 'waiting'",
            params![id, state, note, Timestamp::now().to_string()],
        )?;
        forget_old(&handling.0)?;
        handling.0.commit()?;
        Ok(Some(outcome))
    }

    /// Make a change that is not the effect of a message with what is there for that: all of
    /// it, or nothing if `change` returns an error.
    ///
    /// Whoever has written a message in it has to call `live_connection::wake` afterwards.
    pub fn in_one_transaction<T>(
        &mut self,
        change: impl FnOnce(&Handling<'_>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let handling = Handling(self.write_tx()?);
        let changed = change(&handling)?;
        handling.0.commit()?;
        Ok(changed)
    }

    /// Record why a message cannot be handled yet.
    pub fn message_has_to_wait(&mut self, id: &str, why: &Failure) -> Result<(), StoreError> {
        let Failure { text, at, retry_at } = why;
        self.conn.execute(
            "UPDATE incoming_message SET note = ?2, at = ?3, retry_at = ?4
             WHERE id = ?1 AND state = 'waiting'",
            params![id, text, at.to_string(), retry_at.to_string()],
        )?;
        Ok(())
    }

    /// Record a message whose signature is wrong. Only its text is known for sure, so
    /// nothing else in it may count for anything.
    ///
    /// Returns whether that is news: nothing right has come from the Machine that it claims
    /// to be from since the last such message.
    pub fn message_is_forged(
        &mut self,
        message: &Incoming,
        note: &str,
    ) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        // Those that the Hub does not know count as one.
        let from = match machine_name(&tx, &message.from)? {
            Some(_) => message.from.as_str(),
            None => "",
        };
        let last: Option<String> = tx
            .query_row(
                "SELECT state FROM incoming_message WHERE from_machine = ?1
                 ORDER BY seq DESC LIMIT 1",
                [from],
                |row| row.get(0),
            )
            .optional()?;
        let is_news = last.as_deref() != Some("forged");
        let now = Timestamp::now();
        // The same one comes again if the Hub was not told that it is done with.
        let known = "SELECT 1 FROM incoming_message WHERE id = ?1 AND state = 'forged'";
        if !tx.prepare(known)?.exists([&message.id])? {
            tx.execute(
                "INSERT INTO incoming_message
                   (id, hub_board_id, from_machine, kind, sent_at, state, at, note)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'forged', ?6, ?7)",
                params![
                    message.id,
                    message.board,
                    from,
                    message.kind,
                    rfc3339(now),
                    now.to_string(),
                    note,
                ],
            )?;
        }
        forget_old(&tx)?;
        tx.commit()?;
        Ok(is_news)
    }

    /// The files that a message needs, by their SHA-256: one that is to be sent, or one that
    /// has arrived in the last days, because what is left to do may need it. A Rework can wait
    /// longer than that for commits, if its Main Machine is Offline. Of those that say how
    /// far the work on an item has come, only the last one is needed, and only until its commits
    /// are taken out: there can be a new one every few minutes.
    pub fn files_of_messages(&self) -> Result<HashSet<String>, StoreError> {
        let since = rfc3339(Timestamp::now() - FILES_KEPT_FOR);
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT file FROM outgoing_message WHERE NOT refused AND file IS NOT NULL
             UNION
             SELECT file FROM incoming_message
             WHERE file IS NOT NULL AND (state = 'waiting' OR (at >= ?1 AND kind <> ?2))
             UNION
             SELECT rework_file FROM received_dispatch WHERE rework_file IS NOT NULL AND {TO_BEGIN}
             UNION
             SELECT file FROM saved_progress WHERE file IS NOT NULL"
        ))?;
        let files = stmt.query_map([since.as_str(), PROGRESS], |row| row.get(0))?;
        Ok(files.collect::<rusqlite::Result<_>>()?)
    }

    /// What has become of each message that has arrived, and why: `(id, state, note)`.
    #[cfg(test)]
    pub fn message_states(&self) -> Vec<(String, String, Option<String>)> {
        let select = "SELECT id, state, note FROM incoming_message ORDER BY seq";
        let mut stmt = self.conn.prepare(select).expect("the table");
        let states = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)));
        let states = states.expect("read").collect::<rusqlite::Result<_>>();
        states.expect("read")
    }

    pub fn message_status(&self) -> Result<MessageStatus, StoreError> {
        // Times are written with as many fractional digits as they need, so they have to be
        // compared as times, not as text.
        let mut unsent = 0u32;
        let mut oldest_unsent: Option<Timestamp> = None;
        let mut sent_at_stmt = self
            .conn
            .prepare_cached("SELECT sent_at FROM outgoing_message WHERE NOT refused")?;
        let sent_at = sent_at_stmt.query_map([], |row| row.get::<_, String>(0))?;
        for sent_at in sent_at {
            unsent += 1;
            let Some(at) = parse_rfc3339(&sent_at?) else {
                continue;
            };
            oldest_unsent = Some(oldest_unsent.map_or(at, |oldest| oldest.min(at)));
        }

        let mut last_problem: Option<(Timestamp, String)> = None;
        let mut problem_stmt = self.conn.prepare_cached(
            "SELECT at, text FROM (
               SELECT failed_at AS at, problem AS text FROM outgoing_message
               UNION ALL
               SELECT at, note FROM incoming_message
               WHERE state IN ('waiting', 'problem', 'forged')
             ) WHERE text IS NOT NULL",
        )?;
        let problems = problem_stmt.query_map([], |row| {
            Ok((
                row.get::<_, Option<String>>("at")?,
                row.get::<_, String>("text")?,
            ))
        })?;
        for problem in problems {
            let (at, text) = problem?;
            let Some(at) = at.as_deref().and_then(parse_rfc3339) else {
                continue;
            };
            if last_problem.as_ref().is_none_or(|(last, _)| at > *last) {
                last_problem = Some((at, text));
            }
        }

        Ok(MessageStatus {
            unsent,
            oldest_unsent,
            last_problem,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::cell::Cell;

    use serde_json::json;

    use crate::domain::Machine;
    use crate::store::migrations;
    use crate::store::sqlite::test_support::*;

    /// Connected as `mac`, with `mini` as the other Machine and the board `b_1`, whose
    /// number here is returned as well.
    fn connected() -> (Store, i64) {
        let mut store = store();
        connect(&mut store, "m_mac");
        let board = board(&mut store);
        store.share_board(board.id, "b_1").expect("share");
        (store, board.id)
    }

    fn connect(store: &mut Store, me: &str) {
        let machine = |id: &str, name: &str| Machine {
            id: id.to_string(),
            name: name.to_string(),
            ..Machine::default()
        };
        let machines = [machine(me, "mac"), machine("m_mini", "mini")];
        store
            .connect_hub(me, "mac", true, &machines)
            .expect("connect");
    }

    fn prompt(board: &str) -> NewMessage<'_> {
        NewMessage {
            board,
            to: "m_mini",
            kind: "prompt",
            payload: json!({ "format": 1, "key": "S-1", "text": "go on" }),
            file: None,
        }
    }

    fn incoming(id: &str) -> Incoming {
        Incoming {
            id: id.to_string(),
            board: "b_1".to_string(),
            from: "m_mini".to_string(),
            kind: "agent".to_string(),
            sent_at: now_rfc3339(),
            payload: json!({ "format": 1, "key": "S-1", "nested": { "text": "\"'\n" } }),
            ..Incoming::default()
        }
    }

    fn unsent(store: &Store) -> Vec<String> {
        let messages = store.outgoing_messages().expect("list");
        messages.into_iter().map(|message| message.id).collect()
    }

    fn waiting(store: &Store) -> Vec<String> {
        let messages = store.waiting_messages().expect("list");
        messages.into_iter().map(|message| message.id).collect()
    }

    fn failure(text: &str) -> Failure {
        Failure::after(
            None,
            Timestamp::now(),
            text.to_string(),
            FailureKind::Temporary,
        )
    }

    fn age(store: &Store, table: &str, column: &str, by: SignedDuration) {
        let then = rfc3339(Timestamp::now() - by);
        let update = format!("UPDATE {table} SET {column} = ?1");
        store.conn.execute(&update, [then]).expect("age");
    }

    #[test]
    fn a_database_from_before_messages_gets_the_tables_and_keeps_the_rest() {
        let (mut store, board) = connected();
        let tables = "DROP TABLE outgoing_message; DROP TABLE incoming_message;
                      DROP TABLE machine_commits; PRAGMA user_version = 38;";
        store.conn.execute_batch(tables).expect("v38");
        migrations::migrate(&store.conn).expect("upgrade");
        let version = migrations::schema_version(&store.conn).expect("version");
        assert_eq!(version, migrations::SCHEMA_VERSION);
        assert!(store.shared_board(board).expect("look up").is_some());
        store.send_message(&prompt("b_1")).expect("write");
        store.take_in_messages(&[incoming("1")]).expect("take in");
        assert_eq!((unsent(&store).len(), waiting(&store).len()), (1, 1));
    }

    /// A process that is killed leaves an open transaction, of which nothing is kept.
    #[test]
    fn a_message_is_there_if_the_change_is_that_it_tells_of() {
        let (mut store, _) = connected();
        let name = |store: &Store| -> String {
            let name = store
                .conn
                .query_row("SELECT name FROM board", [], |row| row.get(0));
            name.expect("a name")
        };
        let before = name(&store);
        for is_killed in [true, false] {
            let tx = store.write_tx().expect("begin");
            tx.execute("UPDATE board SET name = 'changed'", [])
                .expect("change");
            send_in_tx(&tx, &prompt("b_1")).expect("write");
            if is_killed {
                drop(tx);
                assert_eq!((name(&store), unsent(&store).len()), (before.clone(), 0));
            } else {
                tx.commit().expect("commit");
                assert_eq!((&*name(&store), unsent(&store).len()), ("changed", 1));
            }
        }
    }

    #[test]
    fn messages_wait_in_their_order_until_the_hub_has_them() {
        let (mut store, _) = connected();
        let mut ids: Vec<String> = Vec::new();
        for _ in 0..20 {
            ids.push(store.send_message(&prompt("b_1")).expect("write"));
        }
        assert_eq!(unsent(&store), ids);
        let has_form = |id: &String| {
            let parts: Vec<usize> = id.split('-').map(str::len).collect();
            parts == [8, 4, 4, 4, 12] && id.as_bytes()[14] == b'4' && id.as_bytes()[19] == b'8'
        };
        assert!(ids.iter().all(has_form), "{ids:?}");
        let first = store.outgoing_messages().expect("list").remove(0);
        assert_eq!(first.payload, prompt("b_1").payload.to_string());
        assert_eq!(first.key.as_deref(), Some("S-1"));

        store.message_is_sent(&ids[0]).expect("sent");
        store
            .message_is_not_sent(&ids[1], &failure("no answer"))
            .expect("not sent");
        store
            .message_is_refused(&ids[2], "too old".to_string())
            .expect("refused");
        ids.remove(2);
        assert_eq!(unsent(&store), ids[1..], "nobody tries a refused one again");
        let second = store.outgoing_messages().expect("list").remove(0);
        assert_eq!(second.problem.expect("a problem").text, "no answer");

        let mut long = prompt("b_1");
        long.payload = json!({ "text": "x".repeat(LARGEST_PAYLOAD) });
        let error = store.send_message(&long).expect_err("too long");
        assert!(error.to_string().contains("257 KB"), "{error}");
    }

    #[test]
    fn a_message_takes_effect_once() {
        let (mut store, _) = connected();
        let messages = ["1", "2"].map(incoming);
        let effects = Cell::new(0);
        store.take_in_messages(&messages).expect("take in");
        // The Hub did not learn that they are here.
        store.take_in_messages(&messages).expect("take in");
        assert_eq!(store.waiting_messages().expect("list"), messages);

        let done = |handling: &Handling<'_>| {
            effects.set(effects.get() + 1);
            handling.send(&prompt("b_1"))?;
            Ok(Outcome::Done)
        };
        let outcome = store.handle_message("1", done).expect("handle");
        assert_eq!(outcome, Some(Outcome::Done));
        assert_eq!(store.handle_message("1", done).expect("handle"), None);
        store.take_in_messages(&messages).expect("take in");
        assert_eq!(waiting(&store), ["2"]);
        assert_eq!((effects.get(), unsent(&store).len()), (1, 1));
    }

    #[test]
    fn nothing_is_kept_of_a_message_that_has_to_wait() {
        let (mut store, _) = connected();
        store.take_in_messages(&[incoming("1")]).expect("take in");
        let later = store.handle_message("1", |handling| {
            handling.send(&prompt("b_1"))?;
            Ok(Outcome::Later("not yet".to_string()))
        });
        assert!(matches!(later, Ok(Some(Outcome::Later(_)))), "{later:?}");
        let failed = store.handle_message("1", |handling| {
            handling.send(&prompt("b_1"))?;
            Err(StoreError::MessageTooLong { size: 300 })
        });
        assert!(failed.is_err());
        assert_eq!((waiting(&store).len(), unsent(&store).len()), (1, 0));

        store
            .message_has_to_wait("1", &failure("not yet"))
            .expect("record");
        let message = store.waiting_messages().expect("list").remove(0);
        assert_eq!(message.problem.expect("a problem").text, "not yet");
    }

    /// Whoever makes up a message can give it the id of a real one, before or after that.
    #[test]
    fn a_forged_message_is_news_once_and_does_not_stand_in_for_a_real_one() {
        let (mut store, _) = connected();
        let mut forge = |id: &str, from: &str| {
            let mut message = incoming(id);
            message.from = from.to_string();
            store.message_is_forged(&message, "wrong").expect("record")
        };
        assert!(forge("1", "m_mini"));
        assert!(!forge("1", "m_mini"));
        assert!(!forge("2", "m_mini"));
        // It can claim to be from any number of Machines that nobody knows.
        assert!(forge("3", "m_9"));
        assert!(!forge("4", "m_10"));

        store.take_in_messages(&[incoming("1")]).expect("take in");
        assert_eq!(waiting(&store), ["1"]);
        store
            .handle_message("1", |_| Ok(Outcome::Done))
            .expect("handle");
        let again = store.message_is_forged(&incoming("1"), "wrong");
        assert!(again.expect("record"), "in between, all was well");
        store.take_in_messages(&[incoming("1")]).expect("take in");
        assert_eq!(waiting(&store), [""; 0], "it was handled");
        let problem = store.message_status().expect("status").last_problem;
        assert_eq!(problem.expect("a problem").1, "wrong");
    }

    /// The Hub throws them away as well.
    #[test]
    fn messages_go_with_the_board_and_the_connection_that_they_belong_to() {
        type End = fn(&mut Store, i64);
        let ends: [(End, bool); 5] = [
            (
                |store, board| store.share_board(board, "b_1").expect("again"),
                false,
            ),
            (
                |store, board| store.share_board(board, "b_3").expect("anew"),
                true,
            ),
            (
                |store, board| assert!(store.unshare_board(board).expect("unshare")),
                true,
            ),
            (|store, _| connect(store, "m_mac"), false),
            (|store, _| connect(store, "m_new"), true),
        ];
        for (index, (end, is_over)) in ends.into_iter().enumerate() {
            let (mut store, board) = connected();
            let mut other = incoming("3");
            other.board = "b_2".to_string();
            store.send_message(&prompt("b_1")).expect("write");
            store.send_message(&prompt("b_2")).expect("write");
            store
                .take_in_messages(&[incoming("1"), incoming("2"), other])
                .expect("take in");
            store
                .handle_message("1", |handling| {
                    handling.record_commits("b_1", "m_mini", &["abc".to_string()], None)?;
                    Ok(Outcome::Done)
                })
                .expect("handle");
            end(&mut store, board);

            let others = if index == 4 { 0 } else { 1 };
            let here = if is_over { 0 } else { 1 };
            assert_eq!(unsent(&store).len(), others + here, "{index}");
            assert_eq!(waiting(&store).len(), others + here, "{index}");
            let commits = store.commits_of_machine("b_1", "m_mini").expect("commits");
            assert_eq!(commits.len(), here, "{index}");
            // The Hub could still send it again.
            store.take_in_messages(&[incoming("1")]).expect("take in");
            assert_eq!(waiting(&store).len(), others + here, "{index}");
        }

        let (mut store, _) = connected();
        store.send_message(&prompt("b_1")).expect("write");
        store.take_in_messages(&[incoming("1")]).expect("take in");
        store.forget_hub().expect("disconnect");
        assert_eq!((unsent(&store).len(), waiting(&store).len()), (0, 0));
    }

    #[test]
    fn what_was_handled_is_known_for_longer_than_a_message_is_valid() {
        let (mut store, _) = connected();
        let day = SignedDuration::from_hours(24);
        let handle = |store: &mut Store, id: &str| {
            store.take_in_messages(&[incoming(id)]).expect("take in");
            store
                .handle_message(id, |_| Ok(Outcome::Done))
                .expect("handle")
        };
        assert!(handle(&mut store, "1").is_some());
        for (days, is_known) in [(31, true), (33, false)] {
            age(&store, "incoming_message", "at", day * days);
            age(&store, "incoming_message", "sent_at", day * days);
            handle(&mut store, &format!("after {days} days"));
            assert_eq!(handle(&mut store, "1").is_none(), is_known, "{days}");
        }
    }

    #[test]
    fn a_file_stays_while_a_message_may_need_it() {
        let (mut store, _) = connected();
        let mut new = prompt("b_1");
        new.file = Some("sent");
        let id = store.send_message(&new).expect("write");
        let arrived = ["waits", "handled"].map(|file| Incoming {
            file: Some(file.to_string()),
            ..incoming(file)
        });
        store.take_in_messages(&arrived).expect("take in");
        store
            .handle_message("handled", |_| Ok(Outcome::Done))
            .expect("handle");
        let files = |store: &Store| {
            let mut files: Vec<_> = Vec::from_iter(store.files_of_messages().expect("files"));
            files.sort();
            files
        };
        assert_eq!(files(&store), ["handled", "sent", "waits"]);
        store.message_is_sent(&id).expect("sent");
        age(
            &store,
            "incoming_message",
            "at",
            SignedDuration::from_hours(8 * 24),
        );
        assert_eq!(files(&store), ["waits"]);
    }

    /// Times go in as RFC 3339 with as many fractional digits as they need, so text order is
    /// not time order: `.1234Z` sorts after `.123456Z`.
    #[test]
    fn the_last_problem_is_the_latest_by_time_however_it_is_written() {
        let (mut store, _) = connected();
        let earlier = "2026-12-30T12:00:00.1234Z";
        let later = "2026-12-30T12:00:00.123456Z";
        let failure = |at: &str, text: &str| Failure {
            text: text.to_string(),
            at: at.parse().expect("a time"),
            retry_at: "2026-12-30T12:01:00Z".parse().expect("a time"),
        };

        let outgoing = store.send_message(&prompt("b_1")).expect("write");
        store
            .message_is_not_sent(&outgoing, &failure(earlier, "from here"))
            .expect("not sent");
        store.take_in_messages(&[incoming("1")]).expect("take in");
        store
            .message_has_to_wait("1", &failure(later, "from there"))
            .expect("record");

        let status = store.message_status().expect("status");
        let (at, text) = status.last_problem.expect("a problem");
        assert_eq!(text, "from there");
        assert_eq!(at, later.parse::<Timestamp>().expect("a time"));
    }

    #[test]
    fn the_oldest_unsent_is_the_earliest_by_time_however_it_is_written() {
        let (mut store, _) = connected();
        let earlier = "2026-12-30T12:00:00.1234Z";
        let later = "2026-12-30T12:00:00.123456Z";
        let first = store.send_message(&prompt("b_1")).expect("write");
        let second = store.send_message(&prompt("b_1")).expect("write");
        for (id, sent_at) in [(first.as_str(), later), (second.as_str(), earlier)] {
            let update = "UPDATE outgoing_message SET sent_at = ?2 WHERE id = ?1";
            store
                .conn
                .execute(update, params![id, sent_at])
                .expect("set");
        }

        let status = store.message_status().expect("status");
        assert_eq!(status.unsent, 2);
        assert_eq!(
            status.oldest_unsent,
            Some(earlier.parse::<Timestamp>().expect("a time"))
        );
    }

    #[test]
    fn the_status_has_what_waits_and_what_went_wrong_last() {
        let (mut store, _) = connected();
        assert_eq!(
            store.message_status().expect("status"),
            MessageStatus::default()
        );
        let first = store.send_message(&prompt("b_1")).expect("write");
        age(
            &store,
            "outgoing_message",
            "sent_at",
            SignedDuration::from_mins(5),
        );
        let second = store.send_message(&prompt("b_1")).expect("write");
        store
            .message_is_not_sent(&first, &failure("no answer"))
            .expect("not sent");
        let status = store.message_status().expect("status");
        assert_eq!(status.unsent, 2);
        let waited = Timestamp::now().duration_since(status.oldest_unsent.expect("one"));
        assert_eq!(waited.as_mins(), 5);
        assert_eq!(status.last_problem.expect("a problem").1, "no answer");

        store
            .message_is_refused(&second, "too old".to_string())
            .expect("refused");
        store.message_is_sent(&first).expect("sent");
        let status = store.message_status().expect("status");
        assert_eq!((status.unsent, status.oldest_unsent), (0, None));
        assert_eq!(status.last_problem.expect("a problem").1, "too old");

        store
            .take_in_messages(&["1", "2", "3"].map(incoming))
            .expect("take in");
        for (id, outcome) in [
            ("1", Outcome::Problem("not understood".to_string())),
            ("2", Outcome::Ignored("too late".to_string())),
            ("3", Outcome::Done),
        ] {
            store.handle_message(id, |_| Ok(outcome)).expect("handle");
        }
        let problem = store.message_status().expect("status").last_problem;
        assert_eq!(problem.expect("a problem").1, "not understood");
    }
}
