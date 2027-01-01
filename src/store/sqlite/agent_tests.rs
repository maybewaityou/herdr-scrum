//! The tests that a Reviewer runs with `item review test` and a Finalizer with `item finalize
//! test`, and what a Developer Agent runs with `item test`, so that the board knows whether the
//! agent waits for one of them.
//!
//! Whether the process of a test still exists is not known here. A sync ends those whose process
//! is gone before it asks what they mean.

use std::collections::HashMap;

use jiff::{SignedDuration, Timestamp};
use rusqlite::{Connection, Row, params};

use super::checks::item_checks;
use super::error::StoreError;
use super::finalize::merge_of;
use super::items::query_item;
use super::merge_ahead::ahead_with_token;
use super::reviews::review_of;
use super::{Store, now_rfc3339, parse_rfc3339};
use crate::domain::{ItemChecks, ItemFinalize, ItemReview, Status};

/// Who runs a test for a round. It counts for the round that the agent is there for. What a
/// Developer Agent runs counts for its item, see [`Store::new_item_test`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tester {
    Reviewer,
    Finalizer,
}

/// What the Reviewers and Finalizers of a board may wait for.
#[derive(Debug, Default)]
pub(super) struct AgentTests {
    /// The tests that they run themselves, by the id of their round.
    own: HashMap<(Tester, i64), ItemChecks>,
    /// `item check`, by the id of the item.
    checks: HashMap<i64, ItemChecks>,
}

/// What a test means for its agent, from a row with `started_at` and `ended_at`.
fn map_test(row: &Row<'_>, now: Timestamp, limit: SignedDuration) -> rusqlite::Result<ItemChecks> {
    let started: String = row.get("started_at")?;
    let ended: Option<String> = row.get("ended_at")?;
    let ended = ended.as_deref().and_then(parse_rfc3339);
    Ok(parse_rfc3339(&started).map_or(ItemChecks::None, |at| {
        ItemChecks::of_test(at, ended, now, limit)
    }))
}

/// What the Developer Agents of a board run with `item test` in this round of work: the ids of the
/// item and of the test, and what that means as of `now`, with `limit` how long a test counts.
fn item_tests(
    conn: &Connection,
    board_id: i64,
    now: Timestamp,
    limit: SignedDuration,
) -> Result<Vec<(i64, i64, ItemChecks)>, StoreError> {
    let mut stmt = conn.prepare_cached(
        "SELECT t.item_id, t.id, t.started_at, t.ended_at
         FROM finalizer_test t JOIN item i ON i.id = t.item_id
         WHERE i.board_id = ?1 AND t.superseded_at IS NULL AND t.started_at IS NOT NULL",
    )?;
    let tests = stmt.query_map([board_id], |row| {
        Ok((row.get(0)?, row.get(1)?, map_test(row, now, limit)?))
    })?;
    Ok(tests.collect::<rusqlite::Result<_>>()?)
}

/// What the Developer Agents of a board may wait for, by the id of the item: the checks of that,
/// and what they run with `item test`. The latter says nothing about a Reviewer or a Finalizer, so
/// [`item_checks`] does not have it.
pub(super) fn developer_tests(
    conn: &Connection,
    board_id: i64,
    now: Timestamp,
    limit: SignedDuration,
) -> Result<HashMap<i64, ItemChecks>, StoreError> {
    let mut all = item_checks(conn, board_id)?;
    for (item_id, _, test) in item_tests(conn, board_id, now, limit)? {
        let tests = all.entry(item_id).or_default();
        *tests = test.max(*tests);
    }
    Ok(all)
}

/// The tests that Developer Agents may wait for now, as far as the database knows, each with the
/// id of its item before its own.
pub(super) fn running_item_tests(
    conn: &Connection,
    board_id: i64,
    now: Timestamp,
    limit: SignedDuration,
) -> Result<Vec<(i64, i64)>, StoreError> {
    let tests = item_tests(conn, board_id, now, limit)?.into_iter();
    let running = tests.filter(|(_, _, test)| *test == ItemChecks::Running);
    Ok(running.map(|(item_id, id, _)| (item_id, id)).collect())
}

/// Let what an agent has run with `item test` so far count no longer, because another round of
/// work on the item begins. It may still go on.
pub(super) fn supersede_item_tests(conn: &Connection, item_id: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE finalizer_test SET superseded_at = ?1
         WHERE item_id = ?2 AND superseded_at IS NULL",
        params![now_rfc3339(), item_id],
    )?;
    Ok(())
}

impl AgentTests {
    pub(super) fn load(
        conn: &Connection,
        board_id: i64,
        now: Timestamp,
        limit: SignedDuration,
    ) -> Result<Self, StoreError> {
        let mut stmt = conn.prepare_cached(
            "SELECT t.review_id, t.finalize_id, t.started_at, t.ended_at FROM finalizer_test t
             LEFT JOIN item_review r ON r.id = t.review_id
             LEFT JOIN item_finalize f ON f.id = t.finalize_id
             JOIN item i ON i.id = COALESCE(r.item_id, f.item_id)
             WHERE i.board_id = ?1 AND COALESCE(r.state, f.state) = 'pending'
               AND t.started_at IS NOT NULL",
        )?;
        let tests = stmt.query_map([board_id], |row| {
            let round = match row.get(0)? {
                Some(review) => (Tester::Reviewer, review),
                None => (Tester::Finalizer, row.get(1)?),
            };
            Ok((round, map_test(row, now, limit)?))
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

    /// Those that count for the Reviewer of this round.
    fn of_review(&self, review: &ItemReview) -> ItemChecks {
        self.of_round((Tester::Reviewer, review.id), review.item_id)
    }

    /// Those that count for the Finalizer of this round.
    pub(super) fn of_merge(&self, finalize: &ItemFinalize) -> ItemChecks {
        self.of_round((Tester::Finalizer, finalize.id), finalize.item_id)
    }

    fn of_round(&self, round: (Tester, i64), item_id: i64) -> ItemChecks {
        let own = self.own.get(&round).copied().unwrap_or_default();
        let checks = self.checks.get(&item_id).copied().unwrap_or_default();
        own.max(checks)
    }
}

impl Store {
    /// Take down that the agent with this `token` is about to run a test. It counts from
    /// [`Self::begin_agent_test`] on. Returns its id.
    pub fn new_agent_test(
        &mut self,
        board_id: i64,
        tester: Tester,
        key: &str,
        token: &str,
    ) -> Result<i64, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        let (review, merge) = match tester {
            Tester::Reviewer => (Some(review_of(&tx, &item, token)?.id), None),
            // One that prepares the item ahead goes on with the same round when its turn comes.
            Tester::Finalizer => match ahead_with_token(&tx, item.id, token)? {
                Some(ahead) => (None, Some(ahead.finalize_id)),
                None => (None, Some(merge_of(&tx, &item, token)?.id)),
            },
        };
        tx.execute(
            "INSERT INTO finalizer_test (review_id, finalize_id) VALUES (?1, ?2)",
            [review, merge],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    /// The same for what the Developer Agent of an item is about to run with `item test`. `None` if
    /// nobody works on the item now, so that nobody can wait for it.
    ///
    /// It does not matter who runs it, as with the checks: its pane does not always tell the agent
    /// from somebody else, and the agent would count as stopped then.
    pub fn new_item_test(&mut self, board_id: i64, key: &str) -> Result<Option<i64>, StoreError> {
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
        if !matches!(item.status, Status::InProgress | Status::Blocked) {
            return Ok(None);
        }
        tx.execute(
            "INSERT INTO finalizer_test (item_id) VALUES (?1)",
            [item.id],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(Some(id))
    }

    /// The test goes on from now, and its process can be told from one that is gone.
    pub fn begin_agent_test(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE finalizer_test SET started_at = ?1 WHERE id = ?2",
            params![now_rfc3339(), id],
        )?;
        Ok(())
    }

    /// The test has ended, or its process is gone. This only counts once.
    pub fn end_agent_test(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE finalizer_test SET ended_at = ?1 WHERE id = ?2 AND ended_at IS NULL",
            params![now_rfc3339(), id],
        )?;
        Ok(())
    }

    /// The tests of a board that go on, as far as the database knows, also those that do not count
    /// any more.
    #[cfg(test)]
    pub fn open_agent_tests(&self, board_id: i64) -> Result<Vec<i64>, StoreError> {
        let tests = self.open_agent_tests_with_items(board_id)?;
        Ok(tests.into_iter().map(|(test, _)| test).collect())
    }

    /// The same, each with the id of the item it belongs to.
    pub fn open_agent_tests_with_items(
        &self,
        board_id: i64,
    ) -> Result<Vec<(i64, i64)>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT t.id, COALESCE(t.item_id, r.item_id, f.item_id) FROM finalizer_test t
             LEFT JOIN item_review r ON r.id = t.review_id
             LEFT JOIN item_finalize f ON f.id = t.finalize_id
             JOIN item i ON i.id = COALESCE(t.item_id, r.item_id, f.item_id)
             WHERE i.board_id = ?1 AND t.started_at IS NOT NULL AND t.ended_at IS NULL",
        )?;
        let tests = stmt.query_map([board_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(tests.collect::<rusqlite::Result<_>>()?)
    }

    /// What the Reviewer of a pending round may wait for if it has ended its turn, as of `now`,
    /// with `limit` how long a test counts.
    pub fn tests_of_reviewer(
        &self,
        board_id: i64,
        review: &ItemReview,
        now: Timestamp,
        limit: SignedDuration,
    ) -> Result<ItemChecks, StoreError> {
        let tests = AgentTests::load(&self.conn, board_id, now, limit)?;
        Ok(tests.of_review(review))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use jiff::SignedDuration;

    use crate::domain::agent_sync::CHECKS_GRACE_SECS;
    use crate::domain::{AgentStatus, Item, SettlesIn};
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
        let test = store.new_agent_test(board_id, Tester::Finalizer, "S-1", TOKEN);
        let test = test.expect("a test");
        store.begin_agent_test(test).expect("begin");
        test
    }

    /// How long the event hook waits for the Finalizer.
    fn waits(store: &Store, board_id: i64, status: AgentStatus) -> Option<i64> {
        let live = [AgentStateUpdate {
            pane_id: Some(PANE.to_string()),
            agent_name: None,
            status,
        }];
        let wait = store.finalizer_settles_in(
            board_id,
            PANE,
            &live,
            Timestamp::now(),
            crate::domain::DEFAULT_TEST_LIMIT,
        );
        wait.expect("wait")
            .and_then(|wait| wait.wait())
            .map(|wait| wait.as_secs())
    }

    fn wait_of(store: &Store, board_id: i64, status: AgentStatus) -> SettlesIn {
        let live = [AgentStateUpdate {
            pane_id: Some(PANE.to_string()),
            agent_name: None,
            status,
        }];
        store
            .finalizer_settles_in(
                board_id,
                PANE,
                &live,
                Timestamp::now(),
                crate::domain::DEFAULT_TEST_LIMIT,
            )
            .expect("wait")
            .expect("a wait")
    }

    /// No event says that a test is through.
    #[test]
    fn whoever_waits_for_the_finalizer_waits_for_its_test_as_well() {
        let mut store = store();
        let (board_id, _) = merging(&mut store);
        // Nothing holds it back, so the hook looks again at once, not never.
        assert_eq!(waits(&store, board_id, AgentStatus::Idle), Some(0));

        let test = begin(&mut store, board_id);
        let least = Some(CHECKS_GRACE_SECS);
        for rest in [AgentStatus::Idle, AgentStatus::Done] {
            assert_eq!(waits(&store, board_id, rest.clone()), least);
            let wait = wait_of(&store, board_id, rest);
            assert!(wait.checks_running.is_some(), "{wait:?}");
            assert_eq!(wait.checks_ended, None);
            assert_eq!(wait.settle, None);
        }
        for status in [AgentStatus::Working, AgentStatus::Blocked] {
            assert_eq!(waits(&store, board_id, status), None);
        }

        store.end_agent_test(test).expect("end");
        let left = waits(&store, board_id, AgentStatus::Idle);
        assert!(left.is_some_and(|left| Some(left) <= least), "{left:?}");
        let wait = wait_of(&store, board_id, AgentStatus::Idle);
        assert!(wait.checks_ended.is_some(), "{wait:?}");
        assert_eq!(wait.checks_running, None);
        let aged = store.conn.execute(
            "UPDATE finalizer_test SET ended_at = '2026-01-01T00:00:00Z'",
            [],
        );
        assert_eq!(aged.expect("age"), 1);
        // The end only counts once: no test holds it back any more.
        store.end_agent_test(test).expect("end again");
        assert_eq!(waits(&store, board_id, AgentStatus::Idle), Some(0));
    }

    /// Until then, nobody can tell its process from one that is gone.
    #[test]
    fn a_test_counts_from_its_beginning_and_only_for_its_own_merge() {
        let mut store = store();
        let (board_id, round) = merging(&mut store);
        let of = |store: &Store| {
            let tests = AgentTests::load(
                &store.conn,
                board_id,
                Timestamp::now(),
                crate::domain::DEFAULT_TEST_LIMIT,
            );
            tests.expect("load").of_merge(&round)
        };
        let test = store.new_agent_test(board_id, Tester::Finalizer, "S-1", TOKEN);
        let test = test.expect("a test");
        assert_eq!(of(&store), ItemChecks::None);
        assert_eq!(store.open_agent_tests(board_id).expect("open"), [0; 0]);
        store.begin_agent_test(test).expect("begin");
        assert_eq!(of(&store), ItemChecks::Running);
        assert_eq!(store.open_agent_tests(board_id).expect("open"), [test]);

        store
            .cancel_finalize(board_id, "S-1", None)
            .expect("cancel");
        assert_eq!(of(&store), ItemChecks::None);
        let again = store.new_agent_test(board_id, Tester::Finalizer, "S-1", TOKEN);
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
        let test = store.new_agent_test(board_id, Tester::Finalizer, "S-1", "another");
        assert!(matches!(test, Err(StoreError::FinalizeTokenMismatch(_))));
    }

    /// Both rounds have the same id, and a test counts for one of them only.
    #[test]
    fn a_test_of_a_reviewer_counts_for_its_own_review() {
        let mut store = store();
        let board = board(&mut store);
        let item = item_in_review(&mut store, board.id, "review me");
        let review = start_test_review(&mut store, board.id, &item.key);
        let (key, token) = (&*item.key, "secret-token");
        let begin = |store: &mut Store| {
            let test = store.new_agent_test(board.id, Tester::Reviewer, key, token);
            let test = test.expect("a test");
            store.begin_agent_test(test).expect("begin");
            test
        };
        let of = |store: &Store, review| {
            let tests = store.tests_of_reviewer(
                board.id,
                review,
                Timestamp::now(),
                crate::domain::DEFAULT_TEST_LIMIT,
            );
            tests.expect("load")
        };
        assert_eq!(of(&store, &review), ItemChecks::None);
        let test = begin(&mut store);
        assert_eq!(of(&store, &review), ItemChecks::Running);
        assert_eq!(store.open_agent_tests(board.id).expect("open"), [test]);
        store.end_agent_test(test).expect("end");
        assert!(matches!(of(&store, &review), ItemChecks::Ended(_)));

        let wrong = store.new_agent_test(board.id, Tester::Reviewer, key, "another");
        assert!(matches!(wrong, Err(StoreError::ReviewTokenMismatch(_))));
        let merge = store.new_agent_test(board.id, Tester::Finalizer, key, token);
        assert!(matches!(merge, Err(StoreError::FinalizeNotFound(_))));
        begin(&mut store);
        store
            .cancel_review(board.id, key, None, None)
            .expect("cancel");
        assert_eq!(of(&store, &review), ItemChecks::None);
        let late = store.new_agent_test(board.id, Tester::Reviewer, key, token);
        assert!(matches!(late, Err(StoreError::ReviewNotFound(_))));

        let merge = start_test_finalize(&mut store, board.id, key);
        assert_eq!(merge.id, review.id);
        let tests = AgentTests::load(
            &store.conn,
            board.id,
            Timestamp::now(),
            crate::domain::DEFAULT_TEST_LIMIT,
        );
        assert_eq!(tests.expect("load").of_merge(&merge), ItemChecks::None);
    }

    /// The table of v63 only has tests of Finalizers. One of them goes on during the upgrade.
    #[test]
    fn a_database_of_v66_keeps_its_tests_and_takes_those_of_all_agents() {
        let mut store = store();
        let (board_id, _) = merging(&mut store);
        let before = "DROP TABLE finalizer_test;
             CREATE TABLE finalizer_test (
               id INTEGER PRIMARY KEY,
               finalize_id INTEGER NOT NULL REFERENCES item_finalize(id),
               started_at TEXT,
               ended_at TEXT
             );
             CREATE INDEX idx_finalizer_test_round ON finalizer_test(finalize_id);
             INSERT INTO finalizer_test
               SELECT 7, id, '2026-12-31T10:00:00Z', '2026-12-31T10:05:00Z' FROM item_finalize;
             INSERT INTO finalizer_test (id, finalize_id, started_at)
               SELECT 8, id, strftime('%Y-%m-%dT%H:%M:%SZ', 'now') FROM item_finalize;
             PRAGMA user_version = 66;";
        store.conn.execute_batch(before).expect("v66");
        let mut rest = contents(&store);

        migrations::migrate(&store.conn).expect("upgrade");
        let version = migrations::schema_version(&store.conn).expect("version");
        assert_eq!(version, migrations::SCHEMA_VERSION);
        for test in rest.get_mut("finalizer_test").expect("the table") {
            // Of a review, of an item, and not superseded.
            test.push_str("|Null|Null|Null");
        }
        assert_eq!(contents(&store), rest);
        let indexes: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_schema
                 WHERE type = 'index' AND tbl_name = 'finalizer_test'",
                [],
                |row| row.get(0),
            )
            .expect("indexes");
        assert_eq!(indexes, 3);
        assert_eq!(store.open_agent_tests(board_id).expect("open"), [8]);
        let least = Some(CHECKS_GRACE_SECS);
        assert_eq!(waits(&store, board_id, AgentStatus::Idle), least);

        let item = item_in_review(&mut store, board_id, "review me");
        start_test_review(&mut store, board_id, &item.key);
        let test = store.new_agent_test(board_id, Tester::Reviewer, &item.key, "secret-token");
        assert_eq!(test.expect("a test"), 9);
        store
            .move_item(board_id, &item.key, Status::InProgress)
            .expect("move");
        let test = store.new_item_test(board_id, &item.key).expect("a test");
        assert_eq!(test, Some(10));
        for of_nobody_or_two in [
            "(NULL, NULL, NULL)",
            "(1, 1, NULL)",
            "(1, NULL, 1)",
            "(NULL, 1, 1)",
            "(1, 1, 1)",
        ] {
            let insert = format!(
                "INSERT INTO finalizer_test (review_id, finalize_id, item_id)
                 VALUES {of_nobody_or_two}"
            );
            assert!(store.conn.execute(&insert, []).is_err(), "{insert}");
        }
    }

    const DEVELOPER: &str = "w9:p1";

    /// S-1 is In Progress. Its agent was started long ago and has run an `item test`, which goes on.
    fn developing() -> (Store, i64, Item, i64) {
        let mut store = store();
        let board_id = board(&mut store).id;
        let key = ready_item(&mut store, board_id);
        store
            .start_item_link(board_id, &key, "w9", DEVELOPER, None, "scrum-s-1")
            .expect("start");
        store
            .backdate_item(board_id, &key, "2026-12-01T00:00:00Z")
            .expect("backdate");
        let test = begin_item_test(&mut store, board_id);
        let item = store.get_item(board_id, &key).expect("look up");
        (store, board_id, item.expect("S-1"), test)
    }

    fn begin_item_test(store: &mut Store, board_id: i64) -> i64 {
        let test = store.new_item_test(board_id, "S-1").expect("a test");
        let test = test.expect("somebody works on S-1");
        store.begin_agent_test(test).expect("begin");
        test
    }

    fn developer(status: &str) -> [AgentStateUpdate; 1] {
        [AgentStateUpdate {
            pane_id: Some(DEVELOPER.to_string()),
            agent_name: None,
            status: AgentStatus::parse(status),
        }]
    }

    /// Where a sync moves S-1 while its agent is like this.
    fn moves_to(store: &mut Store, board_id: i64, status: &str) -> Option<Status> {
        let changes = store.apply_agent_states(board_id, &developer(status));
        changes.expect("sync").pop().map(|change| change.to)
    }

    fn set_times(store: &Store, column: &str, at: Timestamp) {
        let set = format!("UPDATE finalizer_test SET {column} = ?1");
        let set = store.conn.execute(&set, [super::super::rfc3339(at)]);
        assert!(set.expect("set") > 0);
    }

    #[test]
    fn a_developer_that_waits_for_its_test_has_not_stopped() {
        for rest in ["idle", "done"] {
            let (mut store, board_id, item, test) = developing();
            let waiting = |store: &Store, status: &str| {
                let waiting = store.agents_waiting_for_tests(
                    board_id,
                    &developer(status),
                    crate::domain::DEFAULT_TEST_LIMIT,
                );
                waiting.expect("read")
            };
            let hook_waits = |store: &Store| {
                let (live, now) = (developer(rest), Timestamp::now());
                let wait = store.agent_settles_in(
                    board_id,
                    DEVELOPER,
                    &live,
                    now,
                    crate::domain::DEFAULT_TEST_LIMIT,
                );
                wait.expect("wait").expect("a wait")
            };
            assert_eq!(moves_to(&mut store, board_id, rest), None);
            let wait = hook_waits(&store);
            assert_eq!(
                wait.wait().map(|wait| wait.as_secs()),
                Some(CHECKS_GRACE_SECS)
            );
            assert!(wait.checks_running.is_some(), "{wait:?}");
            assert_eq!(wait.checks_ended, None);
            assert_eq!(wait.settle, None);
            assert_eq!(waiting(&store, rest), [(item.id, test)]);
            for at_work in ["working", "blocked", "unknown"] {
                assert_eq!(waiting(&store, at_work), []);
            }

            store.end_agent_test(test).expect("end");
            assert_eq!(moves_to(&mut store, board_id, rest), None);
            let wait = hook_waits(&store);
            assert!(wait.checks_ended.is_some(), "{wait:?}");
            assert!(
                wait.wait()
                    .is_some_and(|left| left.as_secs() <= CHECKS_GRACE_SECS)
            );
            assert_eq!(waiting(&store, rest), []);

            let ended = Timestamp::now() - SignedDuration::from_secs(CHECKS_GRACE_SECS);
            set_times(&store, "ended_at", ended);
            let to_review = Some(Status::Review);
            assert_eq!(moves_to(&mut store, board_id, rest), to_review);
        }
    }

    #[test]
    fn a_developer_does_not_wait_longer_than_an_hour_for_one_test() {
        let (mut store, board_id, item, test) = developing();
        let now = Timestamp::now();
        set_times(&store, "started_at", now - SignedDuration::from_mins(59));
        assert_eq!(moves_to(&mut store, board_id, "idle"), None);

        set_times(&store, "started_at", now - SignedDuration::from_mins(60));
        let waiting = store.agents_waiting_for_tests(
            board_id,
            &developer("idle"),
            crate::domain::DEFAULT_TEST_LIMIT,
        );
        assert_eq!(waiting.expect("read"), []);
        // Another one that it has begun since counts for itself.
        let next = begin_item_test(&mut store, board_id);
        assert_eq!(moves_to(&mut store, board_id, "idle"), None);
        let waiting = store.agents_waiting_for_tests(
            board_id,
            &developer("idle"),
            crate::domain::DEFAULT_TEST_LIMIT,
        );
        assert_eq!(waiting.expect("read"), [(item.id, next)]);

        set_times(&store, "started_at", now - SignedDuration::from_mins(60));
        let to_review = Some(Status::Review);
        assert_eq!(moves_to(&mut store, board_id, "idle"), to_review);
        // Their processes are still there.
        let open = store.open_agent_tests(board_id).expect("open");
        assert_eq!(open, [test, next]);
    }

    /// It can still go on when its agent has reported.
    #[test]
    fn a_test_of_a_developer_says_nothing_about_a_reviewer_or_a_finalizer() {
        let (mut store, board_id, item, _) = developing();
        store
            .move_item(board_id, &item.key, Status::Review)
            .expect("move");
        let review = start_test_review(&mut store, board_id, &item.key);
        let now = Timestamp::now();
        let tests =
            store.tests_of_reviewer(board_id, &review, now, crate::domain::DEFAULT_TEST_LIMIT);
        assert_eq!(tests.expect("load"), ItemChecks::None);
        store
            .cancel_review(board_id, &item.key, None, None)
            .expect("cancel");
        let merge = start_test_finalize(&mut store, board_id, &item.key);
        let tests = AgentTests::load(
            &store.conn,
            board_id,
            now,
            crate::domain::DEFAULT_TEST_LIMIT,
        )
        .expect("load");
        assert_eq!(tests.of_merge(&merge), ItemChecks::None);
    }

    #[test]
    fn a_test_from_an_earlier_round_of_work_excuses_nobody() {
        let (mut store, board_id, item, test) = developing();
        // An Impediment only interrupts a round.
        store
            .block_item(board_id, &item.key, None, None)
            .expect("block");
        store
            .unblock_item(board_id, &item.key, None, None)
            .expect("unblock");
        assert_eq!(moves_to(&mut store, board_id, "working"), None);
        assert_eq!(moves_to(&mut store, board_id, "done"), None);

        for to in [Status::Review, Status::InProgress] {
            store.move_item(board_id, &item.key, to).expect("move");
        }
        assert_eq!(moves_to(&mut store, board_id, "working"), None);
        // Whoever looks for processes that are gone still finds it.
        let open = store.open_agent_tests(board_id).expect("open");
        assert_eq!(open, [test]);
        let to_review = Some(Status::Review);
        assert_eq!(moves_to(&mut store, board_id, "done"), to_review);
    }

    #[test]
    fn only_a_test_for_an_item_that_somebody_works_on_is_taken_down() {
        let (mut store, board_id, item, _) = developing();
        for (to, is_taken_down) in [
            (Status::Blocked, true),
            (Status::InProgress, true),
            (Status::Review, false),
            (Status::Done, false),
            (Status::Cancelled, false),
            (Status::Backlog, false),
            (Status::Ready, false),
        ] {
            let moved = store.conn.execute(
                "UPDATE item SET status = ?1 WHERE id = ?2",
                params![to.as_str(), item.id],
            );
            assert_eq!(moved.expect("move"), 1);
            let test = store.new_item_test(board_id, &item.key).expect("ask");
            assert_eq!(test.is_some(), is_taken_down, "{to:?}");
        }
        let unknown = store.new_item_test(board_id, "S-9");
        assert!(matches!(unknown, Err(StoreError::ItemNotFound(_))));
    }
}
