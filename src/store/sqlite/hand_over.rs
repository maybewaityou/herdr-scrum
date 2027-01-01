//! The items that go on at another Machine because the one that has them is not there: the human
//! has sent it away, or it is Offline for longer than they want to wait.
//!
//! Taking them back and putting them into the Start Queue is one transaction. So wherever a
//! process is interrupted, an item is either at its Machine or on its way to the next one. They
//! go before the others in the queue: somebody has begun with them already.
//!
//! The Machine is asked how far the work has come in the end, also if it seems to be Offline. If
//! it is not, the item waits for that for [a moment](WAITS_FOR), and is then started with what is
//! saved. What comes later than that has no effect, see [`saved_progress`](super::saved_progress).

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use super::agents::this_server;
use super::dispatches::{OPEN, map_dispatch, open_dispatch};
use super::error::StoreError;
use super::hub::hub_link;
use super::items::{ITEM_COLUMNS_QUALIFIED, map_item};
use super::messages::{Handling, time};
use super::reviews::guard_unattended;
use super::rework::{NewRework, return_in_tx};
use super::take_back::{call_off, is_online, let_go};
use super::{Store, now_rfc3339, rfc3339};
use crate::domain::dispatch::{Dispatch, PROGRESS};
use crate::domain::facilitator::format_lasted;
use crate::domain::{EventKind, Item, Message, QueuedStart, REPORT, event_note};

/// For how long an item waits for the last thing that its Machine has done. An older version does
/// not send any, and the Machine may have gone just now.
const WAITS_FOR: SignedDuration = SignedDuration::from_mins(2);

/// How much longer it waits for something that has come and is not on its branch yet. That takes
/// some seconds, but it may fail.
const SAVED_WITHIN: SignedDuration = SignedDuration::from_mins(1);

/// Why the items of a Machine go on elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotThere {
    /// The human has said so.
    Away,
    /// It has been Offline for this long.
    Offline(SignedDuration),
}

/// Which items of a Machine go on elsewhere.
#[derive(Debug, Clone, Copy)]
pub struct HandOver<'a> {
    pub machine_id: &'a str,
    pub why: NotThere,
    /// Leave those there that the human has given to it. Only the Start Queue may think again
    /// about what it has chosen itself.
    pub only_chosen: bool,
    /// The ids of the items that stay there, because no other Machine could go on with them.
    pub staying: &'a [i64],
    /// The kind of the agent for an item of which nobody knows any more what it had.
    pub agent: &'a str,
}

/// An item that was taken from a Machine to go on at another one.
#[derive(Debug, Clone)]
pub struct HandedOver {
    /// As it is now.
    pub item: Item,
    /// The Machine that has had it.
    pub machine: String,
}

/// What became of an item that was handed over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WentOn {
    pub turn: i64,
    pub item_id: i64,
    pub board_id: i64,
    /// The slug of its board.
    pub board: String,
    pub key: String,
    /// The Machine that has had it.
    pub from: String,
    pub at: Timestamp,
    /// Whether it still waits in the Start Queue.
    pub is_queued: bool,
    /// The Machine that has it now, or that has not started it. `None` as long as there is none.
    pub to: Option<String>,
    /// Whether no agent has started there.
    pub is_not_started: bool,
    pub with: WorkGoesOn,
}

/// What an item goes on with that was handed over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkGoesOn {
    /// The work as it was then. If the rest is `left_out`, that was not committed, and is only on
    /// the Machine that has had the item.
    From { at: Timestamp, left_out: bool },
    /// Nothing that was done there is saved.
    Unsaved,
    /// No agent had started there.
    Unstarted,
}

impl WorkGoesOn {
    /// What is here of the Dispatch that has ended for a hand-over: the columns `is_started`,
    /// `reported_at`, `saved_at` and `left_out`.
    fn of(row: &Row<'_>) -> rusqlite::Result<Self> {
        if let Some(at) = time(row, "saved_at")? {
            let left_out = row.get("left_out")?;
            return Ok(Self::From { at, left_out });
        }
        if let Some(at) = time(row, "reported_at")? {
            let left_out = false;
            return Ok(Self::From { at, left_out });
        }
        Ok(if row.get("is_started")? {
            Self::Unsaved
        } else {
            Self::Unstarted
        })
    }

    fn note(self, from: &str, to: &str) -> Message {
        let machines = [from.to_string(), to.to_string()];
        let [from, to] = machines;
        match self {
            Self::From { at, left_out } if left_out => {
                let values = [from.clone(), to, local(at), from];
                Message::new(event_note::HANDED_OVER_LEFT_OUT, values)
            }
            Self::From { at, .. } => Message::new(event_note::HANDED_OVER, [from, to, local(at)]),
            Self::Unsaved => {
                let values = [from.clone(), to, from];
                Message::new(event_note::HANDED_OVER_UNSAVED, values)
            }
            Self::Unstarted => {
                let values = [from.clone(), to, from];
                Message::new(event_note::HANDED_OVER_UNSTARTED, values)
            }
        }
    }
}

/// A moment in the words of whoever sits here.
fn local(at: Timestamp) -> String {
    let at = at.to_zoned_datetime(TimeZone::system());
    at.strftime("%Y-%m-%d %H:%M").to_string()
}

/// SQL condition: the Dispatch `d` of the item `i` can go on elsewhere. What is in Review stays:
/// its commits are here. So does what is on its way there, because the report has come.
const UNFINISHED: &str = "i.archived_at IS NULL AND i.status IN ('ready', 'in_progress', 'blocked')
      AND NOT EXISTS (SELECT 1 FROM incoming_message m
                      WHERE m.state = 'waiting' AND m.kind = ?2 AND m.key = i.key
                        AND m.from_machine = d.machine_id
                        AND json_extract(m.payload, '$.dispatch') = d.id)";

/// SQL: how far the work of the Dispatch `?1` has come is here, but has not taken effect yet. Its
/// file may still be on its way. If something is wrong with it, nobody knows whether it ever will.
const HAS_NEWS: &str = "SELECT 1 FROM incoming_message
     WHERE state = 'waiting' AND kind = ?2 AND note IS NULL AND from_machine = ?3
       AND json_extract(payload, '$.dispatch') = ?1";

/// The open Dispatches at a Machine of what is not finished there, with their items, in the order
/// in which they were dispatched.
fn unfinished(
    conn: &Connection,
    machine_id: &str,
    board_id: Option<i64>,
    only_chosen: bool,
) -> Result<Vec<(Item, Dispatch)>, StoreError> {
    let mut stmt = conn.prepare_cached(&format!(
        "{OPEN} AND d.machine_id = ?1 AND {UNFINISHED} AND (d.is_chosen OR NOT ?3)
           AND (?4 IS NULL OR i.board_id = ?4)
         ORDER BY d.seq"
    ))?;
    let values = params![machine_id, REPORT, only_chosen, board_id];
    let open = stmt.query_map(values, map_dispatch)?;
    let mut found = Vec::new();
    for dispatch in open {
        let dispatch = dispatch?;
        found.push((item_by_id(conn, dispatch.item_id)?, dispatch));
    }
    Ok(found)
}

pub(super) fn item_by_id(conn: &Connection, id: i64) -> Result<Item, StoreError> {
    let select = format!("SELECT {ITEM_COLUMNS_QUALIFIED} FROM item WHERE item.id = ?1");
    Ok(conn.query_row(&select, [id], map_item)?)
}

/// What a [`HandOver`] takes from the Machine.
fn to_hand_over(
    conn: &Connection,
    hand_over: HandOver<'_>,
) -> Result<Vec<(Item, Dispatch)>, StoreError> {
    let HandOver {
        machine_id,
        only_chosen,
        staying,
        ..
    } = hand_over;
    let mut items = unfinished(conn, machine_id, None, only_chosen)?;
    items.retain(|(item, _)| !staying.contains(&item.id));
    Ok(items)
}

/// See [`Store::hand_over`]. Only if it `waits_for_news`, an item can stay for now.
fn hand_over_in_tx(
    tx: &Transaction<'_>,
    hand_over: HandOver<'_>,
    waits_for_news: bool,
) -> Result<Vec<HandedOver>, StoreError> {
    let mut handed_over = Vec::new();
    for (item, open) in to_hand_over(tx, hand_over)? {
        let news = params![open.id, PROGRESS, hand_over.machine_id];
        if waits_for_news && tx.prepare_cached(HAS_NEWS)?.exists(news)? {
            continue;
        }
        // Nobody else is to be at work on one that is not in Review. If somebody is, the next step
        // tries again.
        if guard_unattended(tx, &item).is_ok() {
            // One whose agent has not started has done nothing yet.
            let is_worked_on = !open.is_starting();
            handed_over.push(hand_over_one(tx, &item, &open, hand_over, is_worked_on)?);
        }
    }
    Ok(handed_over)
}

/// Take one item from its Machine, and put it into the queue. If somebody `is_worked_on` it there,
/// it waits for what that has done last.
fn hand_over_one(
    tx: &Transaction<'_>,
    item: &Item,
    open: &Dispatch,
    hand_over: HandOver<'_>,
    is_worked_on: bool,
) -> Result<HandedOver, StoreError> {
    let machine = open.machine.clone();
    call_off(tx, item, open, true)?;
    tx.execute("UPDATE item SET machine = NULL WHERE id = ?1", [item.id])?;
    let note = match hand_over.why {
        NotThere::Away => Message::new(event_note::TAKEN_FROM_AWAY, [machine.clone()]),
        NotThere::Offline(lasted) => {
            let values = [machine.clone(), format_lasted(lasted)];
            Message::new(event_note::TAKEN_FROM_OFFLINE, values)
        }
    };
    let_go(tx, item, &note.to_string())?;

    let now = Timestamp::now();
    // Its agent may start on this computer: then where the human has last queued something.
    tx.execute(
        "INSERT INTO queued_start (item_id, agent_kind, herdr_socket, queued_at, anywhere, is_first)
         VALUES (?1,
                 COALESCE((SELECT agent FROM dispatch WHERE id = ?2), ?3),
                 COALESCE((SELECT q.herdr_socket FROM queued_start q JOIN item i ON i.id = q.item_id
                           WHERE i.board_id = ?4 ORDER BY q.item_id = ?1 DESC, q.id DESC LIMIT 1),
                          ?5),
                 ?6, 1, 1)",
        params![
            item.id,
            open.id,
            hand_over.agent,
            item.board_id,
            this_server(),
            rfc3339(now)
        ],
    )?;
    let turn = tx.last_insert_rowid();
    let waits = is_worked_on && is_online(tx, &machine)?;
    let waits_until = if waits { now + WAITS_FOR } else { now };
    tx.execute(
        "INSERT INTO hand_over (turn, item_id, dispatch, at, waits_until)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![turn, item.id, open.id, rfc3339(now), rfc3339(waits_until)],
    )?;
    Ok(HandedOver {
        item: item_by_id(tx, item.id)?,
        machine,
    })
}

/// SQL: whether the entry of the Start Queue in `h.turn` still waits for the last thing that the
/// Machine has done, at the time `?1`. What came is here before `?2`.
const WAITS_FOR_WORK: &str =
    "SELECT d.machine FROM hand_over h JOIN dispatch d ON d.id = h.dispatch
     WHERE h.turn = ?3
       AND ((d.awaits_last AND h.waits_until > ?1)
            OR (h.waits_until > ?2 AND EXISTS (
                  SELECT 1 FROM saved_progress p
                  WHERE p.item_id = h.item_id AND p.dispatch = h.dispatch
                    AND (p.state = 'arrived' AND NOT p.is_unusable
                         OR p.state = 'saved' AND NOT p.is_settled))))";

/// Take down which of the entries wait for the work of the Machine that has had their item.
pub(super) fn find_awaiting<'a>(
    conn: &Connection,
    queue: impl Iterator<Item = &'a mut QueuedStart>,
) -> Result<(), StoreError> {
    let now = Timestamp::now();
    let (now, before) = (rfc3339(now), rfc3339(now - SAVED_WITHIN));
    let mut stmt = conn.prepare_cached(WAITS_FOR_WORK)?;
    for queued in queue {
        let found = stmt.query_row(params![now, before, queued.id], |row| row.get(0));
        queued.awaits_work_from = found.optional()?;
    }
    Ok(())
}

/// The agent of an item starts on `machine`. If it has got its place in the queue because of a
/// hand-over, that is done, and the history says what it goes on with.
pub(super) fn goes_on_at(
    tx: &Transaction<'_>,
    item_id: i64,
    machine: &str,
) -> Result<(), StoreError> {
    let last = tx.query_row(
        "SELECT h.turn, d.machine, d.started_at IS NOT NULL AS is_started, d.reported_at,
                p.at AS saved_at, p.left_out
         FROM hand_over h JOIN queued_start q ON q.id = h.turn JOIN dispatch d ON d.id = h.dispatch
              LEFT JOIN saved_progress p
                ON p.item_id = h.item_id AND p.dispatch = h.dispatch AND p.state = 'saved'
         WHERE h.item_id = ?1 AND h.went_to IS NULL AND q.state = 'started'
           AND h.turn = (SELECT MAX(id) FROM queued_start WHERE item_id = ?1)",
        [item_id],
        |row| {
            let turn: i64 = row.get("turn")?;
            Ok((turn, row.get::<_, String>("machine")?, WorkGoesOn::of(row)?))
        },
    );
    let Some((turn, from, with)) = last.optional()? else {
        return Ok(());
    };
    let (work_at, left_out) = match with {
        WorkGoesOn::From { at, left_out } => (Some(at.to_string()), left_out),
        WorkGoesOn::Unsaved | WorkGoesOn::Unstarted => (None, false),
    };
    tx.execute(
        "UPDATE hand_over SET went_to = ?2, work_at = ?3, left_out = ?4 WHERE turn = ?1",
        params![turn, machine, work_at, left_out],
    )?;
    let note = with.note(&from, machine).to_string();
    tx.execute(
        "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, ?3, ?4)",
        params![item_id, now_rfc3339(), EventKind::HandedOver.as_str(), note],
    )?;
    Ok(())
}

/// The same for this computer.
pub(super) fn goes_on_here(tx: &Transaction<'_>, item_id: i64) -> Result<(), StoreError> {
    match hub_link(tx)? {
        Some(link) => goes_on_at(tx, item_id, &link.name),
        None => Ok(()),
    }
}

impl Handling<'_> {
    /// Record that the human has sent a Machine away, on this computer or on that one, and whether
    /// they want to `keep` there what is not finished. If it was away already, it stays so since
    /// then.
    ///
    /// Until the Machine is back, every step hands over what is not finished there, see
    /// [`Store::hand_over`].
    pub fn is_away(&self, machine_id: &str, keep: bool) -> Result<(), StoreError> {
        self.0.execute(
            "INSERT INTO away_machine (machine_id, since, keep) VALUES (?1, ?2, ?3)
             ON CONFLICT (machine_id) DO UPDATE SET keep = excluded.keep",
            params![machine_id, now_rfc3339(), keep],
        )?;
        Ok(())
    }

    /// Record that a Machine is back, whatever has kept it from getting new items. `false` if it
    /// was not away.
    pub fn is_back(&self, machine_id: &str) -> Result<bool, StoreError> {
        let was_away = "DELETE FROM away_machine WHERE machine_id = ?1";
        let was_away = self.0.execute(was_away, [machine_id])? > 0;
        self.0.execute(
            "UPDATE machine SET absent_since = NULL, absence_noticed_at = NULL, back_since = NULL
             WHERE id = ?1 AND absent_since IS NOT NULL",
            [machine_id],
        )?;
        Ok(was_away)
    }

    /// Return an item from Review whose Machine is away, and have another one do the Rework.
    ///
    /// All that was done is in the Completion Report, so nothing is waited for.
    pub fn hand_over_rework(
        &self,
        dispatch: &Dispatch,
        rework: NewRework<'_>,
        agent: &str,
    ) -> Result<HandedOver, StoreError> {
        let tx = &self.0;
        if open_dispatch(tx, dispatch.item_id)?.is_none_or(|open| open.id != dispatch.id) {
            return Err(StoreError::DispatchOver(dispatch.id.clone()));
        }
        return_in_tx(tx, &item_by_id(tx, dispatch.item_id)?, rework, true)?;
        let item = item_by_id(tx, dispatch.item_id)?;
        let hand_over = HandOver {
            machine_id: &dispatch.machine_id,
            why: NotThere::Away,
            only_chosen: false,
            staying: &[],
            agent,
        };
        hand_over_one(tx, &item, dispatch, hand_over, false)
    }
}

impl Store {
    /// Record that the human has sent a Machine away, and hand over what is not finished there,
    /// unless they want to `keep` that there, or the item is one of those that are `staying`
    /// anyway. If it was away already, it stays so since then.
    ///
    /// Whoever calls this has to call `live_connection::wake` afterwards.
    pub fn send_away(
        &mut self,
        machine_id: &str,
        keep: bool,
        staying: &[i64],
        agent: &str,
    ) -> Result<Vec<HandedOver>, StoreError> {
        self.in_one_transaction(|handling| {
            handling.is_away(machine_id, keep)?;
            if keep {
                return Ok(Vec::new());
            }
            let hand_over = HandOver {
                machine_id,
                why: NotThere::Away,
                only_chosen: false,
                staying,
                agent,
            };
            hand_over_in_tx(&handling.0, hand_over, false)
        })
    }

    /// See [`Handling::is_back`].
    pub fn is_back(&mut self, machine_id: &str) -> Result<bool, StoreError> {
        self.in_one_transaction(|handling| handling.is_back(machine_id))
    }

    /// Take the items from a Machine that are not finished there, and put them into the Start
    /// Queue of their boards. The queue chooses other Machines for them.
    ///
    /// One of which something has just come that has yet to take effect stays for now. The Machine
    /// may have sent that right before it was gone, and once the Dispatch is over, it has no
    /// effect any more. The next call takes the item.
    ///
    /// Whoever calls this has to call `live_connection::wake` afterwards.
    pub fn hand_over(&mut self, hand_over: HandOver<'_>) -> Result<Vec<HandedOver>, StoreError> {
        // Every step asks, and there is almost never anything.
        if to_hand_over(&self.conn, hand_over)?.is_empty() {
            return Ok(Vec::new());
        }
        let tx = self.write_tx()?;
        let handed_over = hand_over_in_tx(&tx, hand_over, true)?;
        tx.commit()?;
        Ok(handed_over)
    }

    /// The items that are not finished at the Machine, with their Dispatches: only those of one
    /// board, or that the Start Queue has chosen it for, if that is asked for.
    pub fn unfinished_at(
        &self,
        machine_id: &str,
        board_id: Option<i64>,
        only_chosen: bool,
    ) -> Result<Vec<(Item, Dispatch)>, StoreError> {
        unfinished(&self.conn, machine_id, board_id, only_chosen)
    }

    /// When the next item stops to wait for what its Machine has done last. `None` if none does.
    pub fn next_end_of_waiting(&self) -> Result<Option<Timestamp>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT MIN(h.waits_until) AS waits_until
             FROM hand_over h JOIN queued_start q ON q.id = h.turn
             WHERE q.state = 'queued' AND h.waits_until > ?1",
        )?;
        Ok(stmt.query_row([now_rfc3339()], |row| time(row, "waits_until"))?)
    }

    /// The items that were handed over without the human having heard what became of that, in the
    /// order in which it happened.
    pub fn untold_hand_overs(&self) -> Result<Vec<WentOn>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT h.turn, h.item_id, h.at, h.went_to, q.state = 'queued' AS is_queued,
                    i.board_id, i.key, b.slug, d.machine,
                    d.started_at IS NOT NULL AS is_started, d.reported_at,
                    CASE WHEN h.went_to IS NULL THEN p.at ELSE h.work_at END AS saved_at,
                    CASE WHEN h.went_to IS NULL THEN p.left_out ELSE h.left_out END AS left_out,
                    h.went_to IS NOT NULL AND EXISTS (
                      SELECT 1 FROM dispatch later
                      WHERE later.item_id = h.item_id AND later.seq > d.seq
                        AND later.outcome IN ('not_started', 'withdrawn')
                        AND NOT EXISTS (SELECT 1 FROM dispatch last
                                        WHERE last.item_id = h.item_id AND last.seq > later.seq)
                    ) AS is_not_started
             FROM hand_over h JOIN queued_start q ON q.id = h.turn
                  JOIN dispatch d ON d.id = h.dispatch
                  JOIN item i ON i.id = h.item_id JOIN board b ON b.id = i.board_id
                  LEFT JOIN saved_progress p
                    ON p.item_id = h.item_id AND p.dispatch = h.dispatch AND p.state = 'saved'
             WHERE h.told_at IS NULL ORDER BY h.turn",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(WentOn {
                turn: row.get("turn")?,
                item_id: row.get("item_id")?,
                board_id: row.get("board_id")?,
                board: row.get("slug")?,
                key: row.get("key")?,
                from: row.get("machine")?,
                at: time(row, "at")?.unwrap_or_default(),
                is_queued: row.get("is_queued")?,
                to: row.get("went_to")?,
                is_not_started: row.get("is_not_started")?,
                with: WorkGoesOn::of(row)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Get to be the only process that tells the human of these. `false` if another one was
    /// faster.
    pub fn claim_hand_overs(&mut self, those: &[WentOn]) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let mut claimed = 0;
        for went_on in those {
            claimed += tx.execute(
                "UPDATE hand_over SET told_at = ?2 WHERE turn = ?1 AND told_at IS NULL",
                params![went_on.turn, now_rfc3339()],
            )?;
        }
        if claimed < those.len() {
            return Ok(false);
        }
        tx.commit()?;
        Ok(true)
    }

    /// Record that the human could not be told of these after all.
    pub fn release_hand_overs(&mut self, those: &[WentOn]) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        for went_on in those {
            let release = "UPDATE hand_over SET told_at = NULL WHERE turn = ?1";
            tx.execute(release, [went_on.turn])?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::{Value, json};

    use crate::domain::dispatch::{NewDispatch, STOP, StartPayload};
    use crate::domain::{Board, Incoming, MachineRule, MachineRules, Status};
    use crate::store::sqlite::test_support::*;
    use crate::store::{NewAgentLink, NewQueuedStart, StartAt, connect_to_sample_hub};
    use crate::test_dispatch::{self, TestDispatch};

    const MINI: &str = "m_mini";

    /// The Main Machine `mac` with an item at `mini`, whose agent is at work.
    fn mac() -> (Store, Board, TestDispatch) {
        let mut store = store();
        let board = board(&mut store);
        let dispatch = dispatched_to_mini(&mut store, &board);
        let seen = format!("UPDATE machine SET last_seen_at = '{}'", now_rfc3339());
        set(&store, &seen);
        (store, board, dispatch)
    }

    /// One more item at `mini`.
    fn another(store: &mut Store, board: &Board) -> TestDispatch {
        let key = ready_item(store, board.id);
        test_dispatch::dispatched(&store.conn, &key, "mini")
    }

    fn item(store: &Store, board: &Board, key: &str) -> Item {
        let item = store.get_item(board.id, key).expect("look up");
        item.expect("the item")
    }

    fn queued(store: &Store, board: &Board, key: &str) -> QueuedStart {
        let queued = store.queued_start(&item(store, board, key));
        queued.expect("look up").expect("in the queue")
    }

    /// The items in the queue, in the order in which they are started.
    fn queue(store: &Store, board: &Board) -> Vec<String> {
        let queue = store.start_queue(board.id).expect("the queue");
        queue.into_iter().map(|(key, _)| key).collect()
    }

    fn set(store: &Store, sql: &str) {
        store.conn.execute_batch(sql).expect(sql);
    }

    fn away(store: &mut Store) -> Vec<String> {
        let handed_over = store.send_away(MINI, false, &[], "codex").expect("away");
        handed_over.into_iter().map(|it| it.item.key).collect()
    }

    fn offline(only_chosen: bool) -> HandOver<'static> {
        HandOver {
            machine_id: MINI,
            why: NotThere::Offline(SignedDuration::from_mins(25)),
            only_chosen,
            staying: &[],
            agent: "codex",
        }
    }

    /// The notes of the history that are about a hand-over.
    fn notes(store: &Store, item: &Item) -> Vec<String> {
        let events = store.events_for_item(item.id).expect("events").into_iter();
        let events = events.filter(|event| {
            [EventKind::TakenBack, EventKind::HandedOver].map(|kind| event.is(kind)) != [false; 2]
        });
        events.filter_map(|event| event.note).collect()
    }

    /// The messages to `mini`, with what the agent there is to be told.
    fn messages(store: &Store) -> Vec<(String, Value)> {
        let messages = store.outgoing_messages().expect("messages").into_iter();
        let messages = messages.filter(|message| message.to == MINI);
        let json = |payload: String| serde_json::from_str(&payload).expect("JSON");
        messages.map(|it| (it.kind, json(it.payload))).collect()
    }

    fn message(dispatch: &TestDispatch, kind: &str, payload: Value) -> Incoming {
        Incoming {
            id: format!("{kind} {} {payload}", dispatch.key),
            board: dispatch.board.clone(),
            from: MINI.to_string(),
            kind: kind.to_string(),
            sent_at: now_rfc3339(),
            payload,
            ..Incoming::default()
        }
    }

    /// `mini` says how far the work has come, and that is on the branch.
    fn progress(store: &mut Store, dispatch: &TestDispatch, last: bool) {
        let mut payload = dispatch.payload();
        let at = Timestamp::now().to_string();
        let news = json!({ "commit": "c1", "at": at, "last": last, "changes": null });
        payload
            .as_object_mut()
            .unwrap()
            .extend(news.as_object().unwrap().clone());
        let message = message(dispatch, PROGRESS, payload);
        store
            .take_in_messages(std::slice::from_ref(&message))
            .expect("take in");
        let progress = serde_json::from_value(message.payload.clone()).expect("a progress");
        let come =
            store.in_one_transaction(|handling| handling.progress_has_come(&message, &progress));
        assert!(come.expect("it has come"));
        for arrived in store.arrived_progress(None).expect("arrived") {
            assert!(store.progress_is_saved(&arrived.progress).expect("saved"));
        }
    }

    fn settle(store: &mut Store) {
        for (_, progress) in store.unsettled_progress().expect("unsettled") {
            let settled = store.progress_is_settled(&progress, true, None);
            assert!(settled.expect("settled"));
        }
    }

    /// Its turn has come in the Start Queue, which has chosen `machine`.
    fn dispatch_to(store: &mut Store, board: &Board, dispatch: &TestDispatch, machine: &str) {
        let queued = queued(store, board, &dispatch.key);
        let start: StartPayload = serde_json::from_value(dispatch.start()).expect("a start");
        let new = NewDispatch {
            board_id: board.id,
            machine,
            start: &start,
            file: None,
            replaces: None,
            turn: Some(queued.id),
        };
        let opened = "UPDATE queued_start SET opened_at = queued_at WHERE state = 'queued'";
        set(store, opened);
        let sent = store.in_one_transaction(|handling| handling.dispatch(new));
        sent.expect("dispatched");
    }

    /// Put an item into the queue, as the human does.
    fn queue_up(store: &mut Store, board: &Board, key: &str) {
        let start = NewQueuedStart {
            agent: "codex",
            agent_args: None,
            limit: None,
        };
        let rules = MachineRules::default();
        let keys = [key.to_string()];
        store
            .queue_starts_at(board.id, &keys, StartAt::Chosen, &rules, start)
            .expect("queued");
    }

    /// The rules of the board in these tests: only this computer, with `limit` places.
    fn rules_here(limit: u32) -> MachineRules {
        MachineRules {
            machines: vec![MachineRule {
                name: "mac".to_string(),
                rank: 1,
                limit: Some(limit),
                max_difficulty: None,
            }],
            ..MachineRules::default()
        }
    }

    /// Queue an item at this computer, as `item start --queue` does when the queue chooses no
    /// Machine, with `limit` items allowed In Progress here.
    fn queue_here(store: &mut Store, board: &Board, key: &str, limit: u32) {
        let rules = rules_here(limit);
        let request = NewQueuedStart {
            agent: "claude",
            agent_args: None,
            limit: Some(limit),
        };
        let keys = [key.to_string()];
        store
            .queue_starts_at(board.id, &keys, StartAt::Assigned, &rules, request)
            .expect("queued");
    }

    #[test]
    fn what_is_not_finished_at_a_machine_that_goes_away_is_first_in_the_queue() {
        for status in [Status::InProgress, Status::Blocked] {
            let (mut store, board, dispatch) = mac();
            let other = ready_item(&mut store, board.id);
            queue_up(&mut store, &board, &other);
            if status == Status::Blocked {
                let block = store.block_item(board.id, &dispatch.key, Some("no account"), None);
                block.expect("blocked");
            }
            set(&store, "UPDATE dispatch SET agent = 'claude'");

            assert_eq!(away(&mut store), std::slice::from_ref(&dispatch.key));
            let taken = item(&store, &board, &dispatch.key);
            assert_eq!(
                (taken.status, taken.machine.as_deref()),
                (Status::Ready, None)
            );
            assert_eq!(
                notes(&store, &taken),
                ["taken back from mini, which is away; it goes on elsewhere"]
            );
            assert_eq!(queue(&store, &board), [dispatch.key.clone(), other]);
            let queued = queued(&store, &board, &dispatch.key);
            // As it was, and not what new ones get.
            assert_eq!(queued.agent, "claude");
            assert!(queued.choice.is_some(), "the queue chooses its machine");
            assert_eq!(queued.awaits_work_from.as_deref(), Some("mini"));
            let messages = messages(&store);
            let [(kind, stop)] = &messages[..] else {
                panic!("{messages:?}");
            };
            assert_eq!((kind.as_str(), &stop["save"]), (STOP, &json!(true)));

            // Nothing is left to hand over.
            assert_eq!(away(&mut store), [""; 0]);
        }
    }

    /// S-1 was handed over from `mini` and waits for its last work. A newcomer queued at
    /// this computer with only one place free does not take that place from S-1.
    #[test]
    fn a_newcomer_does_not_take_the_place_kept_for_handed_over_work() {
        let (mut store, board, dispatch) = mac();
        away(&mut store);
        let s2 = ready_item(&mut store, board.id);
        queue_here(&mut store, &board, &s2, 1);

        let s1 = queued(&store, &board, &dispatch.key);
        assert!(s1.awaits_work(), "it waits for mini's last work");
        assert!(!s1.is_starting());
        let s2_queued = queued(&store, &board, &s2);
        assert!(
            !s2_queued.is_starting(),
            "the only place stays kept for S-1: {}",
            s2_queued.standing()
        );
        assert_eq!(queue(&store, &board), [dispatch.key.clone(), s2]);
    }

    /// S-1 keeps the only place while it waits for mini's last work. When that wait has timed
    /// out, the queue goes on as usual: S-1 starts with what was saved, and the others follow.
    #[test]
    fn the_place_kept_for_handed_over_work_is_released_once_the_wait_is_over() {
        let (mut store, board, dispatch) = mac();
        away(&mut store);
        let s2 = ready_item(&mut store, board.id);
        queue_here(&mut store, &board, &s2, 1);
        assert!(
            !queued(&store, &board, &s2).is_starting(),
            "the place is kept for S-1"
        );

        // No last work comes, and the time that it is waited for is over.
        let ago = rfc3339(Timestamp::now() - SignedDuration::from_secs(1));
        set(
            &store,
            &format!("UPDATE hand_over SET waits_until = '{ago}'"),
        );
        let s1 = queued(&store, &board, &dispatch.key);
        assert!(!s1.awaits_work());
        assert!(!s1.is_starting());

        // The queue goes on as usual: S-1, first in the queue, takes the only place with
        // what was saved, and S-2 still waits behind it.
        let rules = rules_here(1);
        assert!(store.claim_chosen(board.id, s1.id, &rules).expect("claim"));
        let s1 = queued(&store, &board, &dispatch.key);
        assert!(s1.is_starting());
        assert!(!queued(&store, &board, &s2).is_starting());

        // Once S-1 works, S-2 can start as usual.
        let agent = NewAgentLink {
            workspace_id: "w9",
            tab_id: None,
            pane_id: "w9:p1",
            agent_name: "scrum-s-1",
            kind: "claude",
            agent_session: None,
        };
        store
            .start_queued_item(board.id, &dispatch.key, agent, s1.id)
            .expect("started");
        store
            .move_item(board.id, &dispatch.key, Status::Review)
            .expect("review");
        let s2_entry = queued(&store, &board, &s2);
        assert!(!s2_entry.is_starting());
        assert!(
            store
                .claim_start(board.id, s2_entry.id, Some(1), 0)
                .expect("claim"),
            "other items start as usual"
        );
        assert!(queued(&store, &board, &s2).is_starting());
    }

    /// With room for two, the place that S-1 keeps leaves the other one free: S-2 starts at
    /// once, and S-1 as soon as its last work has come.
    #[test]
    fn two_items_start_when_there_is_room_for_both() {
        let (mut store, board, dispatch) = mac();
        away(&mut store);
        let s2 = ready_item(&mut store, board.id);
        queue_here(&mut store, &board, &s2, 2);
        let s1 = queued(&store, &board, &dispatch.key);
        assert!(s1.awaits_work() && !s1.is_starting());
        let s2_queued = queued(&store, &board, &s2);
        assert!(s2_queued.is_starting(), "the second place is free");

        // The last work comes, and S-1 starts in the place that was kept for it.
        progress(&mut store, &dispatch, true);
        settle(&mut store);
        let s1 = queued(&store, &board, &dispatch.key);
        assert!(!s1.awaits_work());
        assert!(
            store
                .claim_chosen(board.id, s1.id, &rules_here(2))
                .expect("claim")
        );
        assert!(queued(&store, &board, &dispatch.key).is_starting());
        assert!(queued(&store, &board, &s2).is_starting());
    }

    /// S-1 was handed over from `air`, and the queue chose `studio` for it, where it still
    /// waits for its last work. S-2, assigned to `studio`, is not its turn there yet.
    #[test]
    fn handed_over_work_keeps_its_place_at_another_machine_too() {
        let mut store = store();
        connect_to_sample_hub(&mut store);
        let board = board(&mut store);
        store.share_board(board.id, "b_1").expect("share");
        let joined = ["m_air", "m_mini", "m_studio"].map(str::to_string);
        store.keep_machines("b_1", &joined).expect("joined");
        let now = now_rfc3339();
        let online =
            format!("UPDATE machine SET online = 1, last_seen_at = '{now}' WHERE name = 'studio'");
        set(&store, &online);
        let s1 = ready_item(&mut store, board.id);
        test_dispatch::dispatched(&store.conn, &s1, "air");
        let taken = store
            .send_away("m_air", false, &[], "claude")
            .expect("away");
        assert_eq!(taken.len(), 1);

        let rules = MachineRules {
            machines: vec![
                MachineRule {
                    name: "studio".to_string(),
                    rank: 1,
                    limit: Some(1),
                    max_difficulty: None,
                },
                MachineRule {
                    name: "mini".to_string(),
                    rank: 2,
                    limit: Some(1),
                    max_difficulty: None,
                },
            ],
            ..MachineRules::default()
        };
        let chosen = store.chosen_queue(board.id, &rules).expect("chosen");
        let handed = chosen
            .iter()
            .find(|(key, _)| *key == s1)
            .expect("S-1 is queued")
            .1
            .clone();
        assert!(handed.awaits_work());
        assert_eq!(
            handed
                .choice
                .as_ref()
                .and_then(|choice| choice.now.as_deref()),
            Some("studio"),
            "the queue chose studio for S-1"
        );

        let s2 = ready_item(&mut store, board.id);
        let one = [s2.clone()];
        store
            .assign_items(board.id, &one, Some("studio"))
            .expect("assign");
        let request = NewQueuedStart {
            agent: "claude",
            agent_args: None,
            limit: Some(1),
        };
        store
            .queue_starts_at(board.id, &one, StartAt::Assigned, &rules, request)
            .expect("queue");
        let s2_entry = queued(&store, &board, &s2);
        assert!(
            !store
                .is_turn_to_dispatch(board.id, s2_entry.id, Some(1), &rules)
                .expect("look up"),
            "S-1 keeps the place at studio until its wait is over"
        );

        // The time limit is up, and no last work came: the place is free for S-2.
        let ago = rfc3339(Timestamp::now() - SignedDuration::from_secs(1));
        set(
            &store,
            &format!("UPDATE hand_over SET waits_until = '{ago}'"),
        );
        assert!(
            store
                .is_turn_to_dispatch(board.id, s2_entry.id, Some(1), &rules)
                .expect("look up"),
            "S-1 no longer keeps the place forever"
        );
    }

    #[test]
    fn it_waits_for_the_last_work_for_two_minutes_at_most() {
        let waits = |store: &Store, board: &Board, key: &str| {
            let queued = queued(store, board, key);
            queued.awaits_work()
        };
        // It comes. Only the last one ends it, and only once it is on the branch.
        let (mut store, board, dispatch) = mac();
        progress(&mut store, &dispatch, false);
        away(&mut store);
        assert!(waits(&store, &board, &dispatch.key));
        assert!(store.next_end_of_waiting().expect("until").is_some());
        settle(&mut store);
        assert!(waits(&store, &board, &dispatch.key));
        progress(&mut store, &dispatch, true);
        assert!(
            waits(&store, &board, &dispatch.key),
            "it is not on the branch yet"
        );
        settle(&mut store);
        assert!(!waits(&store, &board, &dispatch.key));

        // It does not come.
        let (mut store, board, dispatch) = mac();
        away(&mut store);
        let ago = |seconds: i64| rfc3339(Timestamp::now() - SignedDuration::from_secs(seconds));
        set(
            &store,
            &format!("UPDATE hand_over SET waits_until = '{}'", ago(1)),
        );
        assert!(!waits(&store, &board, &dispatch.key));
        assert_eq!(store.next_end_of_waiting().expect("until"), None);
        // It comes at the last moment, and gets on the branch, but does not hold it up for ever.
        progress(&mut store, &dispatch, true);
        assert!(waits(&store, &board, &dispatch.key));
        set(
            &store,
            &format!("UPDATE hand_over SET waits_until = '{}'", ago(61)),
        );
        assert!(!waits(&store, &board, &dispatch.key));

        // Nobody is there to send it.
        let (mut store, board, dispatch) = mac();
        set(&store, "UPDATE machine SET online = 0 WHERE name = 'mini'");
        away(&mut store);
        assert!(!waits(&store, &board, &dispatch.key));
        // Its agent has not started, so there is nothing to wait for.
        let (mut store, board, dispatch) = mac();
        set(
            &store,
            "UPDATE dispatch SET started_at = NULL; UPDATE item SET status = 'ready'",
        );
        assert_eq!(away(&mut store), std::slice::from_ref(&dispatch.key));
        assert!(!waits(&store, &board, &dispatch.key));
    }

    /// Its message that it leaves came together with the newest state of its work.
    #[test]
    fn what_has_come_and_is_not_taken_in_yet_is_not_lost() {
        let (mut store, board, dispatch) = mac();
        let other = another(&mut store, &board);
        let is_away = store.in_one_transaction(|handling| handling.is_away(MINI, false));
        is_away.expect("away");
        let mut payload = dispatch.payload();
        payload["commit"] = json!("c1");
        let news = message(&dispatch, PROGRESS, payload);
        store.take_in_messages(&[news]).expect("take in");
        let away = HandOver {
            why: NotThere::Away,
            ..offline(false)
        };
        let hand_over = |store: &mut Store| -> Vec<String> {
            let handed_over = store.hand_over(away).expect("hand over");
            handed_over.into_iter().map(|it| it.item.key).collect()
        };
        assert_eq!(hand_over(&mut store), std::slice::from_ref(&other.key));
        assert_eq!(hand_over(&mut store), [""; 0]);
        // Something is wrong with it, so it never is.
        set(
            &store,
            "UPDATE incoming_message SET note = 'the file is gone'",
        );
        assert_eq!(hand_over(&mut store), [dispatch.key]);
    }

    #[test]
    fn with_keep_and_in_review_an_item_stays_where_it_is() {
        let (mut store, board, dispatch) = mac();
        let kept = store.send_away(MINI, true, &[], "codex").expect("away");
        assert!(kept.is_empty());
        let there = |store: &Store, dispatch: &TestDispatch| {
            let item = item(store, &board, &dispatch.key);
            assert_eq!(item.machine.as_deref(), Some("mini"));
            assert!(store.open_dispatch(item.id).expect("look up").is_some());
            item.status
        };
        assert_eq!(there(&store, &dispatch), Status::InProgress);
        let keeps = |store: &Store| {
            let link = store.hub().expect("the hub").expect("connected");
            let away = link.away("mini").expect("away");
            (away.since, away.keep)
        };
        let (since, keep) = keeps(&store);
        assert!(keep);

        // The human has thought again. One has reported, and the report of another one has come.
        let reported = another(&mut store, &board);
        set(
            &store,
            &format!(
                "UPDATE item SET status = 'review' WHERE key = '{}'",
                reported.key
            ),
        );
        let arriving = another(&mut store, &board);
        let report = message(&arriving, REPORT, arriving.payload());
        store.take_in_messages(&[report]).expect("take in");
        assert_eq!(away(&mut store), [dispatch.key]);
        assert_eq!(keeps(&store), (since, false));
        assert_eq!(there(&store, &reported), Status::Review);
        assert_eq!(there(&store, &arriving), Status::InProgress);

        assert!(store.is_back(MINI).expect("back"));
        assert!(!store.is_back(MINI).expect("back"));
        let link = store.hub().expect("the hub").expect("connected");
        assert_eq!(link.away("mini"), None);
    }

    #[test]
    fn what_the_human_has_given_to_a_machine_only_goes_with_their_word() {
        let (mut store, board, given) = mac();
        let chosen = another(&mut store, &board);
        let chosen_one = format!(
            "UPDATE dispatch SET is_chosen = 1 WHERE id = '{}'",
            chosen.id
        );
        set(&store, &chosen_one);
        let keys = |handed_over: Vec<HandedOver>| -> Vec<String> {
            handed_over.into_iter().map(|it| it.item.key).collect()
        };
        assert_eq!(
            store.unfinished_at(MINI, None, true).expect("there").len(),
            1
        );
        assert_eq!(
            store.unfinished_at(MINI, None, false).expect("there").len(),
            2
        );
        let taken = store.hand_over(offline(true)).expect("hand over");
        assert_eq!(keys(taken), std::slice::from_ref(&chosen.key));
        assert_eq!(
            notes(&store, &item(&store, &board, &chosen.key)),
            ["taken back from mini, which has been offline for 25m; it goes on elsewhere"]
        );
        assert_eq!(
            item(&store, &board, &given.key).machine.as_deref(),
            Some("mini")
        );

        // Nobody else could go on with it.
        let staying = HandOver {
            staying: &[item(&store, &board, &given.key).id],
            ..offline(false)
        };
        assert!(store.hand_over(staying).expect("hand over").is_empty());
        assert_eq!(
            keys(store.hand_over(offline(false)).expect("hand over")),
            [given.key]
        );
    }

    #[test]
    fn the_history_and_the_human_hear_what_an_item_goes_on_with() {
        let left_out = "UPDATE saved_progress SET left_out = 1";
        let since = |store: &Store| {
            let at: String = store
                .conn
                .query_row("SELECT at FROM saved_progress", [], |row| row.get(0))
                .expect("a progress");
            local(at.parse().expect("a time"))
        };
        for (saves, sql, note) in [
            (true, "", "from mini to mac, with the work as of {}"),
            (
                true,
                left_out,
                "from mini to mac, with what was committed by {}; what was not committed was too \
                 large to send and is only on mini",
            ),
            (
                false,
                "",
                "from mini to mac; nothing of what was done on mini is saved, so that is begun anew",
            ),
            (
                false,
                "UPDATE dispatch SET started_at = NULL",
                "from mini to mac; no agent had started on mini",
            ),
        ] {
            let (mut store, board, dispatch) = mac();
            set(
                &store,
                "INSERT INTO machine (id, name, online) VALUES ('m_air', 'air', 1)",
            );
            if saves {
                progress(&mut store, &dispatch, false);
            }
            set(&store, sql);
            away(&mut store);
            let told = store.untold_hand_overs().expect("hand-overs");
            let [waits] = &told[..] else {
                panic!("{told:?}");
            };
            assert_eq!(
                (waits.from.as_str(), waits.is_queued, &waits.to),
                ("mini", true, &None)
            );
            let with = waits.with;
            let note = note.replace("mac", "air");
            let note = if saves {
                note.replace("{}", &since(&store))
            } else {
                note
            };

            dispatch_to(&mut store, &board, &dispatch, "air");
            let taken = item(&store, &board, &dispatch.key);
            assert_eq!(notes(&store, &taken).last(), Some(&note));
            let told = store.untold_hand_overs().expect("hand-overs");
            let [gone] = &told[..] else {
                panic!("{told:?}");
            };
            assert_eq!(
                (gone.to.as_deref(), gone.is_queued, gone.with),
                (Some("air"), false, with)
            );
            assert!(!gone.is_not_started);
            set(
                &store,
                "UPDATE dispatch SET ended_at = '', outcome = 'not_started', reason = '' WHERE machine = 'air'",
            );
            assert!(store.untold_hand_overs().expect("hand-overs")[0].is_not_started);

            // Two processes notice it at the same time.
            assert!(store.claim_hand_overs(&told).expect("claim"));
            assert!(!store.claim_hand_overs(&told).expect("claim"));
            assert!(store.untold_hand_overs().expect("hand-overs").is_empty());
            store.release_hand_overs(&told).expect("release");
            assert_eq!(store.untold_hand_overs().expect("hand-overs").len(), 1);
        }
    }

    #[test]
    fn an_item_that_is_started_otherwise_is_no_hand_over() {
        let (mut store, board, dispatch) = mac();
        set(
            &store,
            "INSERT INTO machine (id, name, online) VALUES ('m_air', 'air', 1)",
        );
        away(&mut store);
        // The human takes it out of the queue, and later puts it in themselves.
        let id = queued(&store, &board, &dispatch.key).id;
        assert!(store.unqueue_start(id, None).expect("out of the queue"));
        queue_up(&mut store, &board, &dispatch.key);
        dispatch_to(&mut store, &board, &dispatch, "air");
        let item = item(&store, &board, &dispatch.key);
        assert_eq!(notes(&store, &item).len(), 1, "only that it was taken back");
        let told = store.untold_hand_overs().expect("hand-overs");
        assert_eq!((told[0].is_queued, &told[0].to), (false, &None));
    }
}
