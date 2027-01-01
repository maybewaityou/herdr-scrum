//! Rework: returning an item from Review to In Progress, with the reason.

use rusqlite::{Connection, Transaction, params};

use super::agents::this_server;
use super::auto_review::guard_returning;
use super::error::StoreError;
use super::items::query_item;
use super::reviews::guard_unattended;
use super::transitions::{apply_transition, await_linked_agent};
use super::{Store, now_rfc3339};
use crate::domain::{
    AgentLinkPayload, EventKind, EventPayload, Item, Rework, ReworkBy, ReworkKind, ReworkPayload,
    Status,
};

/// A Rework to record.
#[derive(Debug, Clone, Copy)]
pub struct NewRework<'a> {
    pub by: ReworkBy,
    /// How it was decided, kept in the record's `payload_json`. `None` only for a
    /// Rework that another Machine sent without saying which of the automatic
    /// reasons it was, which the Hub protocol does not tell apart.
    pub kind: Option<ReworkKind>,
    /// The kind of the Reviewer that returned it, if it was one.
    pub agent_kind: Option<&'a str>,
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
    /// What the agent calls its session, as Herdr said it, if known.
    pub agent_session: Option<&'a str>,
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
    if rework.kind.is_some() || rework.agent_kind.is_some() || rework.commit.is_some() {
        tx.execute(
            "UPDATE item_event SET payload_json = ?1 WHERE id = ?2",
            params![
                EventPayload::Rework(ReworkPayload {
                    kind: rework.kind,
                    agent_kind: rework.agent_kind.map(str::to_string),
                    commit: rework.commit.map(str::to_string),
                })
                .to_json_for(rework.by.event_kind()),
                event_id
            ],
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
                        EventPayload::AgentLink(AgentLinkPayload {
                            herdr_socket: this_server(),
                            agent_kind: Some(agent.kind.to_string()),
                            agent_session: agent.agent_session.map(str::to_string),
                        })
                        .to_json_for(EventKind::Started)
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
            kind: Some(ReworkKind::Human),
            agent_kind: None,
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
            agent_session: None,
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
    #[test]
    fn a_rework_record_keeps_its_kind_who_and_commit() {
        use crate::domain::{ReworkDetail, ReworkKind};

        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "work");
        let rework = NewRework {
            by: ReworkBy::AutomaticReview,
            kind: Some(ReworkKind::Review),
            agent_kind: Some("claude"),
            reason: "no tests",
            commit: Some("abc123"),
            unmerged_base: None,
        };
        store
            .rework_item(board.id, &item.key, rework, None)
            .expect("rework");
        let events = store.events_for_item(item.id).expect("events");
        let last = events.last().expect("an event");
        assert_eq!(
            last.rework,
            Some(ReworkDetail {
                kind: Some(ReworkKind::Review),
                agent_kind: Some("claude".to_string()),
                commit: Some("abc123".to_string()),
            })
        );
        let payload: String = store
            .conn
            .query_row(
                "SELECT payload_json FROM item_event WHERE id = ?1",
                [last.id],
                |row| row.get(0),
            )
            .expect("payload");
        let payload: serde_json::Value = serde_json::from_str(&payload).expect("JSON");
        assert_eq!(payload["kind"], "review");
        assert_eq!(payload["agent_kind"], "claude");
        assert_eq!(payload["commit"], "abc123");

        // An old record without a kind is read as one, and nothing is guessed.
        store
            .conn
            .execute(
                "UPDATE item_event SET payload_json = NULL WHERE id = ?1",
                [last.id],
            )
            .expect("forget the kind");
        let events = store.events_for_item(item.id).expect("events");
        assert_eq!(events.last().expect("an event").rework, None);
        let reworks = store.reworks(item.id).expect("reworks");
        assert_eq!(reworks.last().expect("a rework").kind, None);
    }

    #[test]
    fn the_board_reads_the_reworks_since_acceptance_in_one_query() {
        let mut store = store();
        let board = board(&mut store);
        let first = item_in_review(&mut store, board.id, "first");
        let second = item_in_review(&mut store, board.id, "second");
        store
            .rework_item(board.id, &first.key, by_human("first reason"), None)
            .expect("rework");
        store
            .report_completion(board.id, &first.key, "fixed", None)
            .expect("report");
        let second_time = NewRework {
            by: ReworkBy::AutomaticReview,
            kind: Some(ReworkKind::Merge),
            agent_kind: None,
            reason: "the merge failed",
            commit: None,
            unmerged_base: Some("main"),
        };
        store
            .rework_item(board.id, &first.key, second_time, None)
            .expect("second rework");
        store
            .rework_item(board.id, &second.key, by_human("second item"), None)
            .expect("rework");

        let reworks = store.current_reworks(board.id).expect("reworks");
        let current = &reworks[&first.id];
        assert_eq!(current.count, 2);
        assert_eq!(current.latest.reason, "the merge failed");
        assert_eq!(current.latest.kind, Some(ReworkKind::Merge));
        assert_eq!(reworks[&second.id].count, 1);
        assert_eq!(reworks[&second.id].latest.kind, Some(ReworkKind::Human));

        // Back in Review, the round is over, also if it is moved back by hand.
        store
            .move_item(board.id, &first.key, Status::Review)
            .expect("review");
        let reworks = store.current_reworks(board.id).expect("reworks");
        assert!(!reworks.contains_key(&first.id));
        assert!(reworks.contains_key(&second.id));
        store
            .move_item(board.id, &first.key, Status::InProgress)
            .expect("moved back");
        let reworks = store.current_reworks(board.id).expect("reworks");
        assert!(
            !reworks.contains_key(&first.id),
            "item move is not a Rework"
        );

        // An acceptance settles what the item was returned for.
        store
            .move_item(board.id, &first.key, Status::Review)
            .expect("review");
        store
            .move_item(board.id, &first.key, Status::Done)
            .expect("done");
        let reworks = store.current_reworks(board.id).expect("reworks");
        assert!(!reworks.contains_key(&first.id));
        assert!(reworks.contains_key(&second.id));
    }
}
