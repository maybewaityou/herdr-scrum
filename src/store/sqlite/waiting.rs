//! Since when the agents of an item in Review are Waiting for Approval.
//!
//! In Progress, the status of the item says that about its Developer Agent. An item in Review keeps
//! its status, because everything that belongs to its visit there would end with it. So the round
//! of a Reviewer or Finalizer keeps the time, and the item that of its Developer Agent, wherever
//! that is. What follows from it is up to [`Item::column`].

use jiff::Timestamp;
use rusqlite::{OptionalExtension, Transaction, params};

use super::agents::{AgentStateUpdate, AgentSyncChange, round_on_this_server, this_server};
use super::dispatches::{NOT_RECEIVED, open_dispatch};
use super::error::StoreError;
use super::items::query_item;
use super::told_agents::follow_there;
use super::turns::{NEWS_FOR, mark_known};
use super::{Store, now_rfc3339, rfc3339};
use crate::domain::{
    AGENT_GONE, AgentRole, AgentStatus, AgentWait, BlockedBy, EventKind, EventPayload, Item,
    Message, Status, WaitPayload, is_waiting,
};

/// The rounds, what their agent does, and the columns with its name and pane.
const ROUNDS: [(&str, AgentRole, &str, &str); 2] = [
    (
        "item_review",
        AgentRole::Reviewer,
        "reviewer_agent",
        "reviewer_pane",
    ),
    ("item_finalize", AgentRole::Finalizer, "agent", "pane_id"),
];

/// SQL: every agent that is Waiting for Approval while its item is in Review, with the columns
/// `item_id`, `role`, `agent`, `since` and `machine`.
macro_rules! waits {
    () => {
        "SELECT r.item_id, 'reviewer' AS role, r.reviewer_agent AS agent,
                r.waiting_since AS since, NULL AS machine
         FROM item_review r WHERE r.state = 'pending' AND r.waiting_since IS NOT NULL
         UNION ALL
         SELECT f.item_id, 'finalizer', f.agent, f.waiting_since, NULL
         FROM item_finalize f WHERE f.state = 'pending' AND f.waiting_since IS NOT NULL
         UNION ALL
         SELECT w.id, 'developer', COALESCE(w.agent_name, w.pane_id), w.agent_waiting_since,
                (SELECT d.machine FROM dispatch d WHERE d.item_id = w.id AND d.ended_at IS NULL)
         FROM item w WHERE w.agent_waiting_since IS NOT NULL"
    };
}
pub(super) use waits;

/// An agent that is Waiting for Approval, and its item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingAgent {
    pub item_id: i64,
    pub key: String,
    pub title: String,
    pub wait: AgentWait,
}

/// An agent has begun or ceased to wait.
pub(super) struct WaitChange<'a> {
    pub role: AgentRole,
    pub agent: &'a str,
    /// The other Machine that it is on.
    pub machine: Option<&'a str>,
    pub waits: bool,
    /// What it does now, as Herdr calls it.
    pub agent_status: &'a str,
}

/// Put it into the history of `item`, which is as it was before. Returns what that means for the
/// column of the item; nothing if another agent of it waits as well.
///
/// The human is notified of the event that begins a wait, once, see [`Store::undecided_waits`].
pub(super) fn record_wait(
    tx: &Transaction<'_>,
    item: &Item,
    change: &WaitChange<'_>,
) -> Result<Option<AgentSyncChange>, StoreError> {
    let (kind, template) = match change.waits {
        true => (EventKind::AgentWaiting, change.role.waiting()),
        false => (EventKind::AgentWaitOver, change.role.wait_over()),
    };
    let now = query_item(tx, item.board_id, &item.key)?;
    let (from, to) = (item.column(), now.as_ref().unwrap_or(item).column());
    // For `agent_changes_after`, as in `follow_agent`.
    tx.execute(
        "INSERT INTO item_event (item_id, at, kind, note, payload_json)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            item.id,
            now_rfc3339(),
            kind.as_str(),
            Message::new(template, [change.agent.to_string()]).to_string(),
            EventPayload::Wait(WaitPayload {
                agent_status: change.agent_status.to_string(),
                role: change.role,
                from: from.as_str().to_string(),
                to: to.as_str().to_string(),
                machine: change.machine.map(str::to_string),
            })
            .to_json_for(kind),
        ],
    )?;
    Ok((from != to).then(|| AgentSyncChange {
        board_id: item.board_id,
        event_id: tx.last_insert_rowid(),
        key: item.key.clone(),
        from,
        to,
        agent_status: change.agent_status.to_string(),
        machine: change.machine.map(str::to_string),
        waiting: Some(change.role),
    }))
}

/// Record whether the Developer Agent of an item in Review waits. It writes only if that has
/// changed.
pub(super) fn developer_waits(
    tx: &Transaction<'_>,
    item: &Item,
    waits: bool,
    agent_status: &str,
    machine: Option<&str>,
) -> Result<Option<AgentSyncChange>, StoreError> {
    let changed = tx.execute(
        "UPDATE item SET agent_waiting_since = CASE WHEN ?2 THEN ?3 END
         WHERE id = ?1 AND (agent_waiting_since IS NOT NULL) <> ?2",
        params![item.id, waits, now_rfc3339()],
    )?;
    if changed == 0 {
        return Ok(None);
    }
    let agent = item.agent_name.as_deref().or(item.pane_id.as_deref());
    let change = WaitChange {
        role: AgentRole::Developer,
        agent: agent.unwrap_or("-"),
        machine,
        waits,
        agent_status,
    };
    record_wait(tx, item, &change)
}

/// A human has moved an item to Review, which was like `before`. If its agent was Waiting for
/// Approval, it still is, and they know of it.
///
/// An agent that hands in its work does not wait any more, whatever was seen last.
pub(super) fn waits_after_move(tx: &Transaction<'_>, before: &Item) -> Result<(), StoreError> {
    let Some(item) = query_item(tx, before.board_id, &before.key)? else {
        return Ok(());
    };
    if item.status != Status::Review || before.status == Status::Review {
        return Ok(());
    }
    if before.blocked_by != Some(BlockedBy::Agent) {
        return follow_there(tx, &item);
    }
    let dispatch = open_dispatch(tx, item.id)?;
    let machine = dispatch.as_ref().map(|dispatch| dispatch.machine.as_str());
    let status = AgentStatus::Blocked;
    if let Some(change) = developer_waits(tx, &item, true, status.as_str(), machine)? {
        mark_known(tx, change.event_id)?;
    }
    Ok(())
}

/// Whether the Developer Agent of an item that is In Progress has waited since before that: a
/// human took the item out of Review meanwhile, and nobody has seen the agent work since then.
pub(super) fn has_waited_before(tx: &Transaction<'_>, item: &Item) -> Result<bool, StoreError> {
    if !item.awaiting_agent_work {
        return Ok(false);
    }
    // The last event is the move.
    let before = tx
        .query_row(
            "SELECT kind FROM item_event
             WHERE item_id = ?1
               AND (to_status IS NOT NULL OR json_extract(payload_json, '$.role') = ?2)
             ORDER BY id DESC LIMIT 1 OFFSET 1",
            params![item.id, AgentRole::Developer.as_str()],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    Ok(before.as_deref() == Some(EventKind::AgentWaiting.as_str()))
}

impl Store {
    /// Take down which Reviewers and Finalizers of this Herdr session have begun
    /// or ceased to be Waiting for Approval. It writes only if one has.
    ///
    /// The Developer Agents are among the items that follow their agents, see
    /// [`Self::apply_agent_states`].
    pub fn record_waiting_agents(
        &mut self,
        board_id: i64,
        live: &[AgentStateUpdate],
    ) -> Result<Vec<AgentSyncChange>, StoreError> {
        let here = round_on_this_server("r.herdr_socket");
        let mut news = Vec::new();
        for (table, role, name, pane) in ROUNDS {
            let mut stmt = self.conn.prepare(&format!(
                "SELECT r.id, i.key, r.{name}, r.{pane}, r.waiting_since IS NOT NULL
                 FROM {table} r JOIN item i ON i.id = r.item_id
                 WHERE i.board_id = ?1 AND r.state = 'pending' AND {here}"
            ))?;
            let rows = stmt.query_map(params![board_id, this_server()], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, bool>(4)?,
                ))
            })?;
            for row in rows {
                let (id, key, name, pane, waited) = row?;
                let agent = live.iter().find(|agent| agent.is(pane.as_deref(), &name));
                let status = agent.map(|agent| &agent.status);
                if let Some(waits) = is_waiting(status).filter(|waits| *waits != waited) {
                    let status = status.map_or(AGENT_GONE, AgentStatus::as_str).to_string();
                    news.push((table, role, id, key, name, waits, status));
                }
            }
        }
        if news.is_empty() {
            return Ok(Vec::new());
        }

        let tx = self.write_tx()?;
        let mut changes = Vec::new();
        for (table, role, id, key, name, waits, status) in &news {
            let Some(item) = query_item(&tx, board_id, key)? else {
                continue;
            };
            // Its verdict may have come meanwhile.
            let changed = tx.execute(
                &format!(
                    "UPDATE {table} SET waiting_since = ?1 WHERE id = ?2 AND state = 'pending'"
                ),
                params![waits.then(now_rfc3339), id],
            )?;
            if changed == 0 {
                continue;
            }
            let change = WaitChange {
                role: *role,
                agent: name,
                machine: None,
                waits: *waits,
                agent_status: status,
            };
            changes.extend(record_wait(&tx, &item, &change)?);
        }
        tx.commit()?;
        Ok(changes)
    }

    /// The agents that are Waiting for Approval while their items are in Review, in whichever
    /// Herdr session or at whichever Machine. As for the other reasons to notify the human, one
    /// of an item that was dispatched to this computer is not among them.
    pub fn waiting_agents(&self, board_id: i64) -> Result<Vec<WaitingAgent>, StoreError> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT i.id, i.key, i.title, w.role, w.agent, w.since, w.machine
             FROM ({}) w JOIN item i ON i.id = w.item_id
             WHERE i.board_id = ?1 AND i.archived_at IS NULL AND i.status = 'review'
               AND {NOT_RECEIVED}
             ORDER BY w.since, i.id",
            waits!()
        ))?;
        let mut rows = stmt.query([board_id])?;
        let mut waiting = Vec::new();
        while let Some(row) = rows.next()? {
            let role: String = row.get(3)?;
            let Some(role) = AgentRole::parse(&role) else {
                continue;
            };
            waiting.push(WaitingAgent {
                item_id: row.get(0)?,
                key: row.get(1)?,
                title: row.get(2)?,
                wait: AgentWait {
                    role,
                    agent: row.get(4)?,
                    since: row.get(5)?,
                    machine: row.get(6)?,
                },
            });
        }
        Ok(waiting)
    }

    /// Those of them that are news which nobody has notified the human of yet, each with the
    /// event that [`Self::claim_announcement`] is about.
    pub fn undecided_waits(&self, board_id: i64) -> Result<Vec<(i64, WaitingAgent)>, StoreError> {
        let since = rfc3339(Timestamp::now() - NEWS_FOR);
        let mut undecided = Vec::new();
        for agent in self.waiting_agents(board_id)? {
            let event: Option<i64> = self
                .conn
                .query_row(
                    "SELECT id FROM (
                       SELECT id, at, announced_at FROM item_event
                       WHERE item_id = ?1 AND kind = 'agent_waiting'
                         AND json_extract(payload_json, '$.role') = ?2
                       ORDER BY id DESC LIMIT 1)
                     WHERE announced_at IS NULL AND at >= ?3",
                    params![agent.item_id, agent.wait.role.as_str(), since],
                    |row| row.get(0),
                )
                .optional()?;
            undecided.extend(event.map(|event| (event, agent)));
        }
        Ok(undecided)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{Automation, Board, ReviewVerdict};
    use crate::store::EntryVerdicts;
    use crate::store::migrations;
    use crate::store::sqlite::test_support::*;

    fn seen(pane: &str, status: &str) -> [AgentStateUpdate; 1] {
        [AgentStateUpdate {
            pane_id: Some(pane.to_string()),
            agent_name: None,
            status: AgentStatus::parse(status),
        }]
    }

    /// The panes of the agents that an item in Review may have.
    const AGENTS: [(AgentRole, &str); 3] = [
        (AgentRole::Developer, "w9:p1"),
        (AgentRole::Reviewer, "w10:p1"),
        (AgentRole::Finalizer, "w20:p1"),
    ];

    /// An item in Review that these agents are at work on, long enough for a stop to count.
    fn reviewed_by(store: &mut Store, board: &Board, role: AgentRole) -> Item {
        let item = item_in_review(store, board.id, "work");
        match role {
            AgentRole::Developer => {}
            AgentRole::Reviewer => drop(start_test_review(store, board.id, &item.key)),
            AgentRole::Finalizer => drop(start_test_finalize(store, board.id, &item.key)),
        }
        let age = "UPDATE item SET updated_at = '2026-01-01T00:00:00Z'";
        store.conn.execute(age, []).expect("age");
        now(store, board, &item)
    }

    fn now(store: &Store, board: &Board, item: &Item) -> Item {
        let now = store.get_item(board.id, &item.key).expect("look up");
        now.expect("the item")
    }

    /// What a sync does while the only agent in Herdr is this one, or none is.
    fn sync(store: &mut Store, board: &Board, agent: Option<(&str, &str)>) -> Vec<AgentSyncChange> {
        let live = agent.map(|(pane, status)| seen(pane, status));
        let live = live.as_ref().map_or(&[][..], |live| live);
        let mut changes = store.apply_agent_states(board.id, live).expect("sync");
        changes.extend(store.record_waiting_agents(board.id, live).expect("sync"));
        changes
    }

    /// Everything about the items and their rounds, apart from when an agent began to wait.
    fn records(store: &Store) -> Vec<String> {
        let mut records = Vec::new();
        for table in [
            "item",
            "item_review",
            "item_finalize",
            "item_check",
            "auto_review",
        ] {
            let mut stmt = store
                .conn
                .prepare(&format!("SELECT * FROM {table} ORDER BY id"))
                .expect("read");
            let names: Vec<String> = stmt.column_names().map(|it| it.to_string()).collect();
            let mut rows = stmt.query([]).expect("read");
            while let Some(row) = rows.next().expect("a row") {
                for (column, name) in names.iter().enumerate() {
                    if !name.ends_with("waiting_since") {
                        let value = row.get_ref(column).expect("a value");
                        records.push(format!("{table}.{name}: {value:?}"));
                    }
                }
            }
        }
        records
    }

    fn kinds(store: &Store, item: &Item) -> Vec<String> {
        let mut stmt = store
            .conn
            .prepare("SELECT kind FROM item_event WHERE item_id = ?1 ORDER BY id")
            .expect("read");
        let kinds = stmt.query_map([item.id], |row| row.get(0)).expect("read");
        kinds.collect::<rusqlite::Result<_>>().expect("kinds")
    }

    /// The events that the human has yet to be notified of.
    fn news(store: &Store, board: &Board) -> Vec<(String, AgentRole)> {
        let waits = store.undecided_waits(board.id).expect("waits");
        let news = waits
            .into_iter()
            .map(|(_, agent)| (agent.key, agent.wait.role));
        news.collect()
    }

    #[test]
    fn an_item_in_review_is_in_blocked_while_one_of_its_agents_waits() {
        for (role, pane) in AGENTS {
            let mut store = store();
            let board = board(&mut store);
            let item = reviewed_by(&mut store, &board, role);
            let before = records(&store);
            assert_eq!(item.column(), Status::Review);

            // However it goes on: it works again, has ended its turn, or is gone.
            for after in [Some("working"), Some("done"), Some("idle"), None] {
                let changes = sync(&mut store, &board, Some((pane, "blocked")));
                let waiting = now(&store, &board, &item);
                assert_eq!(waiting.column(), Status::Blocked, "{role:?}");
                assert_eq!(waiting.agent_wait().map(|wait| wait.role), Some(role));
                let step = (changes[0].from, changes[0].to, changes[0].waiting);
                assert_eq!(step, (Status::Review, Status::Blocked, Some(role)));
                assert_eq!(changes.len(), 1);
                assert_eq!(
                    records(&store),
                    before,
                    "{role:?}: nothing else has changed"
                );
                assert_eq!(sync(&mut store, &board, Some((pane, "blocked"))), []);
                assert_eq!(sync(&mut store, &board, Some((pane, "thinking"))), []);

                let changes = sync(&mut store, &board, after.map(|status| (pane, status)));
                let step = (changes[0].from, changes[0].to, changes[0].waiting);
                assert_eq!(step, (Status::Blocked, Status::Review, Some(role)));
                let back = now(&store, &board, &item);
                assert_eq!((back.column(), back.agent_wait()), (Status::Review, None));
                assert_eq!(records(&store), before, "{role:?} {after:?}");
            }
        }
    }

    #[test]
    fn a_result_ends_the_wait_of_the_agent_that_it_comes_from() {
        for (role, pane) in AGENTS {
            let mut store = store();
            let board = board(&mut store);
            let item = reviewed_by(&mut store, &board, role);
            sync(&mut store, &board, Some((pane, "blocked")));
            assert_eq!(now(&store, &board, &item).column(), Status::Blocked);

            let column = match role {
                AgentRole::Developer => {
                    let caller = Some(pane);
                    let report = store.report_completion(board.id, &item.key, "done", caller);
                    report.expect("report").column()
                }
                AgentRole::Reviewer => {
                    let (approved, token) = (ReviewVerdict::Approved, "secret-token");
                    let entries = EntryVerdicts::default();
                    let id = board.id;
                    let verdict =
                        store.finish_review(id, &item.key, approved, None, token, false, entries);
                    verdict.expect("verdict").item.column()
                }
                AgentRole::Finalizer => {
                    let merged = store.finish_finalize(
                        board.id,
                        &item.key,
                        "finalize-token",
                        Some("abc"),
                        None,
                    );
                    merged.expect("merge").item.column()
                }
            };
            let expected = match role {
                AgentRole::Finalizer => Status::Done,
                _ => Status::Review,
            };
            assert_eq!(column, expected, "{role:?}");
            assert!(store.waiting_agents(board.id).unwrap().is_empty());
            assert_eq!(news(&store, &board), []);
        }
    }

    #[test]
    fn of_several_agents_the_one_counts_that_has_waited_for_the_longest() {
        let mut store = store();
        let board = board(&mut store);
        let item = reviewed_by(&mut store, &board, AgentRole::Reviewer);
        let [developer, reviewer] = ["w9:p1", "w10:p1"].map(|pane| {
            let [agent] = seen(pane, "blocked");
            agent
        });
        let both = [developer, reviewer];
        store.record_waiting_agents(board.id, &both).unwrap();
        let earlier = "UPDATE item_review SET waiting_since = '2026-01-01T00:00:00Z'";
        store.conn.execute(earlier, []).unwrap();
        // The item is in Blocked already, so that is no change to tell anybody about.
        assert_eq!(store.apply_agent_states(board.id, &both).unwrap(), []);
        let role = |store: &Store| {
            let item = now(store, &board, &item);
            item.agent_wait().map(|wait| wait.role)
        };
        assert_eq!(role(&store), Some(AgentRole::Reviewer));
        // But each of them has a question.
        assert_eq!(news(&store, &board).len(), 2);

        let changes = sync(&mut store, &board, Some(("w9:p1", "blocked")));
        assert_eq!(changes, [], "the other one still waits");
        assert_eq!(role(&store), Some(AgentRole::Developer));
        let changes = sync(&mut store, &board, None);
        assert_eq!(changes.len(), 1);
        assert_eq!(role(&store), None);
    }

    /// What a human declares is a change of the status, which only they or the agent take back.
    #[test]
    fn a_declared_block_lasts_whatever_the_agents_do() {
        for (role, pane) in AGENTS {
            let mut store = store();
            let board = board(&mut store);
            let item = reviewed_by(&mut store, &board, role);
            sync(&mut store, &board, Some((pane, "blocked")));
            let blocked = store.block_item(board.id, &item.key, Some("no key"), None);
            let blocked = blocked.expect("block");
            assert_eq!(blocked.status, Status::Blocked);
            assert_eq!(blocked.agent_wait(), None);
            for status in ["working", "blocked", "done"] {
                sync(&mut store, &board, Some((pane, status)));
                let item = now(&store, &board, &item);
                assert_eq!(item.status, Status::Blocked, "{role:?} {status}");
                assert_eq!(item.blocked_by, Some(BlockedBy::Human), "{role:?} {status}");
            }
        }
    }

    #[test]
    fn only_the_answer_to_its_agent_unblocks_an_item_in_review() {
        let mut store = store();
        let board = board(&mut store);
        let item = reviewed_by(&mut store, &board, AgentRole::Reviewer);
        sync(&mut store, &board, Some(("w10:p1", "blocked")));
        let refused = store.unblock_item(board.id, &item.key, None, None);
        assert!(
            matches!(&refused, Err(StoreError::AgentWaits { role, .. })
                     if *role == AgentRole::Reviewer),
            "{refused:?}"
        );
        assert_eq!(now(&store, &board, &item).status, Status::Review);
    }

    #[test]
    fn every_wait_is_news_once() {
        for (role, pane) in AGENTS {
            let mut store = store();
            let board = board(&mut store);
            let item = reviewed_by(&mut store, &board, role);
            for _ in 0..2 {
                sync(&mut store, &board, Some((pane, "working")));
                assert_eq!(news(&store, &board), []);
                sync(&mut store, &board, Some((pane, "blocked")));
                assert_eq!(news(&store, &board), [(item.key.clone(), role)]);
                let (event, _) = store.undecided_waits(board.id).unwrap().remove(0);
                assert!(store.claim_announcement(event).unwrap());
                sync(&mut store, &board, Some((pane, "blocked")));
                assert_eq!(news(&store, &board), []);
            }
        }
    }

    /// A human who moves the item knows that its agent waits, and that does not end it.
    #[test]
    fn a_wait_goes_on_when_a_human_moves_the_item() {
        let mut store = store();
        let board = board(&mut store);
        let item = reviewed_by(&mut store, &board, AgentRole::Developer);
        let waits = Some(("w9:p1", "blocked"));
        sync(&mut store, &board, waits);
        let (event, _) = store.undecided_waits(board.id).unwrap().remove(0);
        assert!(store.claim_announcement(event).unwrap());
        let by = Automation::default();
        let untold = |store: &Store| {
            let turns = store.undecided_turns(board.id, by).unwrap();
            let turns = turns.iter().filter(|event| event.reason(by).is_some());
            turns.count() + news(store, &board).len()
        };
        let moved = |store: &mut Store, to| {
            let moved = store.move_item(board.id, &item.key, to);
            let moved = moved.expect("move");
            sync(store, &board, waits);
            (moved.column(), now(store, &board, &item).column())
        };

        let to_work = moved(&mut store, Status::InProgress);
        assert_eq!(to_work, (Status::InProgress, Status::Blocked));
        assert_eq!(now(&store, &board, &item).status, Status::Blocked);
        assert_eq!(untold(&store), 0);
        let back = moved(&mut store, Status::Review);
        assert_eq!(back, (Status::Blocked, Status::Blocked));
        assert_eq!(now(&store, &board, &item).status, Status::Review);
        assert_eq!(untold(&store), 0);

        // The next question is another one, wherever the item is.
        moved(&mut store, Status::InProgress);
        for _ in 0..2 {
            sync(&mut store, &board, Some(("w9:p1", "working")));
            assert_eq!(now(&store, &board, &item).column(), Status::InProgress);
            sync(&mut store, &board, waits);
            assert_eq!(untold(&store), 1);
        }
        assert_eq!(
            kinds(&store, &item)
                .iter()
                .filter(|kind| *kind == "agent_waiting")
                .count(),
            2
        );
    }

    /// An agent that has reported does not wait, although nobody has seen it go on.
    #[test]
    fn a_report_leaves_no_wait_behind() {
        let mut store = store();
        let board = board(&mut store);
        let item = reviewed_by(&mut store, &board, AgentRole::Developer);
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .unwrap();
        sync(&mut store, &board, Some(("w9:p1", "blocked")));
        assert_eq!(now(&store, &board, &item).status, Status::Blocked);
        let report = store.report_completion(board.id, &item.key, "done", Some("w9:p1"));
        assert_eq!(report.expect("report").column(), Status::Review);
        assert!(!kinds(&store, &item).contains(&"agent_waiting".to_string()));
    }

    #[test]
    fn the_wait_of_an_agent_ends_with_its_link() {
        let mut store = store();
        let board = board(&mut store);
        let item = reviewed_by(&mut store, &board, AgentRole::Developer);
        for unlink in [false, true] {
            sync(&mut store, &board, Some(("w9:p1", "blocked")));
            assert_eq!(now(&store, &board, &item).column(), Status::Blocked);
            let agent = |pane| (Some("w9"), Some(pane), None, Some("scrum-s-1"));
            let link = |store: &mut Store, (workspace, pane, tab, name)| {
                let linked = store.link_item(board.id, &item.key, workspace, pane, tab, name);
                linked.expect("link").column()
            };
            if unlink {
                let unlinked = store.unlink_item(board.id, &item.key).expect("unlink");
                assert_eq!(unlinked.column(), Status::Review);
            } else {
                assert_eq!(link(&mut store, agent("w9:p7")), Status::Review);
                link(&mut store, agent("w9:p1"));
            }
        }
    }

    /// A version before this one has recorded what the agents at other Machines say, and these
    /// do not repeat it.
    #[test]
    fn an_upgrade_takes_over_who_waits_at_another_machine() {
        let mut store = store();
        let board = board(&mut store);
        let dispatch = dispatched_to_mini(&mut store, &board);
        let key = dispatch.key.clone();
        store.move_item(board.id, &key, Status::Review).unwrap();
        for (status, column) in [("working", Status::Review), ("blocked", Status::Blocked)] {
            let as_before = format!(
                "UPDATE dispatch SET agent_status = '{status}',
                                     agent_status_at = '2026-12-01T10:00:00.5Z';
                 ALTER TABLE item DROP COLUMN agent_waiting_since;
                 PRAGMA user_version = 60;"
            );
            store.conn.execute_batch(&as_before).expect("an old one");
            migrations::migrate(&store.conn).expect("upgrade");
            let item = store.get_item(board.id, &key).unwrap().unwrap();
            assert_eq!(item.column(), column, "{status}");
            if let Some(wait) = item.agent_wait() {
                assert_eq!(wait.since, "2026-12-01T10:00:00Z");
                assert_eq!(wait.machine.as_deref(), Some("mini"));
            }
        }
        // It has waited since before the upgrade, so nobody is notified of it.
        assert_eq!(news(&store, &board), []);
    }

    #[test]
    fn a_wait_lasts_until_the_agent_goes_on() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let other = Store::open(&path).expect("another process");
        let board = board(&mut store);
        let reviewed = item_in_review(&mut store, board.id, "one");
        start_test_review(&mut store, board.id, &reviewed.key);
        let merged = item_in_review(&mut store, board.id, "two");
        start_test_finalize(&mut store, board.id, &merged.key);

        for (pane, role, key) in [
            ("w10:p1", "reviewer", &reviewed.key),
            ("w20:p1", "finalizer", &merged.key),
        ] {
            let mut record = |status| {
                let before = other.data_version().unwrap();
                store
                    .record_waiting_agents(board.id, &seen(pane, status))
                    .expect("record");
                let waiting = store.waiting_agents(board.id).expect("waiting");
                (waiting, other.data_version().unwrap() != before)
            };
            assert_eq!(record("working"), (vec![], false));
            let (waiting, written) = record("blocked");
            assert_eq!(
                (waiting[0].wait.role.as_str(), &waiting[0].key),
                (role, key)
            );
            assert!(written);
            // No sync writes anything while it lasts.
            assert_eq!(record("blocked"), (waiting.clone(), false));
            assert_eq!(record("unknown"), (waiting, false));
            assert_eq!(record("working"), (vec![], true));
        }
    }

    #[test]
    fn a_round_that_is_over_or_belongs_to_another_session_does_not_wait() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "work");
        start_test_review(&mut store, board.id, &item.key);
        run_in_another_session(&store, item.id);
        let record = |store: &mut Store| {
            store
                .record_waiting_agents(board.id, &seen("w10:p1", "blocked"))
                .expect("record");
            store.waiting_agents(board.id).expect("waiting").len()
        };
        assert_eq!(record(&mut store), 0, "that pane is somebody else's");
        // It counts where the Reviewer is, not the item.
        rounds_in_session(&store, item.id, Some(&this_server()));
        assert_eq!(record(&mut store), 1);
        store
            .cancel_review(board.id, &item.key, None, None)
            .expect("cancel");
        assert_eq!(record(&mut store), 0);
    }
}
