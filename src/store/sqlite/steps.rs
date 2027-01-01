//! The Steps that Developer Agents report while they work on their items.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::Store;
use super::agent_tests::supersede_item_tests;
use super::agents::{end_approval_wait, has_got_approval};
use super::error::StoreError;
use super::items::query_item;
use crate::domain::{Item, Status, Steps};

/// Whether the Steps of an item belong to an earlier round of work once it goes from one status
/// to the other. An Impediment only interrupts a round.
pub(super) fn ends_steps(from: Status, to: Status) -> bool {
    match to {
        Status::Backlog | Status::Ready => true,
        Status::InProgress => from != Status::Blocked,
        Status::Blocked | Status::Review | Status::Done | Status::Cancelled => false,
    }
}

/// Forget the Steps of an item, whose next round of work begins without any.
pub(super) fn forget_steps(conn: &Connection, item_id: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM item_steps WHERE item_id = ?1", [item_id])?;
    Ok(())
}

/// Forget what the agent of an item on this computer has said in its round of work, now that the
/// next one begins: its Steps, and which tests it waits for.
pub(super) fn end_round(conn: &Connection, item_id: i64) -> rusqlite::Result<()> {
    forget_steps(conn, item_id)?;
    supersede_item_tests(conn, item_id)
}

/// Take them down in the place of those before.
pub(super) fn put_steps(conn: &Connection, item_id: i64, steps: Steps) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO item_steps (item_id, done, total) VALUES (?1, ?2, ?3)
         ON CONFLICT(item_id) DO UPDATE SET done = excluded.done, total = excluded.total",
        params![item_id, steps.done, steps.total],
    )?;
    Ok(())
}

/// See [`Store::steps_of_item`].
pub(super) fn steps_of(conn: &Connection, item_id: i64) -> Result<Option<Steps>, StoreError> {
    let steps = "SELECT done, total FROM item_steps WHERE item_id = ?1";
    let mut stmt = conn.prepare_cached(steps)?;
    Ok(stmt.query_row([item_id], map_steps).optional()?)
}

fn map_steps(row: &Row<'_>) -> rusqlite::Result<Steps> {
    Ok(Steps {
        done: row.get("done")?,
        total: row.get("total")?,
    })
}

impl Store {
    /// Take down how far the agent of an item In Progress says that it has come, in the place of
    /// what it has said before.
    ///
    /// The history does not have it, because an agent says so many times. It is no update of the
    /// item either: an agent that stops right afterwards would then count as one that has yet to
    /// begin, see [`AGENT_SETTLE_GRACE_SECS`](crate::domain::agent_sync::AGENT_SETTLE_GRACE_SECS).
    ///
    /// `caller_pane` is the Herdr pane the request comes from. If the item is Blocked because its
    /// own agent had to get approval for this, it goes back to In Progress first, as the returned
    /// item says.
    pub fn report_steps(
        &mut self,
        board_id: i64,
        key: &str,
        steps: Steps,
        caller_pane: Option<&str>,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let mut item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if item.archived_at.is_some() {
            return Err(StoreError::ItemArchived(item.key));
        }
        if has_got_approval(&item, caller_pane) {
            end_approval_wait(&tx, &mut item)?;
        }
        if item.status != Status::InProgress {
            let (status, key) = (item.column(), item.key);
            return Err(StoreError::StepsOutsideInProgress { key, status });
        }
        put_steps(&tx, item.id, steps)?;
        tx.commit()?;
        Ok(item)
    }

    /// The Steps of the items of a board, by the id of the item. Those whose agent has reported
    /// none in this round of work are not among them.
    pub fn steps(&self, board_id: i64) -> Result<HashMap<i64, Steps>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT s.item_id, s.done, s.total
             FROM item_steps s JOIN item i ON i.id = s.item_id
             WHERE i.board_id = ?1",
        )?;
        let rows = stmt.query_map([board_id], |row| Ok((row.get(0)?, map_steps(row)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The same for one item.
    pub fn steps_of_item(&self, item_id: i64) -> Result<Option<Steps>, StoreError> {
        steps_of(&self.conn, item_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{AGENT_WORKING, AgentStatus, BlockedBy, EventKind, ReworkBy};
    use crate::store::migrations;
    use crate::store::sqlite::delete_board::tests::{board_with_everything, contents};
    use crate::store::sqlite::test_support::*;
    use crate::store::{AgentStateUpdate, NewAgentLink, NewQueuedStart, NewRework};

    const STEPS: Steps = Steps { done: 2, total: 5 };

    const AGENT: NewAgentLink<'_> = NewAgentLink {
        workspace_id: "w9",
        tab_id: None,
        pane_id: "w9:p1",
        agent_name: "scrum-s-1",
        kind: "claude",
        agent_session: None,
    };

    /// A board whose S-1 is In Progress with an agent that has reported [`STEPS`].
    fn at_work() -> (Store, i64, Item) {
        let mut store = store();
        let board = board(&mut store).id;
        let sprint = store.start_sprint(board, "s1", 7, None).expect("a sprint");
        let item = store.create_item(board, &new_item("work", Some(2)), Some(sprint.id));
        let key = item.expect("an item").key;
        store.move_item(board, &key, Status::Ready).expect("ready");
        let started = store.start_item_link(board, &key, "w9", "w9:p1", None, "scrum-s-1");
        let item = started.expect("start");
        store
            .report_steps(board, &key, STEPS, None)
            .expect("report");
        assert_eq!(steps(&store, &item), Some(STEPS));
        (store, board, item)
    }

    fn steps(store: &Store, item: &Item) -> Option<Steps> {
        let steps = store.steps_of_item(item.id).expect("the steps");
        let all = store.steps(item.board_id).expect("the steps of the board");
        assert_eq!(all.get(&item.id).copied(), steps);
        steps
    }

    /// As if a round had ended without anybody noticing.
    fn leave_steps(store: &Store, item: &Item) {
        let leave = "INSERT INTO item_steps VALUES (?1, 2, 5)";
        store.conn.execute(leave, [item.id]).expect("steps");
    }

    #[test]
    fn the_last_report_counts_and_the_item_stays_as_it_is() {
        let (mut store, board, item) = at_work();
        let before = store.events_for_item(item.id).expect("history").len();
        let updated = "UPDATE item SET updated_at = '2026-12-01T00:00:00Z'";
        store.conn.execute(updated, []).expect("long ago");
        for (done, total) in [(3, 5), (3, 8), (0, 2), (99, 99)] {
            let next = Steps { done, total };
            store
                .report_steps(board, "S-1", next, None)
                .expect("report");
            assert_eq!(steps(&store, &item), Some(next));
        }
        let after = store.events_for_item(item.id).expect("history").len();
        assert_eq!(after, before);
        let item = store.get_item(board, "S-1").expect("look up");
        assert_eq!(item.expect("S-1").updated_at, "2026-12-01T00:00:00Z");
    }

    #[test]
    fn only_an_item_in_progress_gets_steps() {
        let (mut store, board, item) = at_work();
        let next = Steps { done: 3, total: 5 };
        // Neither for a human nor for its own agent.
        let refused = |store: &mut Store, key: &str| {
            let [human, agent] = [None, Some("w9:p1")].map(|caller| {
                let refused = store.report_steps(board, key, next, caller);
                refused.expect_err("not in progress").to_string()
            });
            assert_eq!(human, agent);
            human
        };
        for (status, label) in [(Status::Review, "Review"), (Status::Done, "Done")] {
            store.move_item(board, "S-1", status).expect("move");
            assert_eq!(
                refused(&mut store, "S-1"),
                format!("S-1 is {label}; steps can only be reported while an item is In Progress")
            );
            assert_eq!(steps(&store, &item), Some(STEPS));
        }
        store.move_item(board, "S-1", Status::InProgress).unwrap();
        store.block_item(board, "S-1", None, None).expect("block");
        assert!(refused(&mut store, "S-1").starts_with("S-1 is Blocked; "));
        store.unblock_item(board, "S-1", None, None).expect("go on");
        store.archive_item(board, "S-1").expect("archive");
        assert!(refused(&mut store, "S-1").contains("archived"));

        let other = store.create_item(board, &new_item("new", None), None);
        let other = other.expect("item");
        assert!(refused(&mut store, &other.key).starts_with("S-2 is Backlog; "));
        store.move_item(board, &other.key, Status::Ready).unwrap();
        assert!(refused(&mut store, &other.key).starts_with("S-2 is Ready; "));
        assert_eq!(steps(&store, &other), None);
        assert_eq!(refused(&mut store, "S-9"), "item not found: S-9");
    }

    /// The agent had to ask before it could run the command, so a sync has blocked the item.
    #[test]
    fn an_agent_that_got_the_approval_for_it_is_not_refused() {
        let (mut store, board, item) = at_work();
        let update = AgentStateUpdate {
            pane_id: Some("w9:p1".to_string()),
            agent_name: Some("scrum-s-1".to_string()),
            status: AgentStatus::Blocked,
        };
        store.apply_agent_states(board, &[update]).expect("sync");
        let state = |store: &Store| {
            let item = store.get_item(board, "S-1").expect("look up").expect("S-1");
            let history = store.events_for_item(item.id).expect("history");
            (item.status, item.blocked_by, history.len())
        };
        let (status, blocked_by, before) = state(&store);
        assert_eq!(
            (status, blocked_by),
            (Status::Blocked, Some(BlockedBy::Agent))
        );

        let next = Steps { done: 3, total: 5 };
        for caller in [None, Some("w9:p2")] {
            let refused = store.report_steps(board, "S-1", next, caller);
            let refused = refused.expect_err("somebody else").to_string();
            assert!(refused.starts_with("S-1 is Blocked; "), "{refused}");
            assert_eq!(state(&store), (status, blocked_by, before), "{caller:?}");
            assert_eq!(steps(&store, &item), Some(STEPS), "{caller:?}");
        }

        for next in [next, Steps { done: 4, total: 5 }] {
            let reported = store.report_steps(board, "S-1", next, Some("w9:p1"));
            assert_eq!(reported.expect("report").status, Status::InProgress);
            assert_eq!(steps(&store, &item), Some(next));
            // Only the first report changes the status.
            assert_eq!(state(&store), (Status::InProgress, None, before + 1));
        }
        let history = store.events_for_item(item.id).expect("history");
        let last = history.last().expect("an event");
        assert_eq!(last.kind, EventKind::AgentSync.as_str());
        assert_eq!(last.from_status, Some(Status::Blocked));
        assert_eq!(last.to_status, Some(Status::InProgress));
        assert_eq!(last.note.as_deref(), Some(AGENT_WORKING));
    }

    #[test]
    fn a_start_begins_without_steps() {
        let (mut store, board, item) = at_work();
        store.move_item(board, "S-1", Status::Ready).expect("ready");
        assert_eq!(steps(&store, &item), None, "back to Ready");

        leave_steps(&store, &item);
        let started = store.start_item_link(board, "S-1", "w9", "w9:p1", None, "scrum-s-1");
        started.expect("start by hand");
        assert_eq!(steps(&store, &item), None, "started by hand");

        store.move_item(board, "S-1", Status::Ready).expect("ready");
        let request = NewQueuedStart {
            agent: "claude",
            agent_args: None,
            limit: None,
        };
        let queued = store.queue_starts(board, &["S-1".to_string()], request);
        let turn = &queued.expect("queue")[0].1;
        assert!(turn.is_starting());
        leave_steps(&store, &item);
        let started = store.start_queued_item(board, "S-1", AGENT, turn.id);
        started.expect("start from the queue");
        assert_eq!(steps(&store, &item), None, "started from the queue");

        // Somebody claims it with `item move`.
        store.move_item(board, "S-1", Status::Ready).expect("ready");
        leave_steps(&store, &item);
        store.move_item(board, "S-1", Status::InProgress).unwrap();
        assert_eq!(steps(&store, &item), None, "claimed");
    }

    #[test]
    fn a_rework_and_a_reopened_item_begin_without_steps() {
        for new_agent in [None, Some(AGENT)] {
            for by in [ReworkBy::Human, ReworkBy::AutomaticReview] {
                let (mut store, board, item) = at_work();
                store.move_item(board, "S-1", Status::Review).unwrap();
                assert_eq!(steps(&store, &item), Some(STEPS), "of the round in Review");
                let rework = NewRework {
                    by,
                    reason: "no tests",
                    commit: None,
                    unmerged_base: None,
                    kind: None,
                    agent_kind: None,
                };
                if by == ReworkBy::AutomaticReview {
                    let first = crate::store::FirstStep::Asking;
                    store.start_auto_review(item.id, None, first).unwrap();
                    let returning = "UPDATE auto_review SET step = 'returning'";
                    store.conn.execute(returning, []).expect("a rejection");
                }
                let returned = store.rework_item(board, "S-1", rework, new_agent);
                assert_eq!(returned.expect("rework").status, Status::InProgress);
                assert_eq!(steps(&store, &item), None, "{by:?} {new_agent:?}");
            }
        }
        for reopened in [Status::Review, Status::Done] {
            let (mut store, board, item) = at_work();
            store.move_item(board, "S-1", Status::Review).unwrap();
            if reopened == Status::Done {
                store.move_item(board, "S-1", Status::Done).unwrap();
            }
            store.move_item(board, "S-1", Status::InProgress).unwrap();
            assert_eq!(steps(&store, &item), None, "from {reopened}");
        }
    }

    #[test]
    fn an_interruption_does_not_end_the_steps() {
        let (mut store, board, item) = at_work();
        store.block_item(board, "S-1", Some("a key"), None).unwrap();
        assert_eq!(steps(&store, &item), Some(STEPS), "blocked by a human");
        store.unblock_item(board, "S-1", None, None).expect("go on");
        assert_eq!(steps(&store, &item), Some(STEPS), "unblocked");

        for (agent, status) in [
            (AgentStatus::Blocked, Status::Blocked),
            (AgentStatus::Working, Status::InProgress),
        ] {
            let update = AgentStateUpdate {
                pane_id: Some("w9:p1".to_string()),
                agent_name: Some("scrum-s-1".to_string()),
                status: agent,
            };
            let changes = store.apply_agent_states(board, &[update]).expect("sync");
            assert_eq!(changes[0].to, status);
            assert_eq!(steps(&store, &item), Some(STEPS), "the agent: {status}");
        }

        store.move_item(board, "S-1", Status::Blocked).unwrap();
        store.move_item(board, "S-1", Status::InProgress).unwrap();
        assert_eq!(steps(&store, &item), Some(STEPS), "moved");
    }

    /// Closing a sprint and restoring an item from a closed one do not use `apply_transition`.
    #[test]
    fn an_item_that_returns_to_the_backlog_has_no_steps() {
        let (mut store, board, item) = at_work();
        store.close_sprint(board).expect("close");
        assert_eq!(steps(&store, &item), None, "carried over");

        let (mut store, board, item) = at_work();
        store.archive_item(board, "S-1").expect("archive");
        store.close_sprint(board).expect("close");
        assert_eq!(steps(&store, &item), Some(STEPS), "as it was archived");
        let restored = store.unarchive_item(board, "S-1").expect("restore");
        assert_eq!(restored.status, Status::Backlog);
        assert_eq!(steps(&store, &item), None, "restored");
    }

    #[test]
    fn the_copy_for_other_machines_has_the_steps() {
        let (store, board, item) = at_work();
        let copy = store.copy_of_board(board).expect("copy");
        let copy = Store::open_copy(&copy.database).expect("open the copy");
        assert_eq!(steps(&copy, &item), Some(STEPS));
    }

    #[test]
    fn migration_v56_keeps_everything_there_is() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("scrum.db");
        let mut store = Store::open(&path).expect("open");
        let board = board_with_everything(&mut store, "demo");
        let downgrade = "DROP TABLE item_steps; PRAGMA user_version = 55;";
        store.conn.execute_batch(downgrade).expect("downgrade");
        let before = contents(&store);
        drop(store);

        let mut store = Store::open(&path).expect("upgrade");
        let version = migrations::schema_version(&store.conn).expect("version");
        assert_eq!(version, migrations::SCHEMA_VERSION);
        let mut after = contents(&store);
        assert_eq!(after.remove("item_steps"), Some(vec![]));
        assert_eq!(after, before);

        let key = ready_item(&mut store, board.id);
        store.move_item(board.id, &key, Status::InProgress).unwrap();
        let item = store
            .report_steps(board.id, &key, STEPS, None)
            .expect("report");
        assert_eq!(steps(&store, &item), Some(STEPS));
        let wrong = store.conn.execute("UPDATE item_steps SET done = 6", []);
        wrong.expect_err("more than there are");
    }
}
