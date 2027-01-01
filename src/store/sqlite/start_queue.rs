//! The Start Queue of a board: the rows of `queued_start` that are `queued`, in the order
//! of their ids. Those that were [handed over](super::hand_over) go before the others. What only
//! concerns items for other Machines is in [`dispatch_queue`](super::dispatch_queue).

use std::collections::HashMap;

use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde::de::DeserializeOwned;

use super::agents::this_server;
use super::dispatches::guard_not_dispatched;
use super::error::StoreError;
use super::hand_over::find_awaiting;
use super::hub::hub_link;
use super::items::query_item;
use super::machine_choice::{chosen_queue, claim_chosen};
use super::machines::{AT_WORK_ROWS, assign_in_tx, at_work_by_machine};
use super::received::is_not_started;
use super::{Store, UnusedTab, clean_text, now_rfc3339};
use crate::domain::machine_choice::{Lack, count_ahead};
use crate::domain::{
    Destination, Difficulty, Item, MachineRules, Message, Presence, QueueChoice, QueuedStart,
    StartState, Status, event_note,
};

/// How many items are at work on this computer: In Progress here, and those whose agent the
/// Start Queue is starting. Items of other Machines, see [`Store::is_this_machine`], take up
/// no room here.
pub(super) fn at_work_here(conn: &Connection, board_id: i64) -> Result<u32, StoreError> {
    let work = at_work_by_machine(conn, board_id)?;
    Ok(work.get(&None).copied().unwrap_or_default().count())
}

/// SQL: how many items are at work on this computer, for the board `?1`.
fn at_work_here_query() -> String {
    format!(
        "COALESCE((SELECT in_progress + on_their_way FROM ({AT_WORK_ROWS}) \
          WHERE machine IS NULL), 0)"
    )
}

/// The list that a `column` has as JSON.
fn from_json<T: DeserializeOwned>(
    row: &Row<'_>,
    column: &str,
    json: &str,
) -> rusqlite::Result<Vec<T>> {
    serde_json::from_str(json).map_err(|error| {
        let index = row.as_ref().column_index(column).unwrap_or_default();
        let kind = rusqlite::types::Type::Text;
        rusqlite::Error::FromSqlConversionFailure(index, kind, Box::new(error))
    })
}

/// `max_difficulty_here` is that of the [`MachineRules`]. With `shown`, this is a copy, which
/// goes by the choice that its Main Machine has written down when it made the copy.
fn map_queued(
    row: &Row<'_>,
    max_difficulty_here: Option<Difficulty>,
    shown: bool,
) -> rusqlite::Result<(String, QueuedStart)> {
    let agent_args: Option<String> = row.get("agent_args")?;
    let state: String = row.get("state")?;
    let machine: Option<String> = row.get("elsewhere")?;
    let difficulty: Option<String> = row.get("difficulty")?;
    let difficulty: Option<Difficulty> = difficulty.and_then(|value| value.parse().ok());
    let difficulty = difficulty.unwrap_or_default();
    let is_too_hard = row.get("is_for_here")? && !difficulty.is_within(max_difficulty_here);
    let choice = if shown {
        match row.get::<_, Option<i64>>("shown_choice")? {
            Some(has) => {
                let now: Option<String> = row.get("shown_now")?;
                let waits_for: Option<String> = row.get("shown_waits_for")?;
                (has != 0).then(|| QueueChoice {
                    now,
                    waits_for: waits_for.as_deref().and_then(Lack::parse),
                    difficulty,
                })
            }
            None => (is_too_hard || row.get("is_chosen")?).then(|| QueueChoice {
                difficulty,
                ..QueueChoice::default()
            }),
        }
    } else {
        (is_too_hard || row.get("is_chosen")?).then(|| QueueChoice {
            difficulty,
            ..QueueChoice::default()
        })
    };
    let queued = QueuedStart {
        id: row.get("id")?,
        item_id: row.get("item_id")?,
        state: StartState::parse(&state).ok_or_else(|| {
            let index = row.as_ref().column_index("state").unwrap_or_default();
            rusqlite::Error::InvalidColumnType(index, state, rusqlite::types::Type::Text)
        })?,
        agent: row.get("agent_kind")?,
        agent_args: agent_args
            .map(|args| from_json(row, "agent_args", &args))
            .transpose()?,
        herdr_socket: row.get("herdr_socket")?,
        queued_at: row.get("queued_at")?,
        starting_since: row.get("opened_at")?,
        due_at: row.get("due_at")?,
        waits_for: from_json(row, "waits_for", &row.get::<_, String>("waits_for")?)?,
        waits_for_merge: from_json(row, "unmerged", &row.get::<_, String>("unmerged")?)?,
        ahead: 0,
        destination: machine.map(|machine| Destination {
            machine,
            waits_until_online: true,
            is_away: false,
        }),
        choice,
        awaits_work_from: None,
    };
    Ok((row.get("key")?, queued))
}

/// SQL: entries of the queue with the keys of their items and of what those depend on, the
/// other Machine that they are for, and whether the queue is to choose one. That is over as soon
/// as a human has assigned the item. `is_for_here` are those without a Machine whose agent nobody is
/// starting yet: they start on this computer, unless the queue is to choose. `unmerged` is what
/// [`Store::record_unmerged`] has taken down about those that are Done, also once they are archived.
const ENTRIES: &str = "SELECT i.key, i.difficulty, q.*,
                              CASE WHEN i.machine IS NOT (SELECT name FROM hub)
                                   THEN i.machine END AS elsewhere,
                              q.anywhere AND i.machine IS NULL
                                AND q.state = 'queued' AS is_chosen,
                              i.machine IS NULL AND q.state = 'queued'
                                AND q.opened_at IS NULL AS is_for_here,
                              (SELECT json_group_array(b.key ORDER BY b.id)
                               FROM item_dependency d JOIN item b ON b.id = d.blocker_id
                               WHERE d.blocked_id = i.id AND b.board_id = i.board_id
                                 AND b.status NOT IN ('done', 'cancelled')
                                 AND b.archived_at IS NULL) AS waits_for,
                              (SELECT json_group_array(
                                        json_object('item', b.key, 'branch', d.unmerged_branch,
                                                    'base_branch', d.unmerged_base) ORDER BY b.id)
                               FROM item_dependency d JOIN item b ON b.id = d.blocker_id
                               WHERE d.blocked_id = i.id AND b.board_id = i.board_id
                                 AND b.status = 'done'
                                 AND d.unmerged_branch IS NOT NULL) AS unmerged
                       FROM queued_start q JOIN item i ON i.id = q.item_id";

/// See [`Store::start_queue`].
pub(super) fn start_queue(
    conn: &Connection,
    board_id: i64,
    shown: bool,
) -> Result<Vec<(String, QueuedStart)>, StoreError> {
    start_queue_within(conn, board_id, None, shown)
}

/// See [`Store::start_queue_within`].
pub(super) fn start_queue_within(
    conn: &Connection,
    board_id: i64,
    max_difficulty_here: Option<Difficulty>,
    shown: bool,
) -> Result<Vec<(String, QueuedStart)>, StoreError> {
    let mut stmt = conn.prepare_cached(&format!(
        "{ENTRIES} WHERE i.board_id = ?1 AND q.state = 'queued' ORDER BY q.is_first DESC, q.id"
    ))?;
    let rows = stmt.query_map([board_id], |row| {
        map_queued(row, max_difficulty_here, shown)
    })?;
    let mut queue = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    find_absent(conn, queue.iter_mut().map(|(_, queued)| queued))?;
    find_awaiting(conn, queue.iter_mut().map(|(_, queued)| queued))?;
    count_ahead(&mut queue, None);
    Ok(queue)
}

/// Take down which of the entries are for a Machine that is Online now, or away.
fn find_absent<'a>(
    conn: &Connection,
    queue: impl Iterator<Item = &'a mut QueuedStart>,
) -> Result<(), StoreError> {
    let mut there = queue
        .filter_map(|queued| queued.destination.as_mut())
        .peekable();
    if there.peek().is_none() {
        return Ok(());
    }
    let (link, now) = (hub_link(conn)?, Timestamp::now());
    for destination in there {
        let presence = link
            .as_ref()
            .map(|link| link.presence(&destination.machine, now));
        destination.waits_until_online = presence != Some(Presence::Online);
        destination.is_away = link
            .as_ref()
            .is_some_and(|link| link.away(&destination.machine).is_some());
    }
    Ok(())
}

pub(super) fn queued_start(
    conn: &Connection,
    item: &Item,
    shown: bool,
) -> Result<Option<QueuedStart>, StoreError> {
    let queue = start_queue(conn, item.board_id, shown)?;
    let mut queue = queue.into_iter().map(|(_, queued)| queued);
    Ok(queue.find(|queued| queued.item_id == item.id))
}

/// Take an item out of the queue that has left Ready or was archived. The history has an
/// entry of its own for that.
pub(super) fn leave_start_queue(tx: &Transaction<'_>, item_id: i64) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE queued_start SET state = 'cancelled', ended_at = ?1
         WHERE item_id = ?2 AND state = 'queued'",
        params![now_rfc3339(), item_id],
    )?;
    Ok(())
}

/// Leave the items to the human that wait in the queue for `blocker`, which will not be
/// Done. `why` is one of the templates of [`QueuedStart`].
pub(super) fn fail_dependents(
    tx: &Transaction<'_>,
    blocker: &Item,
    why: &'static str,
) -> Result<(), StoreError> {
    if matches!(blocker.status, Status::Done | Status::Cancelled) || blocker.archived_at.is_some() {
        // Nobody waits for it.
        return Ok(());
    }
    let ids = tx
        .prepare(
            "SELECT q.id FROM queued_start q
             JOIN item_dependency d ON d.blocked_id = q.item_id
             WHERE d.blocker_id = ?1 AND q.state = 'queued'
             ORDER BY q.id",
        )?
        .query_map([blocker.id], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    let note = Message::new(why, [blocker.key.clone()]).to_string();
    for id in ids {
        fail(tx, id, &note)?;
    }
    Ok(())
}

/// Put an item at the end of the queue that was dispatched to this computer. Its Main Machine
/// has seen to it that nothing stands in the way, so it does not wait for room here.
pub(super) fn queue_received(
    tx: &Transaction<'_>,
    item_id: i64,
    agent: &str,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO queued_start (item_id, agent_kind, herdr_socket, queued_at)
         VALUES (?1, ?2, ?3, ?4)",
        params![item_id, agent, this_server(), now_rfc3339()],
    )?;
    Ok(())
}

/// End an entry of the queue because of what the `note` says. `false` if it is over. If the
/// item was dispatched to this computer, its Main Machine hears of it.
pub(super) fn fail(tx: &Transaction<'_>, id: i64, note: &str) -> Result<bool, StoreError> {
    let now = now_rfc3339();
    let failed = tx.execute(
        "UPDATE queued_start SET state = 'failed', ended_at = ?1
         WHERE id = ?2 AND state = 'queued'",
        params![now, id],
    )?;
    if failed == 1 {
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             SELECT item_id, ?1, 'queued_start_failed', 'ready', 'ready', ?2
             FROM queued_start WHERE id = ?3",
            params![now, clean_text(Some(note)), id],
        )?;
        let item = "SELECT item_id FROM queued_start WHERE id = ?1";
        let item = tx.query_row(item, [id], |row| row.get(0))?;
        is_not_started(tx, item, note)?;
    }
    Ok(failed == 1)
}

/// The agent of an item is at work. `turn` is the entry of the queue that it was started
/// for; without one, a human has started it by hand.
pub(super) fn end_queued_start(
    tx: &Transaction<'_>,
    item: &Item,
    turn: Option<i64>,
) -> Result<(), StoreError> {
    let queued = queued_start(tx, item, false)?;
    match (turn, queued) {
        (Some(turn), Some(queued)) if queued.id == turn => {}
        (Some(_), _) => return Err(StoreError::LeftStartQueue(item.key.clone())),
        (None, Some(queued)) if queued.is_starting() => {
            return Err(StoreError::BeingStarted(item.key.clone()));
        }
        (None, _) => {}
    }
    tx.execute(
        "UPDATE queued_start SET state = 'started', ended_at = ?1
         WHERE item_id = ?2 AND state = 'queued'",
        params![now_rfc3339(), item.id],
    )?;
    Ok(())
}

/// The agent that a human wants for the items they queue.
#[derive(Debug, Clone, Copy)]
pub struct NewQueuedStart<'a> {
    pub agent: &'a str,
    /// `None` for those in the settings.
    pub agent_args: Option<&'a [String]>,
    /// How many items may be In Progress on this computer; `None` for any number.
    pub limit: Option<u32>,
}

/// Where the agents of the items are to start that a human puts into the Start Queue.
#[derive(Debug, Clone, Copy)]
pub enum StartAt<'a> {
    /// Each at the Machine that it is assigned to, and the others on this computer. The queue
    /// chooses for those that are [too hard for it](MachineRules::max_difficulty_here).
    Assigned,
    /// The same, but the queue chooses a Machine for all of the others.
    AssignedOrChosen,
    /// All at this Machine, which they are assigned to first. It may be this computer.
    Machine(&'a str),
    /// All at those that the queue chooses. None stays assigned to one.
    Chosen,
}

/// What becomes of items of which some may be in the Start Queue already.
#[derive(Debug, Clone)]
pub struct NewStarts {
    /// Those that were not, as [`Store::queue_starts_at`] returns them.
    pub queued: Vec<(Item, QueuedStart)>,
    /// Those that were, with their keys and in the order of the queue. They stay as they
    /// are, and whoever started them goes on with that.
    pub kept: Vec<(String, QueuedStart)>,
}

/// See [`Store::queue_new_starts`].
fn queue_new_in_tx(
    tx: &Transaction<'_>,
    board_id: i64,
    keys: &[String],
    at: StartAt<'_>,
    rules: &MachineRules,
    request: NewQueuedStart<'_>,
) -> Result<NewStarts, StoreError> {
    let mut kept = chosen_queue(tx, board_id, rules, false)?;
    kept.retain(|(key, _)| keys.contains(key));
    let is_new = |key: &&String| !kept.iter().any(|(queued, _)| queued == *key);
    let new: Vec<String> = keys.iter().filter(is_new).cloned().collect();
    let queued = queue_in_tx(tx, board_id, &new, at, rules, request)?;
    Ok(NewStarts { queued, kept })
}

/// See [`Store::queue_starts_at`].
fn queue_in_tx(
    tx: &Transaction<'_>,
    board_id: i64,
    keys: &[String],
    at: StartAt<'_>,
    rules: &MachineRules,
    request: NewQueuedStart<'_>,
) -> Result<Vec<(Item, QueuedStart)>, StoreError> {
    let now = now_rfc3339();
    let args = request.agent_args.map(serde_json::to_string).transpose()?;
    let mut items: Vec<Item> = Vec::with_capacity(keys.len());
    for key in keys {
        if items.iter().any(|item| item.key == *key) {
            continue;
        }
        let mut item = query_item(tx, board_id, key)?
            .filter(|item| item.archived_at.is_none())
            .ok_or_else(|| StoreError::ItemNotFound(key.clone()))?;
        if item.status != Status::Ready {
            return Err(StoreError::ItemNotReady(item.column()));
        }
        guard_not_queued(tx, &item)?;
        guard_not_dispatched(tx, &item)?;
        let assigned = match at {
            StartAt::Assigned | StartAt::AssignedOrChosen => None,
            StartAt::Machine(name) => Some(Some(name)),
            StartAt::Chosen => Some(None),
        };
        if let Some(machine) = assigned {
            assign_in_tx(tx, &item, machine, &now)?;
            item.machine = machine.map(str::to_string);
        }
        let is_chosen = matches!(at, StartAt::AssignedOrChosen | StartAt::Chosen);
        tx.execute(
            "INSERT INTO queued_start
               (item_id, agent_kind, agent_args, herdr_socket, queued_at, anywhere)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                item.id,
                request.agent,
                args,
                this_server(),
                now,
                is_chosen && item.machine.is_none(),
            ],
        )?;
        items.push(item);
    }

    let here = hub_link(tx)?.map(|link| link.name);
    let mut at_work = at_work_here(tx, board_id)?;
    for (_, queued) in chosen_queue(tx, board_id, rules, false)? {
        // Those for other Machines need no room here, and leave the queue when they are
        // dispatched. One that waits for its last work keeps its place here meanwhile, but
        // it is not started yet.
        let has_room = request.limit.is_none_or(|limit| at_work < limit);
        let holds_place = queued.holds_place_here(here.as_deref());
        let is_turn = has_room && holds_place && !queued.awaits_work();
        at_work += u32::from(has_room && holds_place);
        if !items.iter().any(|item| item.id == queued.item_id) {
            continue;
        }
        if is_turn {
            match here.as_deref().filter(|_| queued.choice.is_some()) {
                Some(here) => claim_chosen(tx, queued.id, here, &now)?,
                None => {
                    let claim = "UPDATE queued_start SET opened_at = ?1 WHERE id = ?2";
                    tx.execute(claim, params![now, queued.id])?;
                }
            }
            continue;
        }
        let waits_for_others = queued.dependencies_note();
        let note = waits_for_others.unwrap_or_else(|| match queued.machine() {
            Some(machine) if queued.waits_until_online() => {
                Message::new(event_note::WAITS_FOR_MACHINE, [machine.to_string()])
            }
            _ if queued.choice.is_some() => Message::new(event_note::QUEUED_FOR_ANY, []),
            // It may be dispatched in the next moment.
            Some(machine) => Message::new(event_note::QUEUED_FOR, [machine.to_string()]),
            None => Message::new(event_note::WAITS_FOR_ROOM, []),
        });
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, 'start_queued', 'ready', 'ready', ?3)",
            params![queued.item_id, now, note.to_string()],
        )?;
    }

    let queue = chosen_queue(tx, board_id, rules, false)?.into_iter();
    let mut queue: HashMap<i64, QueuedStart> =
        queue.map(|(_, queued)| (queued.item_id, queued)).collect();
    let queued = items.into_iter().filter_map(|item| {
        let entry = queue.remove(&item.id)?;
        Some((item, entry))
    });
    Ok(queued.collect())
}

impl Store {
    /// Put Ready items at the end of the Start Queue, all of them or none.
    ///
    /// Those whose turn it is at once [are starting](QueuedStart::is_starting) when this
    /// returns, and the caller has to start their agents. Two callers at the same moment
    /// cannot both get the last place in In Progress. Those that have been in the queue
    /// longer come first, even if nobody has noticed yet that it is their turn.
    ///
    /// Those with a [`Destination`] never are, nor those that the queue chooses another Machine
    /// for by the `rules`. The caller has to see to it that they are dispatched.
    pub fn queue_starts_at(
        &mut self,
        board_id: i64,
        keys: &[String],
        at: StartAt<'_>,
        rules: &MachineRules,
        request: NewQueuedStart<'_>,
    ) -> Result<Vec<(Item, QueuedStart)>, StoreError> {
        let tx = self.write_tx()?;
        let queued = queue_in_tx(&tx, board_id, keys, at, rules, request)?;
        tx.commit()?;
        Ok(queued)
    }

    /// What [`Self::queue_starts_at`] would return at the moment. Nothing is changed.
    pub fn preview_starts_at(
        &mut self,
        board_id: i64,
        keys: &[String],
        at: StartAt<'_>,
        rules: &MachineRules,
        request: NewQueuedStart<'_>,
    ) -> Result<Vec<(Item, QueuedStart)>, StoreError> {
        let tx = self.write_tx()?;
        let queued = queue_in_tx(&tx, board_id, keys, at, rules, request)?;
        tx.rollback()?;
        Ok(queued)
    }

    /// Like [`Self::queue_starts_at`], but the items that are in the queue already do not stand
    /// in the way of the others.
    pub fn queue_new_starts(
        &mut self,
        board_id: i64,
        keys: &[String],
        at: StartAt<'_>,
        rules: &MachineRules,
        request: NewQueuedStart<'_>,
    ) -> Result<NewStarts, StoreError> {
        let tx = self.write_tx()?;
        let starts = queue_new_in_tx(&tx, board_id, keys, at, rules, request)?;
        tx.commit()?;
        Ok(starts)
    }

    /// What [`Self::queue_new_starts`] would return at the moment. Nothing is changed.
    pub fn preview_new_starts(
        &mut self,
        board_id: i64,
        keys: &[String],
        at: StartAt<'_>,
        rules: &MachineRules,
        request: NewQueuedStart<'_>,
    ) -> Result<NewStarts, StoreError> {
        let tx = self.write_tx()?;
        let starts = queue_new_in_tx(&tx, board_id, keys, at, rules, request)?;
        tx.rollback()?;
        Ok(starts)
    }

    /// The items of a board that wait to be started, or whose agent is being started, in
    /// the order in which they were queued, with their keys.
    pub fn start_queue(&self, board_id: i64) -> Result<Vec<(String, QueuedStart)>, StoreError> {
        start_queue(&self.conn, board_id, self.is_copy)
    }

    /// The same, in which the queue also chooses for the items without a Machine that are harder
    /// than `max_difficulty_here`. Which Machine that is now, [`Self::chosen_queue`] says.
    pub fn start_queue_within(
        &self,
        board_id: i64,
        max_difficulty_here: Option<Difficulty>,
    ) -> Result<Vec<(String, QueuedStart)>, StoreError> {
        start_queue_within(&self.conn, board_id, max_difficulty_here, self.is_copy)
    }

    /// The place of an item in the Start Queue, also while its agent is being started.
    pub fn queued_start(&self, item: &Item) -> Result<Option<QueuedStart>, StoreError> {
        queued_start(&self.conn, item, self.is_copy)
    }

    /// The entry `id` as it is now, also once the item has left the queue. The `rules` are for
    /// one that the queue chooses a Machine for.
    pub fn queued_start_by_id(
        &self,
        id: i64,
        rules: &MachineRules,
    ) -> Result<Option<QueuedStart>, StoreError> {
        let query = format!("{ENTRIES} WHERE q.id = ?1");
        let map = |row: &Row<'_>| map_queued(row, rules.max_difficulty_here, self.is_copy);
        let found = self.conn.query_row(&query, [id], map).optional()?;
        let Some((_, over)) = found else {
            return Ok(None);
        };
        let board_id = "SELECT board_id FROM item WHERE id = ?1";
        let board_id = self
            .conn
            .query_row(board_id, [over.item_id], |row| row.get(0))?;
        // Only the queue as a whole says how many are ahead, and which Machines are Online.
        let queue = self.chosen_queue(board_id, rules)?.into_iter();
        let mut queue = queue.map(|(_, queued)| queued);
        Ok(Some(queue.find(|queued| queued.id == id).unwrap_or(over)))
    }

    /// Refuse to queue an item again.
    pub fn guard_start_not_queued(&self, item: &Item) -> Result<(), StoreError> {
        guard_not_queued(&self.conn, item)
    }

    /// Whether one more item may be started here if `limit` may be In Progress on this
    /// computer. `reserved` of the free places are for others.
    pub fn has_room(
        &self,
        board_id: i64,
        limit: Option<u32>,
        reserved: u32,
    ) -> Result<bool, StoreError> {
        let Some(limit) = limit else {
            return Ok(true);
        };
        let query = format!("SELECT {} + ?2 < ?3", at_work_here_query());
        let has_room = self
            .conn
            .query_row(&query, params![board_id, reserved, limit], |row| row.get(0))?;
        Ok(has_room)
    }

    /// Get to be the only process that starts the agent of a queued item. `false` if
    /// another one was faster, or if there is no room. Its agent will be in this Herdr
    /// session.
    pub fn claim_start(
        &self,
        board_id: i64,
        id: i64,
        limit: Option<u32>,
        reserved: u32,
    ) -> Result<bool, StoreError> {
        // One statement, so nobody comes in between.
        let claimed = self.conn.execute(
            &format!(
                "UPDATE queued_start SET opened_at = ?2, herdr_socket = ?3
                 WHERE id = ?4 AND state = 'queued' AND opened_at IS NULL
                   AND (?5 IS NULL OR {} + ?6 < ?5)",
                at_work_here_query()
            ),
            params![board_id, now_rfc3339(), this_server(), id, limit, reserved],
        )?;
        Ok(claimed == 1)
    }

    /// Have a claimed item wait on, because no tab could be opened or because it depends
    /// on something again.
    pub fn release_start(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE queued_start SET opened_at = NULL, due_at = NULL
             WHERE id = ?1 AND state = 'queued'",
            [id],
        )?;
        Ok(())
    }

    /// Take down since when it is the turn of an item that this Herdr session does not
    /// start.
    pub fn start_is_due(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE queued_start SET due_at = ?1 WHERE id = ?2 AND due_at IS NULL",
            params![now_rfc3339(), id],
        )?;
        Ok(())
    }

    /// Whether some process is to start the agent of `item` for this entry of the queue.
    /// It is not any more once a human has taken the item out.
    pub fn is_start_turn(&self, item: &Item, id: i64) -> Result<bool, StoreError> {
        let queued = queued_start(&self.conn, item, self.is_copy)?;
        Ok(queued.is_some_and(|queued| queued.id == id && queued.is_starting()))
    }

    /// Leave an item to the human whose agent did not start, unless it has left the queue
    /// already. `false` in that case.
    pub fn fail_queued_start(&mut self, id: i64, note: &str) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let failed = fail(&tx, id, note)?;
        tx.commit()?;
        Ok(failed)
    }

    /// Take down that stopping the earlier agents of the start `id` failed just now, and return
    /// since when it has been failing: the time of the first failure is kept.
    pub fn stop_failed_since(&mut self, id: i64) -> Result<Option<String>, StoreError> {
        let tx = self.write_tx()?;
        let now = now_rfc3339();
        tx.execute(
            "UPDATE queued_start SET stop_failed_at = ?2
             WHERE id = ?1 AND stop_failed_at IS NULL",
            params![id, now],
        )?;
        let since: Option<String> = tx
            .query_row(
                "SELECT stop_failed_at FROM queued_start WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        tx.commit()?;
        Ok(since)
    }

    /// Take an item out of the Start Queue for a human, also while its agent is being
    /// started: that ends before the agent gets to work. `false` if the item has left the
    /// queue already.
    pub fn unqueue_start(&mut self, id: i64, note: Option<&str>) -> Result<bool, StoreError> {
        let tx = self.write_tx()?;
        let now = now_rfc3339();
        let left = tx.execute(
            "UPDATE queued_start SET state = 'cancelled', ended_at = ?1
             WHERE id = ?2 AND state = 'queued'",
            params![now, id],
        )?;
        if left == 1 {
            tx.execute(
                "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
                 SELECT item_id, ?1, 'start_unqueued', 'ready', 'ready', ?2
                 FROM queued_start WHERE id = ?3",
                params![now, clean_text(note), id],
            )?;
        }
        tx.commit()?;
        Ok(left == 1)
    }

    /// The tab that starts the agent of a queued item.
    pub fn set_queued_start_tab(
        &self,
        id: i64,
        workspace_id: &str,
        tab_id: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE queued_start SET start_workspace_id = ?1, start_tab_id = ?2 WHERE id = ?3",
            params![workspace_id, tab_id, id],
        )?;
        Ok(())
    }

    /// The tabs of this Herdr session in which an agent was started, once that is done:
    /// the id of the entry in the queue, the workspace and the tab.
    pub fn unused_queued_start_tabs(&self, board_id: i64) -> Result<Vec<UnusedTab>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT q.id, q.item_id, q.start_workspace_id, q.start_tab_id FROM queued_start q
             JOIN item i ON i.id = q.item_id
             WHERE i.board_id = ?1 AND q.start_tab_id IS NOT NULL
               AND (q.state <> 'queued' OR q.opened_at IS NULL) AND q.herdr_socket = ?2
             ORDER BY q.id",
        )?;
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
    pub fn clear_queued_start_tab(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE queued_start SET start_tab_id = NULL WHERE id = ?1",
            [id],
        )?;
        Ok(())
    }
}

/// For tests in which the queue chooses no Machines.
#[cfg(test)]
impl Store {
    pub fn queue_starts(
        &mut self,
        board_id: i64,
        keys: &[String],
        request: NewQueuedStart<'_>,
    ) -> Result<Vec<(Item, QueuedStart)>, StoreError> {
        let rules = MachineRules::default();
        self.queue_starts_at(board_id, keys, StartAt::Assigned, &rules, request)
    }

    pub fn queue_starts_on(
        &mut self,
        board_id: i64,
        keys: &[String],
        on: &str,
        request: NewQueuedStart<'_>,
    ) -> Result<Vec<(Item, QueuedStart)>, StoreError> {
        let rules = MachineRules::default();
        self.queue_starts_at(board_id, keys, StartAt::Machine(on), &rules, request)
    }
}

pub(super) fn guard_not_queued(conn: &Connection, item: &Item) -> Result<(), StoreError> {
    match queued_start(conn, item, false)? {
        Some(queued) => Err(StoreError::WaitsToBeStarted {
            key: item.key.clone(),
            standing: queued.standing(),
        }),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{Automation, Board, EventKind, UnmergedWork};
    use crate::store::sqlite::AtWork;
    use crate::store::sqlite::test_support::*;
    use crate::store::{AgentStateUpdate, NewAgentLink};

    const CLAUDE: NewQueuedStart<'static> = NewQueuedStart {
        agent: "claude",
        agent_args: None,
        limit: None,
    };

    fn limit(limit: u32) -> NewQueuedStart<'static> {
        NewQueuedStart {
            limit: Some(limit),
            ..CLAUDE
        }
    }

    const AGENT: NewAgentLink<'static> = NewAgentLink {
        workspace_id: "w9",
        tab_id: None,
        pane_id: "w9:p1",
        agent_name: "scrum-s-1",
        kind: "claude",
        agent_session: None,
    };

    fn ready_items<const N: usize>(store: &mut Store, board: &Board) -> [String; N] {
        std::array::from_fn(|_| ready_item(store, board.id))
    }

    /// The queue in short: the keys, and what they wait for.
    fn queue(store: &Store, board: &Board) -> Vec<String> {
        let queue = store.start_queue(board.id).expect("queue").into_iter();
        queue
            .map(|(key, queued)| format!("{key} {}", queued.standing()))
            .collect()
    }

    fn item(store: &Store, board: &Board, key: &str) -> Item {
        store.get_item(board.id, key).unwrap().expect("an item")
    }

    fn entry(store: &Store, board: &Board, key: &str) -> Option<QueuedStart> {
        store.queued_start(&item(store, board, key)).expect("read")
    }

    fn start(store: &mut Store, board: &Board, key: &str) -> Result<Item, StoreError> {
        let turn = entry(store, board, key).map_or(0, |queued| queued.id);
        store.start_queued_item(board.id, key, AGENT, turn)
    }

    fn last_event(store: &Store, board: &Board, key: &str) -> (String, Option<String>) {
        let events = store.events_for_item(item(store, board, key).id).unwrap();
        let last = events.iter().max_by_key(|event| event.id).expect("events");
        (last.kind.clone(), last.note.clone())
    }

    fn is_your_turn(store: &Store, board: &Board, key: &str) -> bool {
        let by = Automation::default();
        store.your_turns(board.id, by).expect("turns").contains(key)
    }

    #[test]
    fn what_can_start_does_and_the_rest_waits_in_the_order_of_the_queue() {
        let mut store = store();
        let board = board(&mut store);
        let keys: [String; 5] = ready_items(&mut store, &board);
        store
            .add_dependency(board.id, "S-2", "S-1")
            .expect("depend");

        store
            .queue_starts(board.id, &keys, limit(2))
            .expect("queue");
        assert_eq!(
            queue(&store, &board),
            [
                "S-1 starting its agent",
                "S-2 queued to start · waits for S-1",
                "S-3 starting its agent",
                "S-4 queued to start · next once In Progress has room",
                "S-5 queued to start · waits for room, 1 ahead",
            ]
        );
        let note = |key| last_event(&store, &board, key);
        assert_eq!(
            note("S-2"),
            ("start_queued".into(), Some("waits for S-1".into()))
        );
        let for_room = "waits until In Progress has room".to_string();
        assert_eq!(note("S-4"), ("start_queued".into(), Some(for_room)));
        assert_eq!(note("S-1").0, "moved", "it does not wait");

        let last = entry(&store, &board, "S-4").unwrap().id;
        assert!(!store.has_room(board.id, Some(2), 0).unwrap());
        assert!(!store.claim_start(board.id, last, Some(2), 0).unwrap());
        start(&mut store, &board, "S-1").expect("start");
        assert!(!store.claim_start(board.id, last, Some(2), 0).unwrap());
        store.move_item(board.id, "S-1", Status::Review).unwrap();
        assert!(store.has_room(board.id, Some(2), 0).unwrap());
        assert!(!store.has_room(board.id, Some(2), 1).unwrap());
        assert!(!store.claim_start(board.id, last, Some(2), 1).unwrap());
        assert!(store.claim_start(board.id, last, Some(2), 0).unwrap());
        assert!(
            !store.claim_start(board.id, last, None, 0).unwrap(),
            "twice"
        );

        store.move_item(board.id, "S-1", Status::Done).unwrap();
        assert_eq!(
            queue(&store, &board)[0],
            "S-2 queued to start · next once In Progress has room"
        );
    }

    /// This computer is `mini`, once it is connected to the Hub.
    #[test]
    fn what_other_machines_work_on_takes_up_no_room_here() {
        let mut store = store();
        let board = board(&mut store);
        let keys: [String; 5] = ready_items(&mut store, &board);
        for (key, machine) in keys.iter().zip(["air", "air", "mini"]) {
            let one = std::slice::from_ref(key);
            store.assign_items(board.id, one, Some(machine)).unwrap();
            store.move_item(board.id, key, Status::InProgress).unwrap();
        }
        let has_room = |store: &Store, limit| store.has_room(board.id, Some(limit), 0).unwrap();
        let at_work = |count: u32| AtWork {
            in_progress: count,
            on_their_way: 0,
        };
        let elsewhere = |name: &str, count| (Some(name.to_string()), at_work(count));

        // Without a name of its own, nothing is assigned to this computer.
        let counts = store.at_work_by_machine(board.id).unwrap();
        assert_eq!(
            Vec::from_iter(counts),
            [elsewhere("air", 2), elsewhere("mini", 1)]
        );
        assert!(has_room(&store, 1));

        connect_to_sample_hub(&mut store);
        let counts = store.at_work_by_machine(board.id).unwrap();
        assert_eq!(
            Vec::from_iter(counts),
            [(None, at_work(1)), elsewhere("air", 2)]
        );
        assert!(!has_room(&store, 1) && has_room(&store, 2));

        store
            .queue_starts(board.id, &keys[3..], limit(2))
            .expect("queue");
        assert_eq!(
            queue(&store, &board),
            [
                "S-4 starting its agent",
                "S-5 queued to start · next once In Progress has room",
            ]
        );
        // The one that is being started here counts, too.
        let counts = store.at_work_by_machine(board.id).unwrap();
        assert_eq!(
            counts.get(&None).copied(),
            Some(AtWork {
                in_progress: 1,
                on_their_way: 1,
            })
        );
        let last = entry(&store, &board, "S-5").unwrap().id;
        // The one that is being started here has its place already.
        assert!(!has_room(&store, 2));
        assert!(!store.claim_start(board.id, last, Some(2), 0).unwrap());
        store.move_item(board.id, "S-1", Status::Review).unwrap();
        assert!(!store.claim_start(board.id, last, Some(2), 0).unwrap());
        store.move_item(board.id, "S-3", Status::Review).unwrap();
        assert!(store.claim_start(board.id, last, Some(2), 0).unwrap());
    }

    /// S-3 depends on S-1 and S-2, whose branches a human still has to merge.
    #[test]
    fn what_is_done_and_not_merged_holds_an_item_back() {
        let mut store = store();
        let board = board(&mut store);
        let keys: [String; 4] = ready_items(&mut store, &board);
        let item = |store: &Store, key: &str| store.get_item(board.id, key).unwrap().unwrap();
        let unmerged = |key: &str| UnmergedWork {
            item: key.to_string(),
            branch: format!("scrum/demo/{}", key.to_lowercase()),
            base_branch: "main".to_string(),
        };
        for on in ["S-1", "S-2"] {
            store.add_dependency(board.id, "S-3", on).unwrap();
        }
        let blocked = item(&store, "S-3");
        let both = ["S-1", "S-2"].map(unmerged);
        store.record_unmerged(&blocked, &both).unwrap();
        store
            .queue_starts(board.id, &keys[2..], limit(1))
            .expect("queue");
        let says = |store: &Store| queue(store, &board).swap_remove(0);
        let done = |store: &mut Store, key: &str| {
            for status in [Status::InProgress, Status::Review, Status::Done] {
                store.move_item(board.id, key, status).expect("move");
            }
        };
        // That only matters once they are Done. S-4 lets nobody wait.
        assert_eq!(
            queue(&store, &board),
            [
                "S-3 queued to start · waits for S-1, S-2",
                "S-4 starting its agent"
            ]
        );
        done(&mut store, "S-1");
        let merge = "the merge of scrum/demo/s-1 (S-1) into main";
        assert_eq!(
            says(&store),
            format!("S-3 queued to start · waits for S-2, {merge}")
        );
        store.archive_item(board.id, "S-1").unwrap();
        done(&mut store, "S-2");
        let still = format!(
            "S-3 queued to start · waits for {merge}, the merge of scrum/demo/s-2 (S-2) into main"
        );
        assert_eq!(says(&store), still, "it is as little merged as before");

        // The other Machines say the same, without the repository.
        let copy = store.copy_of_board(board.id).expect("a copy");
        let copy = Store::open_copy(&copy.database).expect("open it");
        assert_eq!(says(&copy), still);

        // Saying it again is no change that open boards would have to load.
        let changes = |store: &Store| store.conn.total_changes();
        let before = changes(&store);
        store.record_unmerged(&blocked, &both).unwrap();
        assert_eq!(changes(&store), before);
        store.record_unmerged(&blocked, &both[1..]).unwrap();
        assert_eq!(
            says(&store),
            "S-3 queued to start · waits for the merge of scrum/demo/s-2 (S-2) into main"
        );
        store.remove_dependency(board.id, "S-3", "S-2").unwrap();
        assert_eq!(
            says(&store),
            "S-3 queued to start · next once In Progress has room"
        );

        store
            .unqueue_start(entry(&store, &board, "S-3").unwrap().id, None)
            .unwrap();
        store.record_unmerged(&blocked, &both[..1]).unwrap();
        store.queue_starts(board.id, &keys[2..3], CLAUDE).unwrap();
        let events = store.events_for_item(blocked.id).unwrap();
        let queued = events
            .iter()
            .rfind(|event| event.is(EventKind::StartQueued));
        assert_eq!(
            queued.and_then(|event| event.note.as_deref()),
            Some("waits until S-1 is merged into main")
        );
    }

    #[test]
    fn a_newcomer_does_not_overtake_who_has_waited_longer() {
        let mut store = store();
        let board = board(&mut store);
        let keys: [String; 3] = ready_items(&mut store, &board);
        store.queue_starts(board.id, &keys[..2], limit(1)).unwrap();
        // Nobody has noticed the free place yet.
        store.move_item(board.id, "S-1", Status::Backlog).unwrap();
        store.queue_starts(board.id, &keys[2..], limit(1)).unwrap();
        assert_eq!(
            queue(&store, &board),
            [
                "S-2 queued to start · next once In Progress has room",
                "S-3 queued to start · waits for room, 1 ahead",
            ]
        );
    }

    #[test]
    fn only_ready_items_are_queued_and_each_of_them_once() {
        let mut store = store();
        let board = board(&mut store);
        let keys: [String; 3] = ready_items(&mut store, &board);
        store.move_item(board.id, "S-2", Status::Backlog).unwrap();
        let error = store.queue_starts(board.id, &keys, CLAUDE);
        assert!(matches!(error, Err(StoreError::ItemNotReady(_))));
        assert_eq!(queue(&store, &board), [""; 0], "none of them");
        store.move_item(board.id, "S-2", Status::Ready).unwrap();
        store.archive_item(board.id, "S-2").unwrap();
        assert!(store.queue_starts(board.id, &keys, CLAUDE).is_err());

        let twice = ["S-1".to_string(), "S-1".to_string()];
        let queued = store.queue_starts(board.id, &twice, CLAUDE).unwrap();
        assert_eq!(queued.len(), 1);
        let error = store.queue_starts(board.id, &twice, CLAUDE).unwrap_err();
        assert_eq!(
            error.to_string(),
            "S-1 is already in the start queue (starting its agent)"
        );
    }

    /// S-1 is being started, S-3 waits, and S-2 and S-4 are new.
    #[test]
    fn what_is_queued_already_stays_as_it_is_while_the_others_are_queued() {
        let mut store = store();
        let board = board(&mut store);
        let keys: [String; 4] = ready_items(&mut store, &board);
        store.queue_starts(board.id, &keys[..1], limit(1)).unwrap();
        store.queue_starts(board.id, &keys[2..3], limit(1)).unwrap();
        let before = store.start_queue(board.id).unwrap();
        let codex = NewQueuedStart {
            agent: "codex",
            ..limit(3)
        };
        let short = |starts: &NewStarts| {
            let queued = starts.queued.iter();
            let queued = queued.map(|(item, queued)| format!("{} {}", item.key, queued.outlook()));
            let kept = starts.kept.iter();
            let kept = kept.map(|(key, queued)| format!("{key} {}", queued.already()));
            [queued.collect::<Vec<_>>(), kept.collect()]
        };
        let expected = [
            // One of the two free places is for S-3, although nobody has noticed yet.
            vec![
                "S-2 starts now",
                "S-4 waits until In Progress has room, 1 ahead",
            ],
            vec![
                "S-1 starting already",
                "S-3 already queued · next once In Progress has room",
            ],
        ];

        let shuffled = ["S-3", "S-2", "S-1", "S-4"].map(str::to_string);
        let (at, rules) = (StartAt::Assigned, MachineRules::default());
        let preview = store
            .preview_new_starts(board.id, &shuffled, at, &rules, codex)
            .unwrap();
        assert_eq!(store.start_queue(board.id).unwrap(), before, "a preview");
        let starts = store
            .queue_new_starts(board.id, &shuffled, at, &rules, codex)
            .unwrap();
        assert_eq!(short(&preview), short(&starts));
        assert_eq!(short(&starts), expected);
        let after = store.start_queue(board.id).unwrap();
        assert_eq!(after[..2], before, "their places and their agents");
        let keys: Vec<&str> = after.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(keys, ["S-1", "S-3", "S-2", "S-4"]);

        // Nobody has to start anything a second time.
        let again = store
            .queue_new_starts(board.id, &shuffled, at, &rules, codex)
            .unwrap();
        assert!(again.queued.is_empty() && again.kept.len() == 4);
        assert_eq!(store.start_queue(board.id).unwrap(), after);

        // Another item that cannot be started still stops everything.
        store.unqueue_start(after[2].1.id, None).unwrap();
        store.move_item(board.id, "S-4", Status::Backlog).unwrap();
        let error = store.queue_new_starts(board.id, &shuffled, at, &rules, codex);
        assert!(matches!(error, Err(StoreError::ItemNotReady(_))));
        assert_eq!(store.start_queue(board.id).unwrap().len(), 2);
    }

    #[test]
    fn the_chosen_agent_and_the_session_are_kept() {
        let mut store = store();
        let board = board(&mut store);
        let keys: [String; 2] = ready_items(&mut store, &board);
        let args = ["--model".to_string(), "it's".to_string()];
        let request = NewQueuedStart {
            agent: "codex",
            agent_args: Some(&args),
            limit: Some(0),
        };
        store.queue_starts(board.id, &keys, request).unwrap();
        let queued = entry(&store, &board, "S-2").expect("queued");
        assert_eq!(queued.agent, "codex");
        assert_eq!(queued.agent_args.as_deref(), Some(&args[..]));
        assert_eq!(queued.herdr_socket, this_server());

        // Whoever starts it does so in their own session.
        store
            .conn
            .execute("UPDATE queued_start SET herdr_socket = ?1", [ELSEWHERE])
            .unwrap();
        store.start_is_due(queued.id).unwrap();
        assert!(store.claim_start(board.id, queued.id, None, 0).unwrap());
        let claimed = entry(&store, &board, "S-2").expect("queued");
        assert_eq!(claimed.herdr_socket, this_server());
        assert!(claimed.is_starting() && claimed.due_at.is_some());
        store.release_start(queued.id).unwrap();
        let released = entry(&store, &board, "S-2").expect("queued");
        assert!(!released.is_starting() && released.due_at.is_none());
    }

    #[test]
    fn an_item_that_leaves_ready_leaves_the_queue() {
        type Leaves = fn(&mut Store, &Board);
        let ways: [(&str, Leaves); 5] = [
            ("moved", |store, board| {
                store.move_item(board.id, "S-1", Status::Backlog).unwrap();
            }),
            ("archived", |store, board| {
                store.archive_item(board.id, "S-1").unwrap();
            }),
            ("transferred", |store, board| {
                let other = store.get_or_create_board("other", "Other", None).unwrap();
                store
                    .transfer_item(board.id, other.id, "S-1", false)
                    .unwrap();
            }),
            ("sprint closed", |store, board| {
                let sprint = store.start_sprint(board.id, "s1", 7, None).unwrap();
                let id = Some(sprint.id);
                store.set_item_sprint(board.id, "S-1", id).unwrap();
                store.close_sprint(board.id).unwrap();
            }),
            ("started by hand", |store, board| {
                store
                    .start_item_link(board.id, "S-1", "w9", "w9:p1", None, "agent")
                    .unwrap();
            }),
        ];
        for (way, leave) in ways {
            let mut store = store();
            let board = board(&mut store);
            let keys: [String; 1] = ready_items(&mut store, &board);
            store.queue_starts(board.id, &keys, limit(0)).unwrap();
            leave(&mut store, &board);
            assert_eq!(queue(&store, &board), [""; 0], "{way}");
            assert_ne!(last_event(&store, &board, "S-1").0, "queued_start_failed");
            if way == "archived" {
                store.unarchive_item(board.id, "S-1").unwrap();
                assert_eq!(queue(&store, &board), [""; 0], "it stays out");
            }
        }
    }

    #[test]
    fn whoever_takes_an_item_out_ends_its_start() {
        let mut store = store();
        let board = board(&mut store);
        let keys: [String; 1] = ready_items(&mut store, &board);
        store.queue_starts(board.id, &keys, CLAUDE).unwrap();
        let turn = entry(&store, &board, "S-1").expect("queued").id;
        let ready = item(&store, &board, "S-1");
        assert!(store.is_start_turn(&ready, turn).unwrap());
        // By hand, nobody gets in between.
        let by_hand = store.start_item_link(board.id, "S-1", "w1", "w1:p1", None, "a");
        assert!(matches!(by_hand, Err(StoreError::BeingStarted(_))));

        assert!(store.unqueue_start(turn, None).unwrap());
        assert!(!store.unqueue_start(turn, None).unwrap(), "it is over");
        assert_eq!(last_event(&store, &board, "S-1").0, "start_unqueued");
        assert!(!is_your_turn(&store, &board, "S-1"));
        assert!(!store.is_start_turn(&ready, turn).unwrap());
        assert!(!store.fail_queued_start(turn, "too late").unwrap());

        // Also if it is queued anew: that is another start.
        let over = store
            .queued_start_by_id(turn, &MachineRules::default())
            .unwrap()
            .expect("known");
        assert_eq!(over.state, StartState::Cancelled);
        store.queue_starts(board.id, &keys, CLAUDE).unwrap();
        let late = store.start_queued_item(board.id, "S-1", AGENT, turn);
        assert!(matches!(late, Err(StoreError::LeftStartQueue(_))));
        assert_eq!(item(&store, &board, "S-1").status, Status::Ready);
        start(&mut store, &board, "S-1").expect("the new one");
        assert_eq!(item(&store, &board, "S-1").status, Status::InProgress);
        assert_eq!(queue(&store, &board), [""; 0]);
    }

    /// The human is told once, whichever way the item has left the queue.
    #[test]
    fn a_failed_start_is_the_humans_turn_until_they_act() {
        type Acts = fn(&mut Store, &Board);
        let acts: [(&str, Acts); 5] = [
            ("queued again", |store, board| {
                store
                    .queue_starts(board.id, &["S-1".into()], limit(0))
                    .unwrap();
            }),
            ("its turn at once", |store, board| {
                store
                    .queue_starts(board.id, &["S-1".into()], CLAUDE)
                    .unwrap();
            }),
            ("taken out again while it starts", |store, board| {
                let keys = ["S-1".into()];
                let queued = store.queue_starts(board.id, &keys, CLAUDE).unwrap();
                assert!(store.unqueue_start(queued[0].1.id, None).unwrap());
            }),
            ("started", |store, board| {
                store
                    .start_item_link(board.id, "S-1", "w9", "w9:p1", None, "agent")
                    .unwrap();
                store.move_item(board.id, "S-1", Status::Ready).unwrap();
            }),
            ("moved away and back", |store, board| {
                store.move_item(board.id, "S-1", Status::Backlog).unwrap();
                store.move_item(board.id, "S-1", Status::Ready).unwrap();
            }),
        ];
        for (what, act) in acts {
            let mut store = store();
            let board = board(&mut store);
            let keys: [String; 1] = ready_items(&mut store, &board);
            let queued = store.queue_starts(board.id, &keys, CLAUDE).unwrap();
            assert!(!is_your_turn(&store, &board, "S-1"), "it is being started");
            assert!(store.fail_queued_start(queued[0].1.id, "no space").unwrap());

            assert!(is_your_turn(&store, &board, "S-1"));
            let by = Automation::default();
            let [news] = &store.undecided_turns(board.id, by).unwrap()[..] else {
                panic!("one event");
            };
            assert_eq!(news.kind, EventKind::QueuedStartFailed);
            assert_eq!(
                news.reason(by).as_deref(),
                Some("it was not started · no space")
            );
            assert!(store.claim_announcement(news.id).unwrap());
            assert!(is_your_turn(&store, &board, "S-1"), "they were only told");

            act(&mut store, &board);
            assert!(!is_your_turn(&store, &board, "S-1"), "{what}");
            assert!(store.undecided_turns(board.id, by).unwrap().is_empty());
        }
    }

    #[test]
    fn an_item_does_not_wait_for_one_that_will_not_be_done() {
        type Ends = fn(&mut Store, &Board);
        let ends: [(&str, Ends); 3] = [
            ("S-1, which it waited for, was cancelled", |store, board| {
                store.move_item(board.id, "S-1", Status::Cancelled).unwrap();
            }),
            (
                "S-1, which it waited for, was archived before it was Done",
                |store, board| {
                    store.archive_item(board.id, "S-1").unwrap();
                },
            ),
            (
                "S-1, which it waited for, was moved to another board before it was Done",
                |store, board| {
                    let other = store.get_or_create_board("other", "Other", None).unwrap();
                    store
                        .transfer_item(board.id, other.id, "S-1", false)
                        .unwrap();
                },
            ),
        ];
        for (why, end) in ends {
            let mut store = store();
            let board = board(&mut store);
            let keys: [String; 4] = ready_items(&mut store, &board);
            for (blocked, blocker) in [("S-2", "S-1"), ("S-3", "S-1"), ("S-4", "S-3")] {
                store.add_dependency(board.id, blocked, blocker).unwrap();
            }
            // S-3 is not in the queue, so nobody has to be told about it.
            let queued = [keys[1].clone(), keys[3].clone()];
            store.queue_starts(board.id, &queued, CLAUDE).unwrap();
            end(&mut store, &board);
            let failed = ("queued_start_failed".to_string(), Some(why.to_string()));
            assert_eq!(last_event(&store, &board, "S-2"), failed);
            assert!(EventKind::QueuedStartFailed.read_note(why).is_some());
            assert_eq!(item(&store, &board, "S-2").status, Status::Ready);
            assert!(is_your_turn(&store, &board, "S-2"));
            assert!(!is_your_turn(&store, &board, "S-3"));
            assert_eq!(
                queue(&store, &board),
                ["S-4 queued to start · waits for S-3"]
            );
        }

        // What was settled before is no reason, however it is put away.
        let mut store = store();
        let board = board(&mut store);
        let [done, queued]: [String; 2] = ready_items(&mut store, &board);
        store.add_dependency(board.id, &queued, &done).unwrap();
        for status in [Status::InProgress, Status::Review, Status::Done] {
            store.move_item(board.id, &done, status).unwrap();
        }
        store.queue_starts(board.id, &[queued], limit(0)).unwrap();
        store.archive_item(board.id, &done).unwrap();
        assert_eq!(queue(&store, &board).len(), 1);
    }

    #[test]
    fn a_tab_is_closed_once_the_start_is_over() {
        let mut store = store();
        let board = board(&mut store);
        let keys: [String; 1] = ready_items(&mut store, &board);
        store.queue_starts(board.id, &keys, CLAUDE).unwrap();
        let turn = entry(&store, &board, "S-1").expect("queued").id;
        store
            .set_queued_start_tab(turn, "w1", Some("w1:t2"))
            .unwrap();
        let unused = |store: &Store| store.unused_queued_start_tabs(board.id).unwrap();
        assert_eq!(unused(&store), []);
        start(&mut store, &board, "S-1").expect("start");
        let item = store.get_item(board.id, "S-1").unwrap().expect("the item");
        let tab = UnusedTab {
            id: turn,
            item_id: item.id,
            workspace_id: Some("w1".to_string()),
            tab_id: "w1:t2".to_string(),
        };
        assert_eq!(unused(&store), [tab]);
        store.clear_queued_start_tab(turn).unwrap();
        assert_eq!(unused(&store), []);
    }

    /// The agent that has merged an item may have been kept from Herdr. When it stops,
    /// the event hook has to look at the board for those that wait for it.
    #[test]
    fn a_finalizer_that_is_done_still_belongs_to_a_board_with_a_queue() {
        let mut store = store();
        let board = board(&mut store);
        let merged = item_in_review(&mut store, board.id, "work");
        start_test_finalize(&mut store, board.id, &merged.key);
        let token = "finalize-token";
        store
            .finish_finalize(board.id, &merged.key, token, None, None)
            .expect("finish");
        let boards = |store: &Store| store.boards_of_agent("w20:p1", None).unwrap().len();
        assert_eq!(boards(&store), 0);
        let key = ready_item(&mut store, board.id);
        store.queue_starts(board.id, &[key], limit(0)).unwrap();
        assert_eq!(boards(&store), 1);
        let nobody: [AgentStateUpdate; 0] = [];
        assert!(
            store
                .apply_agent_states(board.id, &nobody)
                .unwrap()
                .is_empty()
        );
    }
}
