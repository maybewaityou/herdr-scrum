//! What the copies of a Shared Board say about the agents on its Main Machine, and about the
//! places of its checks in the Check Queue. Only Herdr there and the locks of its processes know
//! that, so a copy has none of it unless the Main Machine writes it down.
//!
//! This is done in two steps, because everything new in a copy makes another one that has to be
//! sent, and an agent can stop and go on many times in a minute:
//!
//! - A sync takes down how the agents of its Herdr session are, in `seen_agent`. The copies do not
//!   have that table.
//! - Whoever is about to make a copy has it say so, in `shown_agent`. As with the Steps of a
//!   dispatched item, that is a while after the last time at the earliest, unless the item has
//!   changed anyway. What counts then is how the agent is at that time.
//!
//! Both are about one link of an item to an agent. With the next one, or without any, what they
//! say has no effect, whoever has changed the link.
//!
//! The Main Machine itself never reads them: it asks its Herdr.

use std::collections::{HashMap, HashSet};

use jiff::{SignedDuration, Timestamp};
use rusqlite::{Connection, OptionalExtension, params};

use super::agents::{AgentStateUpdate, LINK, on_this_server, this_server, waiting_for_tests};
use super::error::StoreError;
use super::items::{ITEM_COLUMNS, map_item};
use super::{Store, parse_rfc3339};
use crate::domain::agent_message::TOLD_AGAIN_AFTER;
use crate::domain::{AGENT_GONE, AgentStatus, CheckRound, ItemChecks, waits_for_checks};

/// How an agent is that `seen_agent` does not have like this.
struct Seen {
    item_id: i64,
    link: Option<i64>,
    status: String,
}

/// What has changed about the agents of this Herdr session since they were taken down. One that
/// has ended its turn to wait for an `item test` is at work: the copies do not have these tests.
fn unrecorded(
    conn: &Connection,
    board_id: i64,
    updates: &[AgentStateUpdate],
    limit: SignedDuration,
) -> Result<Vec<Seen>, StoreError> {
    let here = on_this_server();
    let waiting = waiting_for_tests(conn, board_id, updates, limit)?;
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT i.id, i.pane_id, {LINK} AS link, s.status, s.herdr_socket
         FROM item i LEFT JOIN seen_agent s ON s.item_id = i.id AND s.link IS {LINK}
         WHERE i.board_id = ?1 AND i.pane_id IS NOT NULL AND {here}"
    ))?;
    let this_server = this_server();
    let mut rows = stmt.query(params![board_id, this_server])?;
    let mut unrecorded = Vec::new();
    while let Some(row) = rows.next()? {
        let item_id: i64 = row.get("id")?;
        let pane: String = row.get("pane_id")?;
        let before: Option<String> = row.get("status")?;
        let session: Option<String> = row.get("herdr_socket")?;
        // The link of an older version does not say which session it is about. The one that has
        // seen the agent first knows better than the others.
        if session.is_some_and(|session| session != this_server) {
            continue;
        }
        let is_it = |agent: &&AgentStateUpdate| agent.pane_id.as_ref() == Some(&pane);
        let status = match updates.iter().find(is_it) {
            Some(_) if waiting.iter().any(|(item, _)| *item == item_id) => {
                AgentStatus::Working.as_str()
            }
            Some(agent) => agent.status.as_str(),
            None if before.is_some() => AGENT_GONE,
            None => continue,
        };
        if before.as_deref() != Some(status) {
            unrecorded.push(Seen {
                item_id,
                link: row.get("link")?,
                status: status.to_string(),
            });
        }
    }
    Ok(unrecorded)
}

/// What to do before the next copy is made.
enum Change {
    Show {
        seen: Seen,
        last_event: i64,
    },
    /// The item has another agent by now, or none.
    Forget(i64),
}

/// What the copies of a board do not say yet, as far as it is their turn to do so.
fn unsaid(conn: &Connection, board_id: i64, now: Timestamp) -> Result<Vec<Change>, StoreError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT s.item_id, s.link, s.status,
                s.link IS {LINK} AND i.pane_id IS NOT NULL AS is_linked,
                (SELECT COALESCE(MAX(e.id), 0) FROM item_event e WHERE e.item_id = i.id)
                  AS last_event,
                v.status AS shown, v.at, v.last_event AS shown_event
         FROM seen_agent s
         JOIN item i ON i.id = s.item_id
         LEFT JOIN shown_agent v ON v.item_id = s.item_id AND v.link IS s.link
         WHERE i.board_id = ?1"
    ))?;
    let mut rows = stmt.query([board_id])?;
    let mut changes = Vec::new();
    while let Some(row) = rows.next()? {
        let item_id = row.get("item_id")?;
        if !row.get("is_linked")? {
            changes.push(Change::Forget(item_id));
            continue;
        }
        let status: String = row.get("status")?;
        let shown: Option<String> = row.get("shown")?;
        let last_event: i64 = row.get("last_event")?;
        let is_due = match &shown {
            Some(shown) if *shown == status => false,
            // Its history is in the copies, so there is another one in any case.
            Some(_) => {
                last_event > row.get("shown_event")?
                    || is_long_ago(row.get::<_, Option<String>>("at")?.as_deref(), now)
            }
            // They have never had it.
            None => status != AGENT_GONE,
        };
        if is_due {
            let link = row.get("link")?;
            let seen = Seen {
                item_id,
                link,
                status,
            };
            changes.push(Change::Show { seen, last_event });
        }
    }
    Ok(changes)
}

/// Whether the copies may say something else than what they do since `at`, if at all. If the clock
/// was set back, nobody knows how long ago that was.
fn is_long_ago(at: Option<&str>, now: Timestamp) -> bool {
    let since = at
        .and_then(parse_rfc3339)
        .map(|at| now.duration_since(at))
        .filter(|since| !since.is_negative());
    since.is_none_or(|since| since >= TOLD_AGAIN_AFTER)
}

/// The agents that were linked to the items of a board before it is shared may be long gone, and
/// so may the places of its acceptances.
pub(super) fn forget_seen_agents(conn: &Connection, board_id: i64) -> rusqlite::Result<()> {
    for table in ["seen_agent", "shown_agent", "shown_acceptance"] {
        let forget = format!(
            "DELETE FROM {table} WHERE item_id IN (SELECT id FROM item WHERE board_id = ?1)"
        );
        conn.execute(&forget, [board_id])?;
    }
    Ok(())
}

impl Store {
    /// Take down how the agents of this Herdr session are that work on the items of a board.
    /// `updates` are those that Herdr lists now. Nothing is written unless that has changed.
    ///
    /// Only one process at a time may do this.
    pub fn record_seen_agents(
        &mut self,
        board_id: i64,
        updates: &[AgentStateUpdate],
        limit: SignedDuration,
    ) -> Result<(), StoreError> {
        if unrecorded(&self.conn, board_id, updates, limit)?.is_empty() {
            return Ok(());
        }
        let tx = self.write_tx()?;
        // Somebody may have linked an item to another agent since.
        for seen in unrecorded(&tx, board_id, updates, limit)? {
            tx.execute(
                "INSERT INTO seen_agent (item_id, link, herdr_socket, status)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (item_id) DO UPDATE SET
                   link = excluded.link, herdr_socket = excluded.herdr_socket,
                   status = excluded.status",
                params![seen.item_id, seen.link, this_server(), seen.status],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The Herdr sessions, by their sockets, whose agents were there when a sync last looked.
    pub fn sessions_of_seen_agents(&self, board_id: i64) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT s.herdr_socket FROM seen_agent s JOIN item i ON i.id = s.item_id
             WHERE i.board_id = ?1 AND s.status <> ?2",
        )?;
        let sessions = stmt.query_map(params![board_id, AGENT_GONE], |row| row.get(0))?;
        Ok(sessions.collect::<rusqlite::Result<_>>()?)
    }

    /// Take down that the Herdr session `socket` does not run any more, and none of its agents.
    /// If they are still there when it is back, the next sync finds them.
    pub fn record_ended_session(&self, socket: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE seen_agent SET status = ?2 WHERE herdr_socket = ?1 AND status <> ?2",
            [socket, AGENT_GONE],
        )?;
        Ok(())
    }

    /// Have the next copy of a board say how its agents are, as they were taken down. Whatever
    /// has to wait is still there the next time that somebody wants a copy.
    pub fn show_agents(&mut self, board_id: i64, now: Timestamp) -> Result<(), StoreError> {
        if unsaid(&self.conn, board_id, now)?.is_empty() {
            return Ok(());
        }
        let tx = self.write_tx()?;
        for change in unsaid(&tx, board_id, now)? {
            match change {
                Change::Show { seen, last_event } => {
                    tx.execute(
                        "INSERT INTO shown_agent (item_id, link, status, at, last_event)
                         VALUES (?1, ?2, ?3, ?4, ?5)
                         ON CONFLICT (item_id) DO UPDATE SET
                           link = excluded.link, status = excluded.status, at = excluded.at,
                           last_event = excluded.last_event",
                        params![
                            seen.item_id,
                            seen.link,
                            seen.status,
                            now.to_string(),
                            last_event
                        ],
                    )?;
                }
                Change::Forget(item_id) => {
                    for table in ["seen_agent", "shown_agent"] {
                        let forget = format!("DELETE FROM {table} WHERE item_id = ?1");
                        tx.execute(&forget, [item_id])?;
                    }
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The same for the places in the Check Queue that `rounds` have now, which are the check
    /// rounds that no process runs yet.
    pub fn show_places(&mut self, rounds: &[CheckRound], now: Timestamp) -> Result<(), StoreError> {
        for round in rounds {
            let shown: Option<(Option<u32>, Option<String>)> = self
                .conn
                .query_row(
                    "SELECT shown_ahead, shown_ahead_at FROM item_check
                     WHERE id = ?1 AND state = 'pending'",
                    [round.id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((ahead, at)) = shown else {
                continue;
            };
            if ahead != round.ahead && is_long_ago(at.as_deref(), now) {
                self.conn.execute(
                    "UPDATE item_check SET shown_ahead = ?2, shown_ahead_at = ?3
                     WHERE id = ?1 AND state = 'pending'",
                    params![round.id, round.ahead, now.to_string()],
                )?;
            }
        }
        Ok(())
    }

    /// Have the next copy of a board say how many runs of checks are before each acceptance
    /// that waits in the Check Queue, if it has changed long enough ago. Those that no longer
    /// wait are forgotten at once.
    ///
    /// The Check Queue holds the acceptances of all boards. Only those of this board are
    /// written, and rows that an earlier version wrote for a board that is not shared any more
    /// are cleared. A row of another board that is shared still belongs to it.
    pub fn show_acceptances(
        &mut self,
        board_id: i64,
        ahead: &[(i64, u32)],
        now: Timestamp,
    ) -> Result<(), StoreError> {
        let on_board: HashSet<i64> = {
            let mut stmt = self
                .conn
                .prepare_cached("SELECT id FROM item WHERE board_id = ?1")?;
            let rows = stmt.query_map([board_id], |row| row.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let desired: HashMap<i64, u32> = ahead
            .iter()
            .copied()
            .filter(|(item_id, _)| on_board.contains(item_id))
            .collect();
        let existing: HashMap<i64, (u32, String)> = {
            let mut stmt = self.conn.prepare_cached(
                "SELECT a.item_id, a.ahead, a.at FROM shown_acceptance a
                 JOIN item i ON i.id = a.item_id WHERE i.board_id = ?1",
            )?;
            let rows = stmt.query_map([board_id], |row| {
                Ok((row.get(0)?, (row.get(1)?, row.get(2)?)))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let stale: HashSet<i64> = {
            let mut stmt = self.conn.prepare_cached(
                "SELECT a.item_id FROM shown_acceptance a
                 JOIN item i ON i.id = a.item_id
                 WHERE i.board_id <> ?1
                   AND i.board_id NOT IN (SELECT board_id FROM shared_board)",
            )?;
            let rows = stmt.query_map([board_id], |row| row.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut changes = Vec::new();
        for (&item_id, &ahead) in &desired {
            match existing.get(&item_id) {
                Some((before, _)) if *before == ahead => {}
                Some((_, at)) if !is_long_ago(Some(at), now) => {}
                _ => changes.push((item_id, Some(ahead))),
            }
        }
        for &item_id in existing.keys().chain(stale.iter()) {
            if !desired.contains_key(&item_id) {
                changes.push((item_id, None));
            }
        }
        if changes.is_empty() {
            return Ok(());
        }
        let tx = self.write_tx()?;
        for (item_id, ahead) in changes {
            match ahead {
                Some(ahead) => tx.execute(
                    "INSERT INTO shown_acceptance (item_id, ahead, at) VALUES (?1, ?2, ?3)
                     ON CONFLICT(item_id) DO UPDATE SET ahead = excluded.ahead, at = excluded.at",
                    params![item_id, ahead, now.to_string()],
                )?,
                None => tx.execute("DELETE FROM shown_acceptance WHERE item_id = ?1", [item_id])?,
            };
        }
        tx.commit()?;
        Ok(())
    }

    /// How many runs of checks are before each acceptance that waits, by the ids of their items,
    /// if this is the copy of a board.
    pub fn shown_acceptances(&self, board_id: i64) -> Result<HashMap<i64, u32>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT a.item_id, a.ahead FROM shown_acceptance a
             JOIN item i ON i.id = a.item_id WHERE i.board_id = ?1",
        )?;
        let rows = stmt.query_map([board_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// How many runs of checks are before the acceptance of the item `item_id`, if this is the
    /// copy of a board and it waits.
    pub fn shown_acceptance(&self, item_id: i64) -> Result<Option<u32>, StoreError> {
        let ahead = "SELECT ahead FROM shown_acceptance WHERE item_id = ?1";
        Ok(self
            .conn
            .query_row(ahead, [item_id], |row| row.get(0))
            .optional()?)
    }

    /// How the agents on the Main Machine are, by the ids of their items, if this is the copy of
    /// a board. One that has exited is not among them.
    ///
    /// Whether an agent that has ended its turn waits for the checks of its item follows from
    /// their round, which the copy has as well. The Main Machine ends a round whose process is
    /// gone before it takes down how the agents are.
    pub fn shown_agent_statuses(&self, board_id: i64) -> Result<HashMap<i64, String>, StoreError> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT v.item_id, v.status FROM shown_agent v JOIN item i ON i.id = v.item_id
             WHERE i.board_id = ?1 AND i.pane_id IS NOT NULL AND v.link IS {LINK}
               AND v.status <> ?2"
        ))?;
        let shown = stmt.query_map(params![board_id, AGENT_GONE], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        let mut statuses: HashMap<i64, String> = shown.collect::<rusqlite::Result<_>>()?;
        let item = format!("SELECT {ITEM_COLUMNS} FROM item WHERE id = ?1");
        for (item_id, round) in self.current_checks(board_id)? {
            if let Some(status) = statuses.get_mut(&item_id)
                && round.is_under_way()
                && let item = self.conn.query_row(&item, [item_id], map_item)?
                && waits_for_checks(
                    &item,
                    Some(&AgentStatus::parse(status)),
                    ItemChecks::Running,
                )
            {
                *status = round.status_of_waiting_agent().to_string();
            }
        }
        Ok(statuses)
    }

    /// The place of a check round in the Check Queue of the Main Machine, if this is the copy of
    /// a board. `None` as well once a process runs it.
    pub(super) fn shown_place(&self, round: &CheckRound) -> Result<Option<u32>, StoreError> {
        let place = "SELECT shown_ahead FROM item_check WHERE id = ?1 AND state = 'pending'";
        let place = self.conn.query_row(place, [round.id], |row| row.get(0));
        Ok(place.optional()?.flatten())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use jiff::SignedDuration;

    use crate::domain::{AGENT_CHECKING, AGENT_QUEUED, Board, Status};
    use crate::store::migrations;
    use crate::store::sqlite::test_support::*;

    /// The pane that [`item_in_review`] links.
    const PANE: &str = "w9:p1";

    fn listed(status: &str) -> Vec<AgentStateUpdate> {
        vec![AgentStateUpdate {
            pane_id: Some(PANE.to_string()),
            agent_name: Some("scrum-s-1".to_string()),
            status: AgentStatus::parse(status),
        }]
    }

    /// A board with S-1, whose agent is in [`PANE`] of this Herdr session.
    fn at_work() -> (Store, Board, i64) {
        let mut store = store();
        let board = board(&mut store);
        let key = ready_item(&mut store, board.id);
        start(&mut store, &board, &key);
        let item = store.get_item(board.id, &key).unwrap().unwrap();
        (store, board, item.id)
    }

    fn start(store: &mut Store, board: &Board, key: &str) {
        store
            .start_item_link(board.id, key, "w9", PANE, None, "scrum-s-1")
            .expect("start");
    }

    fn at(seconds: i64) -> Timestamp {
        let start: Timestamp = "2026-12-31T12:00:00Z".parse().expect("a time");
        start + SignedDuration::from_secs(seconds)
    }

    /// The copy as another Machine opens it.
    fn copy(store: &Store, board: &Board) -> Store {
        let copy = store.copy_of_board(board.id).expect("copy");
        Store::open_copy(&copy.database).expect("open")
    }

    /// What a sync does while the agent is like this, and then whoever makes the next copy.
    /// Returns what that says about S-1.
    fn told(store: &mut Store, board: &Board, agent: Option<&str>, now: i64) -> Option<String> {
        let updates = agent.map(listed).unwrap_or_default();
        store
            .record_seen_agents(board.id, &updates, crate::domain::DEFAULT_TEST_LIMIT)
            .expect("record");
        shown(store, board, now)
    }

    fn shown(store: &mut Store, board: &Board, now: i64) -> Option<String> {
        store.show_agents(board.id, at(now)).expect("show");
        let shown = copy(store, board).shown_agent_statuses(board.id);
        shown.expect("statuses").into_values().next()
    }

    fn says(status: &str) -> Option<String> {
        Some(status.to_string())
    }

    #[test]
    fn a_copy_says_how_the_agents_are_and_not_that_one_has_exited() {
        let (mut store, board, _) = at_work();
        assert_eq!(told(&mut store, &board, None, 0), None);
        for (at, status) in ["working", "blocked", "done", "idle", "unknown"]
            .into_iter()
            .enumerate()
        {
            let at = 100 * at as i64;
            assert_eq!(
                told(&mut store, &board, Some(status), at),
                says(status),
                "{status}"
            );
        }
        assert_eq!(told(&mut store, &board, None, 1000), None);
        assert_eq!(
            told(&mut store, &board, Some("working"), 1100),
            says("working")
        );
    }

    #[test]
    fn nothing_is_written_as_long_as_nothing_changes() {
        let (mut store, board, _) = at_work();
        // No agent was ever seen, and none is there.
        let before = store.own_writes();
        assert_eq!(told(&mut store, &board, None, 0), None);
        assert_eq!(store.own_writes(), before);

        told(&mut store, &board, Some("working"), 0);
        let first = store.copy_of_board(board.id).expect("copy");
        let before = store.own_writes();
        for now in [1, 60, 3600] {
            told(&mut store, &board, Some("working"), now);
        }
        assert_eq!(store.own_writes(), before);
        assert!(store.copy_of_board(board.id).expect("copy") == first);
    }

    #[test]
    fn an_agent_that_changes_all_the_time_makes_a_copy_every_ten_seconds() {
        let (mut store, board, _) = at_work();
        let mut copies = Vec::new();
        for now in 0..60 {
            let status = if now % 2 == 0 { "working" } else { "idle" };
            told(&mut store, &board, Some(status), now);
            let copy = store.copy_of_board(board.id).expect("copy");
            if copies.last() != Some(&copy) {
                copies.push(copy);
            }
        }
        assert!((5..=6).contains(&copies.len()), "{}", copies.len());

        // The last one is not lost, although no sync comes back for it.
        store
            .record_seen_agents(
                board.id,
                &listed("blocked"),
                crate::domain::DEFAULT_TEST_LIMIT,
            )
            .expect("record");
        assert_ne!(shown(&mut store, &board, 60), says("blocked"));
        assert_eq!(shown(&mut store, &board, 70), says("blocked"));
        // Nobody knows how long ago that was after the clock was set back.
        assert_eq!(told(&mut store, &board, Some("done"), -500), says("done"));
    }

    #[test]
    fn acceptances_are_shown_only_for_the_board_they_are_about() {
        let mut store = store();
        let board = board(&mut store);
        let other = store
            .get_or_create_board("other", "Other", None)
            .expect("a board");
        let mine = store
            .create_item(board.id, &new_item("mine", None), None)
            .expect("an item");
        let theirs = store
            .create_item(other.id, &new_item("theirs", None), None)
            .expect("an item");
        let rows = |store: &Store| -> Vec<(i64, u32, String)> {
            let mut stmt = store
                .conn
                .prepare("SELECT item_id, ahead, at FROM shown_acceptance ORDER BY item_id")
                .expect("prepare");
            let rows = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .expect("query");
            rows.collect::<rusqlite::Result<_>>().expect("rows")
        };

        // An earlier version wrote the acceptances of every board while it showed this one.
        store
            .conn
            .execute(
                "INSERT INTO shown_acceptance (item_id, ahead, at) VALUES (?1, 1, ?2)",
                params![theirs.id, at(0).to_string()],
            )
            .expect("a stale row");
        store
            .show_acceptances(board.id, &[(mine.id, 2), (theirs.id, 1)], at(10))
            .expect("show");
        assert_eq!(rows(&store), [(mine.id, 2, at(10).to_string())]);
        assert_eq!(
            store
                .shown_acceptances(board.id)
                .expect("shown")
                .get(&theirs.id),
            None
        );

        // Another board that is shared keeps its own row and is not written here.
        store.share_board(other.id, "b_other").expect("share");
        let other_row = (theirs.id, 3, at(20).to_string());
        store
            .conn
            .execute(
                "INSERT INTO shown_acceptance (item_id, ahead, at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(item_id) DO UPDATE SET ahead = excluded.ahead, at = excluded.at",
                params![other_row.0, other_row.1, other_row.2],
            )
            .expect("a row of the other board");
        let before = store.own_writes();
        store
            .show_acceptances(board.id, &[(mine.id, 2), (theirs.id, 4)], at(30))
            .expect("show");
        assert_eq!(rows(&store), [(mine.id, 2, at(10).to_string()), other_row]);
        assert_eq!(
            store.own_writes(),
            before,
            "nothing of the other board changed"
        );
    }

    /// There is another copy in any case, which would say that the agent of a blocked item works.
    #[test]
    fn what_comes_with_a_change_of_the_item_does_not_wait() {
        let (mut store, board, _) = at_work();
        told(&mut store, &board, Some("working"), 0);
        assert_eq!(told(&mut store, &board, Some("idle"), 1), says("working"));
        store
            .block_item(board.id, "S-1", None, None)
            .expect("block");
        assert_eq!(
            told(&mut store, &board, Some("blocked"), 2),
            says("blocked")
        );
        // That was about the last change.
        assert_eq!(
            told(&mut store, &board, Some("working"), 3),
            says("blocked")
        );
    }

    /// Nobody has to have looked in between, and the copy is right even before the next sync.
    #[test]
    fn nothing_is_left_of_an_agent_that_the_item_has_no_more() {
        type Change = fn(&mut Store, &Board);
        let changes: [(&str, Change); 5] = [
            ("unlinked", |store, board| {
                store.unlink_item(board.id, "S-1").expect("unlink");
            }),
            ("back to Ready", |store, board| {
                store
                    .move_item(board.id, "S-1", Status::Ready)
                    .expect("move");
            }),
            ("Done", |store, board| {
                for status in [Status::Review, Status::Done] {
                    store.move_item(board.id, "S-1", status).expect("move");
                }
            }),
            ("started again", |store, board| {
                store
                    .move_item(board.id, "S-1", Status::Ready)
                    .expect("move");
                // Herdr numbers its panes anew after a restart.
                start(store, board, "S-1");
            }),
            ("linked to another one", |store, board| {
                store
                    .link_item(board.id, "S-1", None, Some("w9:p2"), None, Some("dev"))
                    .expect("link");
            }),
        ];
        for (what, change) in changes {
            let (mut store, board, _) = at_work();
            assert_eq!(
                told(&mut store, &board, Some("working"), 0),
                says("working")
            );
            change(&mut store, &board);
            let copied = copy(&store, &board).shown_agent_statuses(board.id);
            assert_eq!(copied.expect("statuses"), HashMap::new(), "{what}");
            assert_eq!(shown(&mut store, &board, 1), None, "{what}");
            for table in ["seen_agent", "shown_agent"] {
                let rows = format!("SELECT COUNT(*) FROM {table}");
                let rows: i64 = store.conn.query_row(&rows, [], |row| row.get(0)).unwrap();
                assert_eq!(rows, 0, "{what}, {table}");
            }
        }
    }

    #[test]
    fn a_new_agent_is_shown_at_once() {
        let (mut store, board, _) = at_work();
        told(&mut store, &board, Some("idle"), 0);
        store
            .move_item(board.id, "S-1", Status::Ready)
            .expect("move");
        start(&mut store, &board, "S-1");
        assert_eq!(
            told(&mut store, &board, Some("working"), 1),
            says("working")
        );
    }

    #[test]
    fn a_session_says_nothing_about_the_agents_of_another_one() {
        let (mut store, board, id) = at_work();
        told(&mut store, &board, Some("working"), 0);
        // Seen from the other session, this one is where the agent is.
        link_in_session(&store, id, ELSEWHERE);
        store
            .conn
            .execute("UPDATE seen_agent SET herdr_socket = ?1", [ELSEWHERE])
            .expect("in the other session");
        // The agent in the same pane here is somebody else's.
        for agent in [Some("idle"), None] {
            assert_eq!(told(&mut store, &board, agent, 100), says("working"));
        }
        // An old link does not say where the agent is, and this session has none in the pane.
        link_in_session(&store, id, None);
        assert_eq!(told(&mut store, &board, None, 200), says("working"));

        let other = ELSEWHERE.expect("a socket");
        assert_eq!(store.sessions_of_seen_agents(board.id).unwrap(), [other]);
        store.record_ended_session(&this_server()).expect("record");
        assert_eq!(shown(&mut store, &board, 300), says("working"));
        store.record_ended_session(other).expect("record");
        assert_eq!(shown(&mut store, &board, 400), None);
        assert_eq!(store.sessions_of_seen_agents(board.id).unwrap(), [""; 0]);
    }

    #[test]
    fn an_agent_that_waits_for_checks_is_said_to_do_so() {
        let (mut store, board, id) = at_work();
        assert_eq!(told(&mut store, &board, Some("done"), 0), says("done"));
        let round = store.request_check_by_hand(board.id, "S-1", None);
        let round = round.expect("check");
        assert_eq!(shown(&mut store, &board, 1), says(AGENT_QUEUED));
        store.begin_check(round.id).expect("begin");
        assert_eq!(shown(&mut store, &board, 2), says(AGENT_CHECKING));
        // One that runs them itself is at work.
        assert_eq!(
            told(&mut store, &board, Some("working"), 100),
            says("working")
        );
        assert_eq!(
            told(&mut store, &board, Some("idle"), 200),
            says(AGENT_CHECKING)
        );
        let round = store.current_check(id).unwrap().expect("a round");
        assert!(store.interrupt_check(&round, "stopped").expect("end"));
        assert_eq!(shown(&mut store, &board, 201), says("idle"));
    }

    /// The copies do not have what it waits for, which is on this computer only.
    #[test]
    fn an_agent_that_waits_for_its_own_test_is_said_to_be_at_work() {
        let (mut store, board, _) = at_work();
        let test = store.new_item_test(board.id, "S-1").expect("ask");
        let test = test.expect("a test");
        store.begin_agent_test(test).expect("begin");
        for (now, rest) in [(0, "done"), (100, "idle")] {
            assert_eq!(told(&mut store, &board, Some(rest), now), says("working"));
        }
        assert_eq!(
            told(&mut store, &board, Some("blocked"), 200),
            says("blocked")
        );
        store.end_agent_test(test).expect("end");
        assert_eq!(told(&mut store, &board, Some("idle"), 300), says("idle"));
    }

    #[test]
    fn a_copy_has_the_places_in_the_check_queue() {
        let (mut store, board, id) = at_work();
        let round = store.request_check_by_hand(board.id, "S-1", None);
        let round = round.expect("check");
        let mut place = |ahead: Option<u32>, now: i64| {
            let mut round = store.current_check(id).unwrap().expect("a round");
            // Here, only the queue itself knows it.
            assert_eq!(round.ahead, None);
            round.ahead = ahead;
            store.show_places(&[round], at(now)).expect("show");
            let copy = copy(&store, &board);
            let round = copy.current_check(id).unwrap().expect("a round");
            assert_eq!(copy.current_checks(board.id).unwrap()[&id], round);
            round.ahead
        };
        assert_eq!(place(None, 0), None);
        assert_eq!(place(Some(3), 1), Some(3));
        assert_eq!(place(Some(2), 2), Some(3), "it is too soon");
        assert_eq!(place(Some(1), 11), Some(1));
        store.begin_check(round.id).expect("begin");
        let begun = copy(&store, &board).current_check(id).unwrap();
        assert_eq!(begun.expect("a round").ahead, None);
    }

    #[test]
    fn a_board_that_is_shared_again_begins_without_any() {
        let (mut store, board, _) = at_work();
        connect_as(&mut store, "mac");
        store.share_board(board.id, "b_1").expect("share");
        told(&mut store, &board, Some("working"), 0);
        // This repairs what the Hub does not know any more.
        store.share_board(board.id, "b_2").expect("share");
        assert_eq!(shown(&mut store, &board, 1), says("working"));
        store.unshare_board(board.id).expect("unshare");
        store.share_board(board.id, "b_3").expect("share");
        assert_eq!(shown(&mut store, &board, 2), None);
    }

    /// Also the copy that a Main Machine with an older version has made.
    #[test]
    fn an_older_database_has_no_states_and_gets_them() {
        let (mut store, board, _) = at_work();
        store
            .conn
            .execute_batch(
                "DROP TABLE seen_agent;
                 DROP TABLE shown_agent;
                 ALTER TABLE item_check DROP COLUMN shown_ahead;
                 ALTER TABLE item_check DROP COLUMN shown_ahead_at;
                 PRAGMA user_version = 66;",
            )
            .expect("as before");
        let old = copy(&store, &board);
        assert_eq!(old.shown_agent_statuses(board.id).unwrap(), HashMap::new());
        assert_eq!(old.current_checks(board.id).unwrap(), HashMap::new());

        migrations::migrate(&store.conn).expect("upgrade");
        let version = migrations::schema_version(&store.conn).expect("version");
        assert_eq!(version, migrations::SCHEMA_VERSION);
        assert_eq!(
            told(&mut store, &board, Some("working"), 0),
            says("working")
        );
    }
}
