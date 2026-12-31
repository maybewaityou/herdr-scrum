//! Rework: returning an item from Review to In Progress, with the reason.

use rusqlite::{Connection, Transaction, params};

use super::agents::link_payload;
use super::auto_review::guard_returning;
use super::error::StoreError;
use super::items::query_item;
use super::reviews::guard_unattended;
use super::transitions::{apply_transition, await_linked_agent};
use super::{Store, now_rfc3339};
use crate::domain::{EventKind, Item, Rework, ReworkBy, Status};

/// A Rework to record.
#[derive(Debug, Clone, Copy)]
pub struct NewRework<'a> {
    pub by: ReworkBy,
    pub reason: &'a str,
    /// The commit that was not accepted, if it is known. Automatic Review does
    /// not judge it a second time.
    pub commit: Option<&'a str>,
    /// For an item that was accepted and could not be merged: its Base Branch, which
    /// the agent has to merge first. The history has that in the reason.
    pub unmerged_base: Option<&'a str>,
}

/// An agent that was started on an item, and where it runs.
#[derive(Debug, Clone, Copy)]
pub struct NewAgentLink<'a> {
    pub workspace_id: &'a str,
    pub tab_id: Option<&'a str>,
    pub pane_id: &'a str,
    pub agent_name: &'a str,
    /// Such as `claude`.
    pub kind: &'a str,
}

/// An item can go back unless a Reviewer or a Finalizer is still at work on it:
/// their result would be lost, and both use the checkout that the Developer
/// Agent is about to change.
fn ensure_reworkable(conn: &Connection, item: &Item) -> Result<(), StoreError> {
    let key = item.key.clone();
    if item.archived_at.is_some() {
        return Err(StoreError::ItemArchived(key));
    }
    if item.status != Status::Review {
        let status = item.status;
        return Err(StoreError::ReworkOutsideReview { key, status });
    }
    guard_unattended(conn, item)
}

/// Move an item from Review to In Progress, and record why. Automatic Review may only do that
/// as long as no human has begun to deal with the item, if `is_undecided` says that this is
/// still open.
pub(super) fn return_in_tx(
    tx: &Transaction<'_>,
    item: &Item,
    rework: NewRework<'_>,
    is_undecided: bool,
) -> Result<(), StoreError> {
    ensure_reworkable(tx, item)?;
    if is_undecided && rework.by == ReworkBy::AutomaticReview {
        guard_returning(tx, item)?;
    }
    let event_id = apply_transition(
        tx,
        item,
        Status::InProgress,
        None,
        rework.by.event_kind(),
        Some(rework.reason),
    )?;
    if let Some(commit) = rework.commit {
        tx.execute(
            "UPDATE item_event SET payload_json = json_object('commit', ?1) WHERE id = ?2",
            params![commit, event_id],
        )?;
    }
    Ok(())
}

impl Store {
    /// Whether `item` can be returned for Rework now; the error says why not.
    pub fn ensure_reworkable(&self, item: &Item) -> Result<(), StoreError> {
        ensure_reworkable(&self.conn, item)
    }

    /// Return an item from Review to In Progress.
    ///
    /// The linked agent goes on with it, unless a `new_agent` was started for
    /// that, which then takes over the link.
    pub fn rework_item(
        &mut self,
        board_id: i64,
        key: &str,
        rework: NewRework<'_>,
        new_agent: Option<NewAgentLink<'_>>,
    ) -> Result<Item, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        // Starting an agent takes a while, in which a human may have accepted the item.
        // One that was there already has been told by now.
        return_in_tx(&tx, &item, rework, new_agent.is_some())?;
        match new_agent {
            Some(agent) => {
                tx.execute(
                    "UPDATE item
                     SET workspace_id = ?1, tab_id = ?2, pane_id = ?3, agent_name = ?4
                     WHERE id = ?5",
                    params![
                        agent.workspace_id,
                        agent.tab_id,
                        agent.pane_id,
                        agent.agent_name,
                        item.id
                    ],
                )?;
                tx.execute(
                    "INSERT INTO item_event (item_id, at, kind, note, payload_json)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        item.id,
                        now_rfc3339(),
                        EventKind::Started.as_str(),
                        agent.agent_name,
                        link_payload(Some(agent.kind))
                    ],
                )?;
            }
            None => await_linked_agent(&tx, &item)?,
        }
        tx.commit()?;
        self.get_item(board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
    }

    /// Every Rework of an item, oldest first.
    pub fn reworks(&self, item_id: i64) -> Result<Vec<Rework>, StoreError> {
        let events = self.events_for_item(item_id)?;
        Ok(events.iter().filter_map(Rework::from_event).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::AgentStatus;
    use crate::store::AgentStateUpdate;
    use crate::store::sqlite::test_support::*;

    fn by_human(reason: &str) -> NewRework<'_> {
        NewRework {
            by: ReworkBy::Human,
            reason,
            commit: None,
            unmerged_base: None,
        }
    }

    #[test]
    fn a_rework_keeps_the_agent_and_waits_for_it() {
        let mut store = store();
        let board = board(&mut store);
        let key = item_in_review(&mut store, board.id, "work").key;

        let item = store
            .rework_item(board.id, &key, by_human("no tests\nno docs"), None)
            .expect("rework");

        assert_eq!(item.status, Status::InProgress);
        assert_eq!(item.agent_name.as_deref(), Some("scrum-s-1"));
        let events = store.events_for_item(item.id).unwrap();
        let last = events.last().unwrap();
        assert!(last.is(EventKind::ReworkRequested));
        assert_eq!(last.from_status, Some(Status::Review));
        assert_eq!(last.to_status, Some(Status::InProgress));
        assert_eq!(last.note.as_deref(), Some("no tests\nno docs"));

        // The agent is still listed as done with its previous turn.
        let update = |status| AgentStateUpdate {
            pane_id: Some("w9:p1".to_string()),
            agent_name: Some("scrum-s-1".to_string()),
            status,
        };
        let sync = |store: &mut Store, status| {
            store
                .apply_agent_states(board.id, &[update(status)])
                .unwrap();
            store.get_item(board.id, &key).unwrap().unwrap().status
        };
        assert_eq!(sync(&mut store, AgentStatus::Done), Status::InProgress);
        assert_eq!(sync(&mut store, AgentStatus::Working), Status::InProgress);
        assert_eq!(sync(&mut store, AgentStatus::Done), Status::Review);
    }

    #[test]
    fn a_new_agent_takes_over_the_link() {
        let mut store = store();
        let board = board(&mut store);
        let key = item_in_review(&mut store, board.id, "work").key;

        let agent = NewAgentLink {
            workspace_id: "w12",
            tab_id: Some("w12:t2"),
            pane_id: "w12:p2",
            agent_name: "scrum-s-1-2",
            kind: "codex",
        };
        let item = store
            .rework_item(board.id, &key, by_human("no tests"), Some(agent))
            .expect("rework");

        assert_eq!(item.status, Status::InProgress);
        assert_eq!(item.workspace_id.as_deref(), Some("w12"));
        assert_eq!(item.tab_id.as_deref(), Some("w12:t2"));
        assert_eq!(item.pane_id.as_deref(), Some("w12:p2"));
        assert_eq!(item.agent_name.as_deref(), Some("scrum-s-1-2"));
        assert!(!item.awaiting_agent_work, "its brief starts the work");
        let events = store.events_for_item(item.id).unwrap();
        let kinds: Vec<_> = events
            .iter()
            .rev()
            .take(2)
            .map(|e| e.event_kind())
            .collect();
        assert_eq!(
            kinds,
            [Some(EventKind::Started), Some(EventKind::ReworkRequested)]
        );
    }

    #[test]
    fn the_history_tells_who_returned_the_item() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "work");
        for (by, reason) in [
            (ReworkBy::AutomaticReview, "first"),
            (ReworkBy::Human, "second"),
        ] {
            let rework = NewRework {
                by,
                ..by_human(reason)
            };
            store
                .rework_item(board.id, &item.key, rework, None)
                .expect("rework");
            store
                .report_completion(board.id, &item.key, "fixed", None)
                .expect("report");
        }

        let reworks = store.reworks(item.id).unwrap();
        let seen: Vec<_> = reworks.iter().map(|r| (r.by, r.reason.as_str())).collect();
        assert_eq!(
            seen,
            [
                (ReworkBy::AutomaticReview, "first"),
                (ReworkBy::Human, "second")
            ]
        );
    }

    #[test]
    fn only_an_item_that_nobody_reviews_or_merges_can_go_back() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "work");
        let refusal = |store: &mut Store| {
            let error = store
                .rework_item(board.id, &item.key, by_human("no tests"), None)
                .expect_err("refused");
            error.to_string()
        };

        start_test_review(&mut store, board.id, &item.key);
        let error = refusal(&mut store);
        assert!(error.contains("being reviewed by review-s-1"), "{error}");
        store
            .cancel_review(board.id, &item.key, None, None)
            .unwrap();

        start_test_finalize(&mut store, board.id, &item.key);
        let error = refusal(&mut store);
        assert!(error.contains("being merged by finalize-s-1"), "{error}");
        store.cancel_finalize(board.id, &item.key, None).unwrap();

        store
            .move_item(board.id, &item.key, Status::InProgress)
            .unwrap();
        let error = refusal(&mut store);
        assert!(error.contains("S-1 is In Progress"), "{error}");
        assert!(store.reworks(item.id).unwrap().is_empty());
    }
}
