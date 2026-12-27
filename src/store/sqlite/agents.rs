//! Agent links, blocks and syncing item state from live agent panes.

use jiff::Timestamp;
use rusqlite::params;
use serde::Serialize;

use super::error::StoreError;
use super::items::{ITEM_COLUMNS, map_item, query_item};
use super::transitions::apply_transition;
use super::{Store, now_rfc3339};
use crate::domain::{
    AGENT_GONE, AGENT_WORKING, AgentStatus, BlockedBy, EventKind, Item, Status,
    agent_sync_transition, ensure_transition,
};

fn find_agent_update<'a>(
    item: &Item,
    updates: &'a [AgentStateUpdate],
) -> Option<&'a AgentStateUpdate> {
    if let Some(pane_id) = item.pane_id.as_deref()
        && let Some(update) = updates
            .iter()
            .find(|update| update.pane_id.as_deref() == Some(pane_id))
    {
        return Some(update);
    }

    if let Some(name) = item.agent_name.as_deref()
        && let Some(update) = updates
            .iter()
            .find(|update| update.agent_name.as_deref() == Some(name))
    {
        return Some(update);
    }

    None
}

pub(super) fn clear_link(tx: &rusqlite::Transaction<'_>, item_id: i64) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE item
         SET workspace_id = NULL, pane_id = NULL, tab_id = NULL, agent_name = NULL,
             awaiting_agent_work = 0
         WHERE id = ?1",
        params![item_id],
    )?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct AgentStateUpdate {
    pub pane_id: Option<String>,
    pub agent_name: Option<String>,
    pub status: AgentStatus,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentSyncChange {
    pub key: String,
    pub from: Status,
    pub to: Status,
    pub agent_status: String,
}

impl Store {
    /// Record the branch an item's worktree is cut from and merged back into.
    pub fn record_base_branch(
        &mut self,
        board_id: i64,
        key: &str,
        base_branch: &str,
    ) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        let updated = tx.execute(
            "UPDATE item SET base_branch = ?1 WHERE board_id = ?2 AND key = ?3",
            params![base_branch, board_id, key],
        )?;
        if updated == 0 {
            return Err(StoreError::ItemNotFound(key.to_string()));
        }
        tx.commit()?;
        Ok(())
    }

    pub fn start_item_link(
        &mut self,
        board_id: i64,
        key: &str,
        workspace_id: &str,
        pane_id: &str,
        tab_id: Option<&str>,
        agent_name: &str,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if item.status != Status::Ready {
            return Err(StoreError::ItemNotReady(item.status));
        }
        ensure_transition(item.status, Status::InProgress)?;

        let now = now_rfc3339();
        tx.execute(
            "UPDATE item
             SET workspace_id = ?1, pane_id = ?2, tab_id = ?3, agent_name = ?4,
                 status = 'in_progress', blocked_by = NULL, completed_at = NULL,
                 awaiting_agent_work = 0, updated_at = ?5
             WHERE id = ?6",
            params![workspace_id, pane_id, tab_id, agent_name, now, item.id],
        )?;
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, 'started', ?3, 'in_progress', ?4)",
            params![item.id, now, item.status.as_str(), agent_name],
        )?;

        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    pub fn link_item(
        &mut self,
        board_id: i64,
        key: &str,
        workspace_id: Option<&str>,
        pane_id: Option<&str>,
        tab_id: Option<&str>,
        agent_name: Option<&str>,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let now = now_rfc3339();

        tx.execute(
            "UPDATE item
             SET workspace_id = COALESCE(?1, workspace_id),
                 pane_id = COALESCE(?2, pane_id),
                 tab_id = COALESCE(?3, tab_id),
                 agent_name = COALESCE(?4, agent_name),
                 updated_at = ?5
             WHERE id = ?6",
            params![workspace_id, pane_id, tab_id, agent_name, now, item.id],
        )?;
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, note)
             VALUES (?1, ?2, 'linked', 'workspace/pane/agent link updated')",
            params![item.id, now],
        )?;

        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    pub fn unlink_item(&mut self, board_id: i64, key: &str) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let now = now_rfc3339();

        tx.execute(
            "UPDATE item
             SET workspace_id = NULL, pane_id = NULL, tab_id = NULL, agent_name = NULL,
                 blocked_by = CASE WHEN blocked_by = 'agent' THEN NULL ELSE blocked_by END,
                 awaiting_agent_work = 0, updated_at = ?1
             WHERE id = ?2",
            params![now, item.id],
        )?;
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, note)
             VALUES (?1, ?2, 'unlinked', 'workspace/pane/agent link cleared')",
            params![item.id, now],
        )?;

        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    pub fn block_item(
        &mut self,
        board_id: i64,
        key: &str,
        reason: Option<&str>,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let mut item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        // An agent may need approval to run `item block`, and a sync meanwhile
        // blocks the item for that. By the time the command runs the approval
        // is over: record that first, so the reason starts its own block.
        if item.status == Status::Blocked && item.blocked_by == Some(BlockedBy::Agent) {
            apply_transition(
                &tx,
                &item,
                Status::InProgress,
                None,
                EventKind::AgentSync,
                Some(AGENT_WORKING),
            )?;
            item.status = Status::InProgress;
        }
        ensure_transition(item.status, Status::Blocked)?;
        apply_transition(
            &tx,
            &item,
            Status::Blocked,
            Some(BlockedBy::Human),
            EventKind::Blocked,
            reason,
        )?;
        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    /// End a declared block. `caller_pane` is the Herdr pane the request comes
    /// from.
    ///
    /// An agent that unblocks its own item is already at work. For anyone else
    /// the agent has yet to continue, so until it does, its old idle/done must
    /// not send the item to Review.
    pub fn unblock_item(
        &mut self,
        board_id: i64,
        key: &str,
        note: Option<&str>,
        caller_pane: Option<&str>,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if item.status != Status::Blocked {
            return Err(StoreError::ItemNotBlocked(item.status));
        }
        ensure_transition(item.status, Status::InProgress)?;
        apply_transition(
            &tx,
            &item,
            Status::InProgress,
            None,
            EventKind::Unblocked,
            note,
        )?;
        let link_present = item.workspace_id.is_some()
            || item.pane_id.is_some()
            || item.tab_id.is_some()
            || item.agent_name.is_some();
        let by_own_agent = caller_pane.is_some() && caller_pane == item.pane_id.as_deref();
        if link_present && !by_own_agent {
            tx.execute(
                "UPDATE item SET awaiting_agent_work = 1 WHERE id = ?1",
                params![item.id],
            )?;
        }
        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    pub fn apply_agent_states(
        &mut self,
        board_id: i64,
        updates: &[AgentStateUpdate],
    ) -> Result<Vec<AgentSyncChange>, StoreError> {
        let tx = self.write_tx()?;
        let items: Vec<Item> = {
            let mut stmt = tx.prepare(&format!(
                "SELECT {ITEM_COLUMNS} FROM item
                 WHERE board_id = ?1 AND (pane_id IS NOT NULL OR agent_name IS NOT NULL)
                   AND archived_at IS NULL"
            ))?;
            let rows = stmt.query_map([board_id], map_item)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        let now = Timestamp::now();
        let mut changes = Vec::new();
        for item in items {
            let agent = find_agent_update(&item, updates).map(|update| &update.status);
            let decision = agent_sync_transition(&item, agent, now);
            if decision.resume_work {
                tx.execute(
                    "UPDATE item SET awaiting_agent_work = 0 WHERE id = ?1",
                    params![item.id],
                )?;
            }
            let Some(transition) = decision.transition else {
                continue;
            };
            apply_transition(
                &tx,
                &item,
                transition.to,
                transition.blocked_by,
                EventKind::AgentSync,
                Some(transition.note),
            )?;
            changes.push(AgentSyncChange {
                key: item.key.clone(),
                from: item.status,
                to: transition.to,
                agent_status: agent.map_or(AGENT_GONE, AgentStatus::as_str).to_string(),
            });
        }

        tx.commit()?;
        Ok(changes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{AgentStatus, BlockedBy, Status};
    use crate::store::sqlite::error::StoreError;
    use crate::store::sqlite::test_support::*;

    #[test]
    fn unlink_keeps_a_human_block_but_clears_an_agent_block() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("blocked", Some(2)), None)
            .expect("item");
        store.move_item(board.id, &item.key, Status::Ready).unwrap();
        store
            .start_item_link(board.id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
            .unwrap();
        store
            .move_item(board.id, &item.key, Status::Blocked)
            .unwrap();

        // Human-owned block survives an unlink.
        let unlinked = store
            .unlink_item(board.id, &item.key)
            .expect("unlink human");
        assert_eq!(unlinked.status, Status::Blocked);
        assert_eq!(unlinked.blocked_by, Some(BlockedBy::Human));

        // Agent-owned block: return to In Progress (which clears the human
        // block), link a pane, and let sync block it.
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .unwrap();
        store
            .link_item(
                board.id,
                &item.key,
                Some("w9"),
                Some("w9:p1"),
                None,
                Some("scrum-s-1"),
            )
            .unwrap();
        store
            .apply_agent_states(
                board.id,
                &[AgentStateUpdate {
                    pane_id: Some("w9:p1".to_string()),
                    agent_name: Some("scrum-s-1".to_string()),
                    status: AgentStatus::Blocked,
                }],
            )
            .unwrap();

        let blocked = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(blocked.status, Status::Blocked);
        assert_eq!(blocked.blocked_by, Some(BlockedBy::Agent));

        let unlinked = store.unlink_item(board.id, &item.key).unwrap();
        assert_eq!(unlinked.blocked_by, None);
    }

    #[test]
    fn an_agent_can_block_an_item_after_its_approval_prompt_did() {
        let mut store = store();
        let board = board(&mut store);
        let key = item_in_review(&mut store, board.id, "needs a key").key;
        store.move_item(board.id, &key, Status::InProgress).unwrap();
        // A sync sees the agent wait for approval to run `item block`.
        store
            .apply_agent_states(
                board.id,
                &[AgentStateUpdate {
                    pane_id: Some("w9:p1".to_string()),
                    agent_name: Some("scrum-s-1".to_string()),
                    status: AgentStatus::Blocked,
                }],
            )
            .unwrap();

        let blocked = store
            .block_item(board.id, &key, Some("which key?"))
            .expect("block");
        assert_eq!(blocked.status, Status::Blocked);
        assert_eq!(blocked.blocked_by, Some(BlockedBy::Human));
        let events = store.events_for_item(blocked.id).unwrap();
        let last = events.last().unwrap();
        assert_eq!(last.from_status, Some(Status::InProgress));
        assert_eq!(last.note.as_deref(), Some("which key?"));

        // A declared block is not declared twice.
        assert!(store.block_item(board.id, &key, None).is_err());
    }

    #[test]
    fn start_link_and_agent_sync() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("agent task", Some(3)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");

        let item = store
            .start_item_link(board.id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
            .expect("start link");
        assert_eq!(item.status, Status::InProgress);
        assert_eq!(item.workspace_id.as_deref(), Some("w9"));
        assert_eq!(item.pane_id.as_deref(), Some("w9:p1"));
        assert_eq!(item.agent_name.as_deref(), Some("scrum-s-1"));

        let update = |status: &str| AgentStateUpdate {
            pane_id: Some("w9:p1".to_string()),
            agent_name: Some("scrum-s-1".to_string()),
            status: AgentStatus::parse(status),
        };

        let changes = store
            .apply_agent_states(board.id, &[update("blocked")])
            .expect("blocked sync");
        assert_eq!(changes.len(), 1);
        let item = store
            .get_item(board.id, &item.key)
            .expect("get")
            .expect("exists");
        assert_eq!(item.status, Status::Blocked);
        assert_eq!(item.blocked_by, Some(BlockedBy::Agent));

        store
            .apply_agent_states(board.id, &[update("working")])
            .expect("working sync");
        let item = store
            .get_item(board.id, &item.key)
            .expect("get")
            .expect("exists");
        assert_eq!(item.status, Status::InProgress);
        assert_eq!(item.blocked_by, None);

        store
            .apply_agent_states(board.id, &[update("done")])
            .expect("done sync");
        let item = store
            .get_item(board.id, &item.key)
            .expect("get")
            .expect("exists");
        assert_eq!(item.status, Status::Review);
        assert_eq!(item.blocked_by, None);

        let unlinked = store.unlink_item(board.id, &item.key).expect("unlink");
        assert_eq!(unlinked.workspace_id, None);
        assert_eq!(unlinked.pane_id, None);
        assert_eq!(unlinked.agent_name, None);
    }

    #[test]
    fn moving_back_to_ready_clears_the_agent_link() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("restart me", Some(3)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .start_item_link(board.id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
            .expect("start link");

        let ready = store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("back to ready");
        assert_eq!(ready.status, Status::Ready);
        assert_eq!(ready.workspace_id, None);
        assert_eq!(ready.pane_id, None);
        assert_eq!(ready.agent_name, None);

        // A done item reopened for more work also starts a new run.
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("in progress");
        store
            .link_item(
                board.id,
                &item.key,
                Some("w9"),
                Some("w9:p1"),
                None,
                Some("scrum-s-1"),
            )
            .expect("link");
        store
            .move_item(board.id, &item.key, Status::Review)
            .expect("review");
        store
            .move_item(board.id, &item.key, Status::Done)
            .expect("done");
        let reopened = store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("reopen");
        assert_eq!(reopened.status, Status::InProgress);
        assert_eq!(reopened.workspace_id, None);
        assert_eq!(reopened.pane_id, None);
        assert_eq!(reopened.agent_name, None);
    }

    #[test]
    fn idle_agent_finishes_after_the_settle_grace() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("idle task", Some(3)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .start_item_link(board.id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
            .expect("start link");

        let update = AgentStateUpdate {
            pane_id: Some("w9:p1".to_string()),
            agent_name: Some("scrum-s-1".to_string()),
            status: AgentStatus::Idle,
        };

        // Right after start the agent is idle before it picks up the prompt.
        let changes = store
            .apply_agent_states(board.id, std::slice::from_ref(&update))
            .expect("fresh idle sync");
        assert!(changes.is_empty());
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::InProgress);

        store
            .backdate_item(board.id, &item.key, "2020-01-01T00:00:00Z")
            .expect("backdate");
        let changes = store
            .apply_agent_states(board.id, std::slice::from_ref(&update))
            .expect("settled idle sync");
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].to, Status::Review);
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::Review);
        assert_eq!(item.blocked_by, None);
    }

    #[test]
    fn disappeared_agent_returns_item_to_review() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("gone task", Some(3)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .start_item_link(board.id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
            .expect("start link");

        // Fresh link: herdr may not list the agent yet, so do nothing.
        let changes = store.apply_agent_states(board.id, &[]).expect("fresh sync");
        assert!(changes.is_empty());

        store
            .backdate_item(board.id, &item.key, "2020-01-01T00:00:00Z")
            .expect("backdate");
        let changes = store.apply_agent_states(board.id, &[]).expect("gone sync");
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].to, Status::Review);
        assert_eq!(changes[0].agent_status, "gone");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::Review);
    }

    #[test]
    fn blocks_and_unblocks_items() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("block me", Some(2)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("in progress");

        let item = store
            .block_item(board.id, &item.key, Some("waiting on API key"))
            .expect("block");
        assert_eq!(item.status, Status::Blocked);
        assert_eq!(item.blocked_by, Some(BlockedBy::Human));

        let item = store
            .unblock_item(board.id, &item.key, Some("key arrived"), None)
            .expect("unblock");
        assert_eq!(item.status, Status::InProgress);
        assert_eq!(item.blocked_by, None);

        let ready = store
            .create_item(board.id, &new_item("too early", None), None)
            .expect("ready item");
        store
            .move_item(board.id, &ready.key, Status::Ready)
            .expect("ready");
        assert!(matches!(
            store.block_item(board.id, &ready.key, None),
            Err(StoreError::Transition(_))
        ));
        assert!(matches!(
            store.unblock_item(board.id, &ready.key, None, None),
            Err(StoreError::ItemNotBlocked(_))
        ));
    }

    #[test]
    fn human_blocker_survives_agent_sync() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("manual block", Some(2)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("in progress");
        let item = store
            .move_item(board.id, &item.key, Status::Blocked)
            .expect("blocked");
        assert_eq!(item.blocked_by, Some(BlockedBy::Human));

        store
            .link_item(
                board.id,
                &item.key,
                Some("w1"),
                Some("w1:p1"),
                None,
                Some("reviewer"),
            )
            .expect("link");

        let update = |status: &str| AgentStateUpdate {
            pane_id: Some("w1:p1".to_string()),
            agent_name: Some("reviewer".to_string()),
            status: AgentStatus::parse(status),
        };

        store
            .apply_agent_states(board.id, &[update("working")])
            .expect("working sync");
        let item = store
            .get_item(board.id, &item.key)
            .expect("get")
            .expect("exists");
        assert_eq!(item.status, Status::Blocked);
        assert_eq!(item.blocked_by, Some(BlockedBy::Human));

        store
            .apply_agent_states(board.id, &[update("done")])
            .expect("done sync");
        let item = store
            .get_item(board.id, &item.key)
            .expect("get")
            .expect("exists");
        assert_eq!(item.status, Status::Blocked);
        assert_eq!(item.blocked_by, Some(BlockedBy::Human));
    }

    #[test]
    fn rework_move_survives_a_finished_agent() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("rework me", Some(3)), None)
            .expect("item");
        store
            .move_item(board.id, &item.key, Status::Ready)
            .expect("ready");
        store
            .start_item_link(
                board.id,
                &item.key,
                "w9",
                "w9:p1",
                Some("w9:t1"),
                "scrum-s-1",
            )
            .expect("start");

        let update = |status: &str| AgentStateUpdate {
            pane_id: Some("w9:p1".to_string()),
            agent_name: Some("scrum-s-1".to_string()),
            status: AgentStatus::parse(status),
        };

        // The agent finishes: Review.
        store
            .apply_agent_states(board.id, &[update("done")])
            .expect("done");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::Review);

        // The human asks for changes.
        store
            .move_item(board.id, &item.key, Status::InProgress)
            .expect("rework");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert!(item.awaiting_agent_work, "rework flag must be set");

        // The old, finished agent must not undo the move.
        let changes = store
            .apply_agent_states(board.id, &[update("done")])
            .expect("done after rework");
        assert!(changes.is_empty(), "unexpected changes: {changes:?}");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::InProgress);

        // The agent picks it up again; that acknowledges the new run.
        store
            .apply_agent_states(board.id, &[update("working")])
            .expect("working");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert!(!item.awaiting_agent_work);

        // A later completion moves to Review again.
        store
            .apply_agent_states(board.id, &[update("done")])
            .expect("done again");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::Review);
    }

    #[test]
    fn unblocking_waits_for_the_agent_to_acknowledge() {
        let mut store = store();
        let board = board(&mut store);
        let item = store
            .create_item(board.id, &new_item("unblock me", Some(2)), None)
            .expect("item");
        store.move_item(board.id, &item.key, Status::Ready).unwrap();
        store
            .start_item_link(board.id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
            .unwrap();
        store
            .move_item(board.id, &item.key, Status::Blocked)
            .unwrap();
        store
            .unblock_item(board.id, &item.key, Some("resume"), Some("w1:p1"))
            .unwrap();

        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert!(item.awaiting_agent_work);

        let update = |status: &str| AgentStateUpdate {
            pane_id: Some("w9:p1".to_string()),
            agent_name: Some("scrum-s-1".to_string()),
            status: AgentStatus::parse(status),
        };
        let changes = store
            .apply_agent_states(board.id, &[update("done")])
            .expect("stale done");
        assert!(changes.is_empty());
        assert_eq!(
            store.get_item(board.id, &item.key).unwrap().unwrap().status,
            Status::InProgress
        );
    }
}
