//! Other Herdr sessions whose agents the items wait for, and since when nobody can reach
//! them.

use rusqlite::params;

use super::agents::{LINK_SERVER, round_server, this_server};
use super::dispatches::NOT_DISPATCHED;
use super::error::StoreError;
use super::{Store, now_rfc3339};

impl Store {
    /// The other Herdr sessions with an agent that an item of any board waits for, by
    /// their sockets: its Developer Agent, its Reviewer or its Finalizer.
    pub fn awaited_sessions(&self) -> Result<Vec<String>, StoreError> {
        let (reviewer, finalizer) = (
            round_server("r.herdr_socket"),
            round_server("f.herdr_socket"),
        );
        let mut stmt = self.conn.prepare(&format!(
            "SELECT server FROM (
               SELECT {LINK_SERVER} AS server FROM item i
               WHERE (i.pane_id IS NOT NULL OR i.agent_name IS NOT NULL)
                 AND i.archived_at IS NULL AND i.status IN ('in_progress', 'blocked')
                 AND {NOT_DISPATCHED}
               UNION
               SELECT {reviewer} FROM item_review r JOIN item i ON i.id = r.item_id
               WHERE r.state = 'pending'
               UNION
               SELECT {finalizer} FROM item_finalize f JOIN item i ON i.id = f.item_id
               WHERE f.state = 'pending'
             )
             WHERE server <> ?1
             ORDER BY server"
        ))?;
        let rows = stmt.query_map([this_server()], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Take down that `sockets` are the sessions that cannot be reached at the moment, and
    /// return each with the time since when.
    ///
    /// Any other is forgotten: it can be reached again, or nobody waits for it any more.
    /// Should that change, its time starts anew. This writes only if something is
    /// different from the last time.
    pub fn record_unreachable_sessions(
        &mut self,
        sockets: &[String],
    ) -> Result<Vec<(String, String)>, StoreError> {
        let known = self.unreachable_sessions()?;
        let is_known = |socket: &String| known.iter().any(|(known, _)| known == socket);
        if known.len() == sockets.len() && sockets.iter().all(is_known) {
            return Ok(known);
        }
        let tx = self.write_tx()?;
        for (socket, _) in known.iter().filter(|(known, _)| !sockets.contains(known)) {
            tx.execute(
                "DELETE FROM unreachable_session WHERE herdr_socket = ?1",
                [socket],
            )?;
        }
        for socket in sockets {
            tx.execute(
                "INSERT OR IGNORE INTO unreachable_session (herdr_socket, since) VALUES (?1, ?2)",
                params![socket, now_rfc3339()],
            )?;
        }
        tx.commit()?;
        self.unreachable_sessions()
    }

    fn unreachable_sessions(&self) -> Result<Vec<(String, String)>, StoreError> {
        let query = "SELECT herdr_socket, since FROM unreachable_session ORDER BY herdr_socket";
        let mut stmt = self.conn.prepare_cached(query)?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{Item, Status};
    use crate::store::migrations;
    use crate::store::sqlite::test_support::*;

    fn sockets(names: &[&str]) -> Vec<String> {
        names.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn a_session_is_awaited_while_an_agent_of_it_is_at_work() {
        let mut store = store();
        let board = board(&mut store);
        let elsewhere = sockets(&[ELSEWHERE.unwrap()]);
        let item = item_in_review(&mut store, board.id, "work");
        link_in_session(&store, item.id, ELSEWHERE);
        let key = &item.key;
        assert_eq!(store.awaited_sessions().unwrap(), [""; 0], "in Review");
        for status in [Status::InProgress, Status::Blocked] {
            store.move_item(board.id, key, status).unwrap();
            assert_eq!(store.awaited_sessions().unwrap(), elsewhere, "{status:?}");
        }
        store.move_item(board.id, key, Status::InProgress).unwrap();
        store.move_item(board.id, key, Status::Review).unwrap();

        // A round can be in another session than the item, and says so itself.
        start_test_review(&mut store, board.id, key);
        assert_eq!(store.awaited_sessions().unwrap(), [""; 0]);
        rounds_in_session(&store, item.id, ELSEWHERE);
        link_in_session(&store, item.id, Some(&this_server()));
        assert_eq!(store.awaited_sessions().unwrap(), elsewhere);
        store.cancel_review(board.id, key, None, None).unwrap();
        assert_eq!(store.awaited_sessions().unwrap(), [""; 0]);

        start_test_finalize(&mut store, board.id, key);
        assert_eq!(store.awaited_sessions().unwrap(), [""; 0]);
        rounds_in_session(&store, item.id, ELSEWHERE);
        assert_eq!(store.awaited_sessions().unwrap(), elsewhere);
        store.cancel_finalize(board.id, key, None).unwrap();
        assert_eq!(store.awaited_sessions().unwrap(), [""; 0]);
    }

    /// What does not say in which session it is may be in any, so nobody ends it.
    #[test]
    fn only_what_is_in_the_session_that_is_gone_ends() {
        for (link, round, _) in whereabouts() {
            let mut store = store();
            let board = board(&mut store);
            let at_work = item_in_review(&mut store, board.id, "at work");
            store
                .move_item(board.id, &at_work.key, Status::InProgress)
                .unwrap();
            link_in_session(&store, at_work.id, link.as_deref());
            let reviewed = item_in_review(&mut store, board.id, "reviewed");
            start_test_review(&mut store, board.id, &reviewed.key);
            let merged = item_in_review(&mut store, board.id, "merged");
            start_test_finalize(&mut store, board.id, &merged.key);
            for item in [&reviewed, &merged] {
                link_in_session(&store, item.id, link.as_deref());
                rounds_in_session(&store, item.id, round.as_deref());
            }
            let long_ago = "UPDATE item SET updated_at = '2026-01-01T00:00:00Z';
                 UPDATE item_review SET requested_at = '2026-01-01T00:00:00Z';
                 UPDATE item_finalize SET requested_at = '2026-01-01T00:00:00Z';";
            store.conn.execute_batch(long_ago).expect("age");

            let mut end = |socket: &str| {
                let items = store
                    .apply_gone_session(board.id, socket, crate::domain::DEFAULT_TEST_LIMIT)
                    .unwrap();
                let items = items.into_iter().map(|change| change.key);
                let reviews = store
                    .abort_reviews_of_gone_session(board.id, socket)
                    .unwrap();
                let merges = store
                    .abort_finalizes_of_gone_session(board.id, socket)
                    .unwrap();
                [items.collect(), reviews, merges]
            };
            let nothing: [Vec<String>; 3] = Default::default();
            assert_eq!(end("/sessions/third/herdr.sock"), nothing);
            let ended = |item: &Item, server: Option<&str>| {
                let ends = server == ELSEWHERE;
                ends.then(|| item.key.clone()).into_iter().collect()
            };
            let (link, round) = (link.as_deref(), round.as_deref().or(link.as_deref()));
            let expected: [Vec<String>; 3] = [
                ended(&at_work, link),
                ended(&reviewed, round),
                ended(&merged, round),
            ];
            assert_eq!(end(ELSEWHERE.unwrap()), expected, "{link:?} {round:?}");
        }
    }

    #[test]
    fn the_time_starts_anew_once_a_session_was_reached() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let other = Store::open(&path).expect("another process");
        let long_ago = "2026-01-01T00:00:00Z";
        let age = |store: &Store| {
            let age = "UPDATE unreachable_session SET since = ?1";
            store.conn.execute(age, [long_ago]).expect("age");
        };
        let mut record = |names: &[&str]| {
            let before = other.data_version().unwrap();
            let since = store.record_unreachable_sessions(&sockets(names)).unwrap();
            let written = other.data_version().unwrap() != before;
            age(&store);
            let old: Vec<bool> = since.iter().map(|(_, since)| since == long_ago).collect();
            let named: Vec<String> = since.into_iter().map(|(socket, _)| socket).collect();
            assert_eq!(named, names);
            (old, written)
        };
        assert_eq!(record(&[]), (vec![], false));
        assert_eq!(record(&["/a", "/b"]), (vec![false, false], true));
        assert_eq!(record(&["/a", "/b"]), (vec![true, true], false));
        assert_eq!(record(&["/b", "/c"]), (vec![true, false], true));
        assert_eq!(record(&["/a", "/b", "/c"]), (vec![false, true, true], true));
        assert_eq!(record(&[]), (vec![], true));
        assert_eq!(record(&["/b"]), (vec![false], true));
    }

    #[test]
    fn migration_v34_begins_without_an_unreachable_session() {
        let mut store = store();
        store
            .conn
            .execute_batch("DROP TABLE unreachable_session; PRAGMA user_version = 33;")
            .expect("downgrade");
        migrations::migrate(&store.conn).expect("migrate");
        assert_eq!(store.record_unreachable_sessions(&[]).unwrap(), []);
    }
}
