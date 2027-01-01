//! What is on record about where the agents of an item were, which says which programs are theirs.

use jiff::{SignedDuration, Timestamp};
use rusqlite::{OptionalExtension, params};

use super::agents::{LINK_SERVER, in_session, round_server, this_server};
use super::error::StoreError;
use super::herdr_runs::original_id;
use super::{Store, parse_rfc3339};
use crate::domain::{EventKind, Item};

/// The pane of an agent, as it is on record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentPane {
    /// What its programs know it as, also if the board takes the id for somebody else's by now.
    pub id: String,
    /// The agent was in it at this time. Herdr can have given the id to another pane since.
    pub seen_at: Timestamp,
    /// From when on it has been the agent's, if it was not opened for it: what was started in
    /// there before is the human's.
    pub since: Option<Timestamp>,
}

/// An item whose agent has left programs running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptLeftovers {
    pub event_id: i64,
    pub key: String,
    pub note: String,
}

impl Store {
    /// The pane that `item` is linked to. Its link may be gone from the store by now, but not
    /// its history.
    pub fn agent_pane(&self, item: &Item) -> Result<Option<AgentPane>, StoreError> {
        let Some(id) = item.pane_id.clone() else {
            return Ok(None);
        };
        let link: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT kind, at FROM item_event
                 WHERE item_id = ?1 AND kind IN ('created', 'started', 'linked')
                 ORDER BY id DESC LIMIT 1",
                [item.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((kind, at)) = link else {
            return Ok(None);
        };
        let Some(seen_at) = parse_rfc3339(&at) else {
            return Ok(None);
        };
        Ok(Some(AgentPane {
            id: original_id(&id).to_string(),
            seen_at,
            since: (kind != EventKind::Started.as_str()).then_some(seen_at),
        }))
    }

    /// The panes of the Reviewers and Finalizers of an item in the Herdr session of `socket`,
    /// unless they are closed.
    pub fn round_panes(&self, item_id: i64, socket: &str) -> Result<Vec<AgentPane>, StoreError> {
        let [reviewer, finalizer] =
            ["r", "f"].map(|round| in_session(&round_server(&format!("{round}.herdr_socket"))));
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT r.reviewer_pane, r.finished_at FROM item_review r
             JOIN item i ON i.id = r.item_id
             WHERE i.id = ?1 AND r.reviewer_pane IS NOT NULL AND r.reviewer_tab IS NOT NULL
               AND {reviewer}
             UNION ALL
             SELECT f.pane_id, COALESCE(f.briefed_at, f.finished_at) FROM item_finalize f
             JOIN item i ON i.id = f.item_id
             WHERE i.id = ?1 AND f.pane_id IS NOT NULL AND f.tab_id IS NOT NULL
               AND {finalizer}"
        ))?;
        let rows = stmt.query_map(params![item_id, socket, this_server()], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        let mut panes = Vec::new();
        for row in rows {
            let (id, seen_at): (String, Option<String>) = row?;
            panes.push(AgentPane::of_round(id, seen_at.as_deref()));
        }
        Ok(panes)
    }

    /// The slug of the board that an item is on, and its key there. Both can have changed since
    /// its agent was stopped.
    pub fn address_of(&self, item_id: i64) -> Result<Option<(String, String)>, StoreError> {
        let address = self.conn.query_row(
            "SELECT b.slug, i.key FROM item i JOIN board b ON b.id = i.board_id WHERE i.id = ?1",
            [item_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        );
        Ok(address.optional()?)
    }

    /// When the first agent has begun with an item.
    pub fn first_agent_at(&self, item_id: i64) -> Result<Option<Timestamp>, StoreError> {
        let at: Option<String> = self.conn.query_row(
            // An item can be created with a link.
            "SELECT min(at) FROM item_event
             WHERE item_id = ?1 AND (kind IN ('started', 'linked')
                                     OR (kind = 'created' AND payload_json IS NOT NULL))",
            [item_id],
            |row| row.get(0),
        )?;
        Ok(at.as_deref().and_then(parse_rfc3339))
    }

    /// The Herdr session that an item is worked on in, by its socket.
    pub fn session_of_item(&self, item_id: i64) -> Result<String, StoreError> {
        let session: Option<String> = self.conn.query_row(
            &format!("SELECT {LINK_SERVER} FROM item i WHERE i.id = ?1"),
            [item_id],
            |row| row.get(0),
        )?;
        Ok(session.unwrap_or_else(this_server))
    }

    /// What the agents of a board have left running, from the events after the one with this id.
    pub fn leftovers_kept_after(
        &self,
        board_id: i64,
        event_id: i64,
    ) -> Result<Vec<KeptLeftovers>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT e.id, i.key, e.note FROM item_event e JOIN item i ON i.id = e.item_id
             WHERE i.board_id = ?1 AND e.kind = 'leftovers_kept' AND e.id > ?2 ORDER BY e.id",
        )?;
        let kept = stmt.query_map([board_id, event_id], |row| {
            Ok(KeptLeftovers {
                event_id: row.get(0)?,
                key: row.get(1)?,
                note: row.get(2)?,
            })
        })?;
        Ok(kept.collect::<rusqlite::Result<_>>()?)
    }
}

impl AgentPane {
    /// That of a round, which was opened for its agent. Without a time, the agent is there now.
    pub fn of_round(id: String, seen_at: Option<&str>) -> Self {
        let seen_at = seen_at.and_then(parse_rfc3339);
        // Somebody else's would count as the agent's.
        let id = match seen_at {
            Some(_) => original_id(&id).to_string(),
            None => id,
        };
        Self {
            id,
            seen_at: seen_at.unwrap_or_else(Timestamp::now),
            since: None,
        }
    }

    /// Whether what has begun at this time was there before the agent was seen in the pane.
    /// The times in the history may be rounded.
    pub fn is_seen_after(&self, began_at: Timestamp) -> bool {
        began_at <= self.seen_at + SignedDuration::from_secs(2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{NewItem, event_note};
    use crate::store::sqlite::test_support::*;

    /// All that has happened to an item so far was at this time.
    fn at(store: &Store, item: &Item, at: &str) -> Timestamp {
        let update = "UPDATE item_event SET at = ?2 WHERE item_id = ?1 AND at > ?2";
        let moved = store.conn.execute(update, params![item.id, at]);
        assert_ne!(moved.expect("move"), 0);
        at.parse().expect("a time")
    }

    #[test]
    fn what_was_in_a_pane_before_a_link_by_hand_is_not_the_agents() {
        let mut store = store();
        let board = board(&mut store);
        let key = ready_item(&mut store, board.id);
        let get = |store: &Store| store.get_item(board.id, &key).expect("item").expect("S-1");
        assert_eq!(store.agent_pane(&get(&store)).expect("pane"), None);
        assert_eq!(store.first_agent_at(get(&store).id).expect("first"), None);

        let started = store.start_item_link(board.id, &key, "w9", "w9:p1", None, "scrum-s-1");
        let item = started.expect("start");
        let first = at(&store, &item, "2026-12-01T10:00:00Z");
        let pane = store.agent_pane(&item).expect("pane").expect("its pane");
        let opened = AgentPane {
            id: "w9:p1".to_string(),
            seen_at: first,
            since: None,
        };
        assert_eq!(pane, opened);

        let own = store.link_item(board.id, &key, None, Some("w2:p1"), None, None);
        let item = own.expect("link");
        let pane = store.agent_pane(&item).expect("pane").expect("its pane");
        assert_eq!(pane.id, "w2:p1");
        assert!(pane.seen_at > first);
        assert_eq!(pane.since, Some(pane.seen_at));
        assert_eq!(store.first_agent_at(item.id).expect("first"), Some(first));
    }

    #[test]
    fn an_item_can_be_created_for_the_agent_in_a_pane() {
        let mut store = store();
        let board = board(&mut store);
        let new = NewItem {
            pane_id: Some("w2:p1".to_string()),
            ..new_item("linked", None)
        };
        let item = store.create_item(board.id, &new, None).expect("item");
        let pane = store.agent_pane(&item).expect("pane").expect("its pane");
        assert_eq!(pane.since, Some(pane.seen_at));
        let first = store.first_agent_at(item.id).expect("first");
        assert_eq!(first, Some(pane.seen_at));
    }

    #[test]
    fn a_round_has_a_pane_in_its_own_session_until_its_tab_is_closed() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "reviewed");
        let here = this_server();
        let panes = |store: &Store, socket: &str| -> Vec<String> {
            let panes = store.round_panes(item.id, socket).expect("panes");
            panes.into_iter().map(|pane| pane.id).collect()
        };
        assert!(panes(&store, &here).is_empty());

        let review = start_test_review(&mut store, board.id, &item.key);
        assert_eq!(panes(&store, &here), ["w10:p1"]);
        assert_eq!(store.session_of_item(item.id).expect("session"), here);
        run_in_another_session(&store, item.id);
        assert!(panes(&store, &here).is_empty());
        let there = ELSEWHERE.expect("another one");
        assert_eq!(panes(&store, there), ["w10:p1"]);
        assert_eq!(store.session_of_item(item.id).expect("session"), there);

        store.clear_review_tab(review.id).expect("closed");
        assert!(panes(&store, there).is_empty());
    }

    #[test]
    fn what_still_runs_is_listed_once_for_its_own_board() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "reviewed");
        let mut record = |kind, note: &str| {
            let recorded = store.record_item_event(board.id, &item.key, kind, Some(note));
            recorded.expect("record");
        };
        record(EventKind::LeftoversEnded, event_note::LEFTOVERS_ENDED);
        record(EventKind::LeftoversKept, "node (PID 8)");
        record(EventKind::LeftoversKept, "yes (PID 9)");

        let after = |board, id| store.leftovers_kept_after(board, id).expect("list");
        let kept = after(board.id, 0);
        let notes: Vec<&str> = kept.iter().map(|it| it.note.as_str()).collect();
        assert_eq!(notes, ["node (PID 8)", "yes (PID 9)"]);
        assert_eq!(kept[0].key, item.key);
        assert_eq!(after(board.id, kept[0].event_id), kept[1..]);
        assert!(after(board.id, kept[1].event_id).is_empty());
        assert!(after(board.id + 1, 0).is_empty());
        let address = store.address_of(item.id).expect("address");
        assert_eq!(address, Some((board.slug, item.key)));
    }

    #[test]
    fn the_history_may_be_two_seconds_behind_the_system() {
        let at = |second| Timestamp::from_second(second).expect("a time");
        let pane = AgentPane::of_round("w1:p1".to_string(), Some("1970-01-01T00:01:40Z"));
        assert_eq!(pane.seen_at, at(100));
        assert!(pane.is_seen_after(at(102)));
        assert!(!pane.is_seen_after(at(103)));
        let now = AgentPane::of_round("w1:p1".to_string(), None);
        assert!(now.is_seen_after(Timestamp::now()));
    }

    /// What the agent has left running still knows its pane by the id that this had.
    #[test]
    fn a_pane_that_may_be_somebody_elses_is_only_looked_for_as_of_back_then() {
        let mut store = store();
        let board = board(&mut store);
        let mut item = item_in_review(&mut store, board.id, "first");
        item.pane_id = Some("gone:w9:p1".to_string());
        let pane = store.agent_pane(&item).expect("pane").expect("its pane");
        assert_eq!(pane.id, "w9:p1");

        let of_round = |seen_at| AgentPane::of_round("gone:w9:p1".to_string(), seen_at).id;
        assert_eq!(of_round(Some("2026-12-01T10:00:00Z")), "w9:p1");
        // Without a time, whoever is in there now would count as the agent.
        assert_eq!(of_round(None), "gone:w9:p1");
    }
}
