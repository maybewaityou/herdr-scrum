//! The tests that a Finalizer runs with `item finalize test`, so that the board knows whether it
//! waits for one of them.
//!
//! Whether the process of a test still exists is not known here. A sync ends those whose process
//! is gone before it asks what they mean.

use std::collections::HashMap;

use jiff::Timestamp;
use rusqlite::{Connection, params};

use super::checks::item_checks;
use super::error::StoreError;
use super::finalize::merge_of;
use super::items::query_item;
use super::merge_ahead::ahead_with_token;
use super::{Store, now_rfc3339, parse_rfc3339};
use crate::domain::{ItemChecks, ItemFinalize};

/// What a Finalizer may wait for, by the id of its round.
#[derive(Debug, Default)]
pub(super) struct FinalizerTests {
    /// The tests that it runs itself, by the id of its round.
    own: HashMap<i64, ItemChecks>,
    /// `item check`, by the id of the item.
    checks: HashMap<i64, ItemChecks>,
}

impl FinalizerTests {
    pub(super) fn load(
        conn: &Connection,
        board_id: i64,
        now: Timestamp,
    ) -> Result<Self, StoreError> {
        let mut stmt = conn.prepare_cached(
            "SELECT t.finalize_id, t.started_at, t.ended_at FROM finalizer_test t
             JOIN item_finalize f ON f.id = t.finalize_id
             JOIN item i ON i.id = f.item_id
             WHERE i.board_id = ?1 AND f.state = 'pending' AND t.started_at IS NOT NULL",
        )?;
        let tests = stmt.query_map([board_id], |row| {
            let (started, ended): (String, Option<String>) = (row.get(1)?, row.get(2)?);
            let ended = ended.as_deref().and_then(parse_rfc3339);
            let test = parse_rfc3339(&started)
                .map_or(ItemChecks::None, |at| ItemChecks::of_test(at, ended, now));
            Ok((row.get(0)?, test))
        })?;
        let mut own = HashMap::new();
        for test in tests {
            let (round, test) = test?;
            let tests: &mut ItemChecks = own.entry(round).or_default();
            *tests = test.max(*tests);
        }
        let checks = item_checks(conn, board_id)?;
        Ok(Self { own, checks })
    }

    /// Those that count for the Finalizer of this round.
    pub(super) fn of(&self, finalize: &ItemFinalize) -> ItemChecks {
        let known = |tests: &HashMap<_, _>, id| tests.get(&id).copied().unwrap_or_default();
        known(&self.own, finalize.id).max(known(&self.checks, finalize.item_id))
    }
}

impl Store {
    /// Take down that the Finalizer with this `token` is about to run a test. It counts from
    /// [`Self::begin_finalizer_test`] on. Returns its id.
    pub fn new_finalizer_test(
        &mut self,
        board_id: i64,
        key: &str,
        token: &str,
    ) -> Result<i64, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        // One that prepares the item ahead goes on with the same round when its turn comes.
        let round = match ahead_with_token(&tx, item.id, token)? {
            Some(ahead) => ahead.finalize_id,
            None => merge_of(&tx, &item, token)?.id,
        };
        tx.execute(
            "INSERT INTO finalizer_test (finalize_id) VALUES (?1)",
            [round],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    /// The test goes on from now, and its process can be told from one that is gone.
    pub fn begin_finalizer_test(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE finalizer_test SET started_at = ?1 WHERE id = ?2",
            params![now_rfc3339(), id],
        )?;
        Ok(())
    }

    /// The test has ended, or its process is gone. This only counts once.
    pub fn end_finalizer_test(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE finalizer_test SET ended_at = ?1 WHERE id = ?2 AND ended_at IS NULL",
            params![now_rfc3339(), id],
        )?;
        Ok(())
    }

    /// The tests of a board that go on, as far as the database knows.
    pub fn open_finalizer_tests(&self, board_id: i64) -> Result<Vec<i64>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT t.id FROM finalizer_test t
             JOIN item_finalize f ON f.id = t.finalize_id
             JOIN item i ON i.id = f.item_id
             WHERE i.board_id = ?1 AND t.started_at IS NOT NULL AND t.ended_at IS NULL",
        )?;
        let tests = stmt.query_map([board_id], |row| row.get(0))?;
        Ok(tests.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::AgentStatus;
    use crate::domain::agent_sync::CHECKS_GRACE_SECS;
    use crate::store::sqlite::delete_board::tests::contents;
    use crate::store::sqlite::test_support::*;
    use crate::store::{AgentStateUpdate, migrations};

    const PANE: &str = "w20:p1";
    const TOKEN: &str = "finalize-token";

    /// The only merge of a board, whose Finalizer had its brief long ago.
    fn merging(store: &mut Store) -> (i64, ItemFinalize) {
        let board = board(store);
        let item = item_in_review(store, board.id, "merge me");
        let round = start_test_finalize(store, board.id, &item.key);
        let long_ago = "2026-01-01T00:00:00Z";
        let aged = store.conn.execute(
            "UPDATE item_finalize SET requested_at = ?1, briefed_at = ?1",
            [long_ago],
        );
        assert_eq!(aged.expect("age"), 1);
        (board.id, round)
    }

    fn begin(store: &mut Store, board_id: i64) -> i64 {
        let test = store.new_finalizer_test(board_id, "S-1", TOKEN);
        let test = test.expect("a test");
        store.begin_finalizer_test(test).expect("begin");
        test
    }

    /// How long the event hook waits for the Finalizer.
    fn waits(store: &Store, board_id: i64, status: AgentStatus) -> Option<i64> {
        let live = [AgentStateUpdate {
            pane_id: Some(PANE.to_string()),
            agent_name: None,
            status,
        }];
        let wait = store.finalizer_settles_in(board_id, PANE, &live);
        wait.expect("wait").map(|wait| wait.as_secs())
    }

    /// No event says that a test is through.
    #[test]
    fn whoever_waits_for_the_finalizer_waits_for_its_test_as_well() {
        let mut store = store();
        let (board_id, _) = merging(&mut store);
        assert_eq!(waits(&store, board_id, AgentStatus::Idle), None);

        let test = begin(&mut store, board_id);
        let least = Some(CHECKS_GRACE_SECS);
        for rest in [AgentStatus::Idle, AgentStatus::Done] {
            assert_eq!(waits(&store, board_id, rest), least);
        }
        for status in [AgentStatus::Working, AgentStatus::Blocked] {
            assert_eq!(waits(&store, board_id, status), None);
        }

        store.end_finalizer_test(test).expect("end");
        let left = waits(&store, board_id, AgentStatus::Idle);
        assert!(left.is_some_and(|left| Some(left) <= least), "{left:?}");
        let aged = store.conn.execute(
            "UPDATE finalizer_test SET ended_at = '2026-01-01T00:00:00Z'",
            [],
        );
        assert_eq!(aged.expect("age"), 1);
        // The end only counts once.
        store.end_finalizer_test(test).expect("end again");
        assert_eq!(waits(&store, board_id, AgentStatus::Idle), None);
    }

    /// Until then, nobody can tell its process from one that is gone.
    #[test]
    fn a_test_counts_from_its_beginning_and_only_for_its_own_merge() {
        let mut store = store();
        let (board_id, round) = merging(&mut store);
        let of = |store: &Store| {
            let tests = FinalizerTests::load(&store.conn, board_id, Timestamp::now());
            tests.expect("load").of(&round)
        };
        let test = store.new_finalizer_test(board_id, "S-1", TOKEN);
        let test = test.expect("a test");
        assert_eq!(of(&store), ItemChecks::None);
        assert_eq!(store.open_finalizer_tests(board_id).expect("open"), [0; 0]);
        store.begin_finalizer_test(test).expect("begin");
        assert_eq!(of(&store), ItemChecks::Running);
        assert_eq!(store.open_finalizer_tests(board_id).expect("open"), [test]);

        store
            .cancel_finalize(board_id, "S-1", None)
            .expect("cancel");
        assert_eq!(of(&store), ItemChecks::None);
        let again = store.new_finalizer_test(board_id, "S-1", TOKEN);
        assert!(matches!(again, Err(StoreError::FinalizeNotFound(_))));
    }

    /// v62 is about something else, so a database that has it lacks the table.
    #[test]
    fn a_database_of_v62_gets_the_table_and_keeps_the_rest() {
        let mut store = store();
        let (board_id, _) = merging(&mut store);
        let before = "DROP TABLE finalizer_test; PRAGMA user_version = 62;";
        store.conn.execute_batch(before).expect("v62");
        let mut rest = contents(&store);

        migrations::migrate(&store.conn).expect("upgrade");
        let version = migrations::schema_version(&store.conn).expect("version");
        assert_eq!(version, migrations::SCHEMA_VERSION);
        rest.insert("finalizer_test".to_string(), vec![]);
        assert_eq!(contents(&store), rest);
        begin(&mut store, board_id);
        let least = Some(CHECKS_GRACE_SECS);
        assert_eq!(waits(&store, board_id, AgentStatus::Idle), least);
    }

    #[test]
    fn only_the_finalizer_can_run_a_test() {
        let mut store = store();
        let (board_id, _) = merging(&mut store);
        let test = store.new_finalizer_test(board_id, "S-1", "another");
        assert!(matches!(test, Err(StoreError::FinalizeTokenMismatch(_))));
    }
}
