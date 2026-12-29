//! Since when the Reviewers and Finalizers at work are Waiting for Approval.
//!
//! For a Developer Agent the status of its item says that. These work on an item
//! that stays in Review meanwhile, so their round keeps it.

use rusqlite::params;

use super::agents::{AgentStateUpdate, round_on_this_server, this_server};
use super::dispatches::NOT_RECEIVED;
use super::error::StoreError;
use super::{Store, now_rfc3339};
use crate::domain::AgentStatus;

/// The rounds, what their agent is called, and the columns with its name and pane.
const ROUNDS: [(&str, &str, &str, &str); 2] = [
    ("item_review", "reviewer", "reviewer_agent", "reviewer_pane"),
    ("item_finalize", "finalizer", "agent", "pane_id"),
];

/// A Reviewer or Finalizer that is Waiting for Approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingAgent {
    pub item_id: i64,
    pub key: String,
    pub title: String,
    /// `reviewer` or `finalizer`.
    pub role: &'static str,
    pub agent: String,
    pub since: String,
}

impl Store {
    /// Take down which Reviewers and Finalizers of this Herdr session have begun
    /// or ceased to be Waiting for Approval. It writes only if one has.
    pub fn record_waiting_agents(
        &mut self,
        board_id: i64,
        live: &[AgentStateUpdate],
    ) -> Result<(), StoreError> {
        let here = round_on_this_server("r.herdr_socket");
        for (table, _, name, pane) in ROUNDS {
            let mut stmt = self.conn.prepare(&format!(
                "SELECT r.id, r.{name}, r.{pane}, r.waiting_since IS NOT NULL
                 FROM {table} r JOIN item i ON i.id = r.item_id
                 WHERE i.board_id = ?1 AND r.state = 'pending' AND {here}"
            ))?;
            let rows = stmt.query_map(params![board_id, this_server()], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, bool>(3)?,
                ))
            })?;
            for (id, name, pane, waited) in rows.collect::<rusqlite::Result<Vec<_>>>()? {
                let agent = live.iter().find(|agent| agent.is(pane.as_deref(), &name));
                let waits = match agent.map(|agent| &agent.status) {
                    Some(AgentStatus::Blocked) => true,
                    // It says nothing either way.
                    Some(AgentStatus::Other(_)) => continue,
                    _ => false,
                };
                if waits != waited {
                    self.conn.execute(
                        &format!("UPDATE {table} SET waiting_since = ?1 WHERE id = ?2"),
                        params![waits.then(now_rfc3339), id],
                    )?;
                }
            }
        }
        Ok(())
    }

    /// The Reviewers and Finalizers that are Waiting for Approval, in whichever
    /// Herdr session. As for the other reasons to notify the human, one of an item that was
    /// dispatched to this computer is not among them.
    pub fn waiting_agents(&self, board_id: i64) -> Result<Vec<WaitingAgent>, StoreError> {
        let mut waiting = Vec::new();
        for (table, role, name, _) in ROUNDS {
            let mut stmt = self.conn.prepare(&format!(
                "SELECT i.id, i.key, i.title, r.{name}, r.waiting_since
                 FROM {table} r JOIN item i ON i.id = r.item_id
                 WHERE i.board_id = ?1 AND i.archived_at IS NULL
                   AND r.state = 'pending' AND r.waiting_since IS NOT NULL AND {NOT_RECEIVED}
                 ORDER BY r.id"
            ))?;
            let rows = stmt.query_map([board_id], |row| {
                Ok(WaitingAgent {
                    item_id: row.get(0)?,
                    key: row.get(1)?,
                    title: row.get(2)?,
                    role,
                    agent: row.get(3)?,
                    since: row.get(4)?,
                })
            })?;
            for agent in rows {
                waiting.push(agent?);
            }
        }
        Ok(waiting)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::store::sqlite::test_support::*;

    fn seen(pane: &str, status: &str) -> [AgentStateUpdate; 1] {
        [AgentStateUpdate {
            pane_id: Some(pane.to_string()),
            agent_name: None,
            status: AgentStatus::parse(status),
        }]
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
            assert_eq!((waiting[0].role, &waiting[0].key), (role, key));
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
