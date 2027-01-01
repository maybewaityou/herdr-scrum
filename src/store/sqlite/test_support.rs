//! Fixtures shared by the store tests.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{LazyLock, Mutex, PoisonError};

use rusqlite::backup::Backup;
use rusqlite::{Connection, params};

use super::Store;
use super::agents::this_server;
use super::delete_board::ROWS_OF_A_BOARD;
use super::delete_board::tests::board_with_everything;
use super::finalize::NewFinalize;
use super::reviews::NewReview;
use crate::domain::{
    Board, HubLink, Item, ItemFinalize, ItemKind, ItemReview, Machine, NewItem, Status,
};
use crate::store::migrations;
use crate::test_dispatch::{self, TestDispatch};

thread_local! {
    static MIGRATES_EVERY_STEP: Cell<bool> = const { Cell::new(false) };
}

/// Have this thread bring new databases through every version, as the program does it.
pub(super) fn migrate_every_step() {
    MIGRATES_EVERY_STEP.set(true);
}

/// Give a new database the tables that all migrations together lead to. Nearly every test has
/// one of its own, and the migrations would take most of the time of those that are fast.
pub(super) fn fill_if_new(conn: &mut Connection) -> rusqlite::Result<()> {
    /// It went through all migrations.
    static MIGRATED: LazyLock<Mutex<Connection>> = LazyLock::new(|| {
        let conn = Connection::open_in_memory().expect("open");
        migrations::migrate(&conn).expect("migrate");
        Mutex::new(conn)
    });

    let tables = "SELECT count(*) FROM sqlite_master";
    let tables: i64 = conn.query_row(tables, [], |row| row.get(0))?;
    let is_new = tables == 0 && migrations::schema_version(conn)? == 0;
    if !is_new || MIGRATES_EVERY_STEP.get() {
        return Ok(());
    }
    // A test that has failed meanwhile has only read from it.
    let migrated = MIGRATED.lock().unwrap_or_else(PoisonError::into_inner);
    Backup::new(&migrated, conn)?.step(-1).map(|_| ())
}

pub(super) fn store() -> Store {
    Store::open_in_memory().expect("in-memory store")
}

/// Create a database that the first version left behind, with one item.
pub(super) fn v1_database(path: &Path) {
    let conn = Connection::open(path).expect("open v1");
    conn.execute_batch(include_str!("../../../tests/fixtures/scrum-v1.sql"))
        .expect("v1 schema");
}

/// Create a database as version 0.3.0 left it, with two boards and their history.
pub(super) fn v20_database(path: &Path) {
    let conn = Connection::open(path).expect("open v20");
    conn.execute_batch("PRAGMA foreign_keys = ON;")
        .expect("foreign keys");
    conn.execute_batch(include_str!("../../../tests/fixtures/scrum-v20.sql"))
        .expect("v20 database");
}

pub(super) fn board(store: &mut Store) -> Board {
    store
        .get_or_create_board("demo", "Demo", None)
        .expect("board")
}

/// A [`board_with_everything`] whose own row, sprints, items and all that is about them have
/// something else than the default in each column, if only in one row.
pub fn board_with_every_column(store: &mut Store, slug: &str) -> Board {
    let board = board_with_everything(store, slug);
    let id = board.id;
    let sprint = format!("(SELECT MIN(id) FROM sprint WHERE board_id = {id})");
    let parent = format!("(SELECT id FROM item WHERE board_id = {id} AND key = 'S-1')");
    let child = format!("(SELECT id FROM item WHERE board_id = {id} AND key = 'S-2')");
    store
        .conn
        .execute_batch(&format!(
            "UPDATE board SET repo_root = '/repo/{slug}', archived_at = '2026-12-30',
                              workspace_id = 'w1'
               WHERE id = {id};
             UPDATE sprint SET goal = 'ship', velocity_points = 5, closed_at = '2026-12-28',
                               requirements_path = 'docs/s1.md', capacity_points = 8,
                               committed_points = 7, goal_met = 'partial', goal_note = 'half',
                               goal_items_done = 1, goal_items_total = 2, cancel_reason = 'late',
                               scope_added_points = 3, scope_removed_points = 2,
                               review_held_at = '2026-12-27', retro_held_at = '2026-12-28'
               WHERE id = {sprint};
             INSERT INTO sprint (board_id, name, starts_on, ends_on, state, created_at)
               VALUES ({id}, 's2', '', '', 'active', '');
             INSERT INTO sprint_snapshot VALUES (last_insert_rowid(), '2026-12-28', 4, 1);
             UPDATE item SET description = 'how', acceptance = 'when', priority = 1, points = 3,
                             workspace_id = 'w1', pane_id = 'w1:p1', tab_id = 'w1:t1',
                             agent_name = 'agent', blocked_by = 'human', labels = '[\"api\"]',
                             external_ref = 'gh:1', completed_at = '2026-12-28', rank = 7,
                             awaiting_agent_work = 1, due_on = '2026-12-31',
                             estimate_minutes = 60, spent_minutes = 30, goal_item = 1,
                             base_branch = 'main', machine = 'air', always_worktree = 1,
                             branch = 'scrum/there/s-1', difficulty = 'hard',
                             agent_waiting_since = '2026-12-28'
               WHERE id = {parent};
             UPDATE item SET labels = '[]' WHERE id = {child};
             UPDATE item_event SET from_status = 'ready', to_status = 'in_progress', note = 'go',
                                   by_human = 1, announced_at = '2026-12-28'
               WHERE item_id = {parent};
             INSERT INTO item_event (item_id, at, kind, payload_json)
               VALUES ({parent}, '', 'added_to_sprint', json_object('sprint_id', {sprint})),
                      ({child}, '', 'removed_from_sprint', json_object('sprint_id', {sprint})),
                      ({child}, '', 'rework_requested',
                       '{{\"kind\":\"review\",\"agent_kind\":\"claude\"}}');
             UPDATE item_dependency SET unmerged_branch = 'scrum/there/s-1', unmerged_base = 'main'
               WHERE blocked_id = {child};
             UPDATE follow_up SET agent = 'agent', settled_at = '2026-12-28'
               WHERE item_id = {parent};
             UPDATE product_goal SET state = 'achieved', closed_at = '2026-12-28', note = 'yes'
               WHERE board_id = {id};"
        ))
        .expect("a value in every column");
    store.board_by_id(id).expect("look up").expect("the board")
}

/// What one column has in the rows of a board, in SQL.
#[derive(Debug, PartialEq, Eq)]
pub struct StoredColumn {
    /// What it has if nobody says anything else.
    pub default: String,
    pub values: Vec<String>,
}

/// The columns of all tables with rows of a board, by their table and name, such as
/// `item.title`. The id of a row is given as its place among those of the board, such as `item#2`:
/// two boards with the same content have the same columns.
pub fn columns_of_board(store: &Store, board: &Board) -> BTreeMap<String, StoredColumn> {
    let strings = |sql: &str, params: &[&dyn rusqlite::ToSql]| -> Vec<Vec<String>> {
        let mut stmt = store.conn.prepare(sql).expect(sql);
        let columns = stmt.column_count();
        let rows = stmt.query_map(params, |row| (0..columns).map(|at| row.get(at)).collect());
        rows.expect(sql).collect::<Result<_, _>>().expect(sql)
    };
    let place = |table: &str, id: &str| {
        let (_, those_of_the_board) = ROWS_OF_A_BOARD
            .iter()
            .find(|(name, _)| *name == table)
            .expect("a table of the board");
        format!(
            "'{table}#' || (SELECT COUNT(*) FROM {table} AS other
                            WHERE ({those_of_the_board}) AND other.id <= {id})"
        )
    };
    let mut found = BTreeMap::new();
    for (table, those_of_the_board) in ROWS_OF_A_BOARD {
        let columns = "SELECT c.name, COALESCE(c.dflt_value, 'NULL'), COALESCE(k.\"table\", '')
                       FROM pragma_table_info(?1) c
                       LEFT JOIN pragma_foreign_key_list(?1) k ON k.\"from\" = c.name";
        for column in strings(columns, &[table]) {
            let [name, default, refers_to] = &column[..] else {
                unreachable!("three columns");
            };
            let own = format!("row_.{name}");
            let value = match (name.as_str(), refers_to.as_str()) {
                ("payload_json", _) => {
                    let sprint = format!("json_extract({own}, '$.sprint_id')");
                    let place = place("sprint", &sprint);
                    format!("iif({sprint} IS NULL, quote({own}), {place})")
                }
                ("id", "") => place(table, &own),
                (_, "") => format!("quote({own})"),
                (_, other) => format!("iif({own} IS NULL, 'NULL', {})", place(other, &own)),
            };
            let values = format!(
                "SELECT {value} FROM {table} AS row_ WHERE {those_of_the_board} ORDER BY rowid"
            );
            let default = strings(&format!("SELECT quote({default})"), &[]).remove(0);
            let column = StoredColumn {
                default: default.concat(),
                values: strings(&values, &[&board.id]).concat(),
            };
            found.insert(format!("{table}.{name}"), column);
        }
    }
    found
}

/// Connect to the Hub as in [`HubLink::sample`].
pub fn connect_to_sample_hub(store: &mut Store) {
    let link = HubLink::sample(jiff::Timestamp::now());
    let (id, name) = (&link.machine_id, &link.name);
    store
        .connect_hub(id, name, link.can_invite, &link.machines)
        .expect("connect");
}

/// Connect to a Hub that knows the Machines `mac` and `mini`. This computer is `me`.
pub(super) fn connect_as(store: &mut Store, me: &str) {
    let machines = ["mac", "mini"].map(|name| Machine {
        id: format!("m_{name}"),
        name: name.to_string(),
        online: true,
        ..Machine::default()
    });
    store
        .connect_hub(&format!("m_{me}"), me, me == "mac", &machines)
        .expect("connect");
}

/// This computer is the Main Machine `mac` of the board, and a new item is at `mini`, where its
/// agent has started.
pub fn dispatched_to_mini(store: &mut Store, board: &Board) -> TestDispatch {
    connect_as(store, "mac");
    store.share_board(board.id, "b_1").expect("share");
    let key = ready_item(store, board.id);
    test_dispatch::dispatched(&store.conn, &key, "mini")
}

/// Only a Machine without a Difficulty Limit takes the item `key` from now on.
pub fn rate_hard(store: &Store, key: &str) {
    let rate = "UPDATE item SET difficulty = 'hard' WHERE key = ?1";
    store.conn.execute(rate, [key]).expect("rate the item");
}

/// This computer is `mini`, and the board has a new item that came from `mac`, whose agent is
/// at work in [`test_dispatch::PANE`].
pub fn received_from_mac(store: &mut Store, board: &Board) -> TestDispatch {
    connect_as(store, "mini");
    let dispatch = TestDispatch {
        key: ready_item(store, board.id),
        ..TestDispatch::default()
    };
    test_dispatch::received(&store.conn, &dispatch);
    dispatch
}

pub(super) fn new_item(title: &str, points: Option<u32>) -> NewItem {
    NewItem {
        kind: ItemKind::Task,
        title: title.to_string(),
        description: None,
        acceptance: None,
        priority: 3,
        points,
        difficulty: None,
        labels: vec!["test".to_string()],
        external_ref: None,
        workspace_id: None,
        pane_id: None,
        tab_id: None,
        agent_name: None,
        due_on: None,
        estimate_minutes: None,
        spent_minutes: None,
        goal_item: false,
        machine: None,
    }
}

pub(super) fn walk_to_done(store: &mut Store, board_id: i64, key: &str) {
    for status in [
        Status::Ready,
        Status::InProgress,
        Status::Review,
        Status::Done,
    ] {
        store.move_item(board_id, key, status).expect("move");
    }
}

pub(super) fn item_in_review(store: &mut Store, board_id: i64, title: &str) -> Item {
    let item = store
        .create_item(board_id, &new_item(title, Some(2)), None)
        .expect("item");
    store.move_item(board_id, &item.key, Status::Ready).unwrap();
    store
        .start_item_link(board_id, &item.key, "w9", "w9:p1", None, "scrum-s-1")
        .expect("start link");
    store
        .move_item(board_id, &item.key, Status::Review)
        .expect("review");
    store.get_item(board_id, &item.key).unwrap().unwrap()
}

/// A new item that may be started. Returns its key.
pub(super) fn ready_item(store: &mut Store, board_id: i64) -> String {
    let item = store.create_item(board_id, &new_item("ready", None), None);
    let key = item.expect("item").key;
    store
        .move_item(board_id, &key, Status::Ready)
        .expect("ready");
    key
}

/// Another Herdr session than the one the tests ask.
pub(super) const ELSEWHERE: Option<&str> = Some("/sessions/other/herdr.sock");

/// Pretend that the agent of an item and all its rounds so far were started in
/// another Herdr session.
pub(super) fn run_in_another_session(store: &Store, item_id: i64) {
    link_in_session(store, item_id, ELSEWHERE);
    rounds_in_session(store, item_id, ELSEWHERE);
}

/// Pretend that the agent of an item was started in the Herdr session `socket`, or
/// by a version that did not record the session, and nothing else about it either.
pub fn link_in_session(store: &Store, item_id: i64, socket: Option<&str>) {
    let linked = store
        .conn
        .execute(
            "UPDATE item_event
             SET payload_json = CASE WHEN ?2 IS NOT NULL
                                     THEN json_set(COALESCE(payload_json, '{}'),
                                                   '$.herdr_socket', ?2) END
             WHERE item_id = ?1 AND kind IN ('started', 'linked')",
            params![item_id, socket],
        )
        .expect("move the link");
    assert!(linked > 0, "nobody is linked");
}

/// Where an item and a round of it can be, and whether that round is one of this
/// session: `None` is what a version left behind that did not record it.
pub(super) fn whereabouts() -> [(Option<String>, Option<String>, bool); 6] {
    let here = || Some(this_server());
    let elsewhere = || ELSEWHERE.map(String::from);
    [
        (here(), elsewhere(), false),
        (elsewhere(), here(), true),
        (None, elsewhere(), false),
        // As before the upgrade.
        (here(), None, true),
        (elsewhere(), None, false),
        (None, None, true),
    ]
}

/// The same for the rounds of an item.
pub(super) fn rounds_in_session(store: &Store, item_id: i64, socket: Option<&str>) {
    let mut rounds = 0;
    for table in ["item_review", "item_finalize", "item_check", "auto_review"] {
        let update = format!("UPDATE {table} SET herdr_socket = ?2 WHERE item_id = ?1");
        let moved = store.conn.execute(&update, params![item_id, socket]);
        rounds += moved.expect("move the rounds");
    }
    assert!(rounds > 0, "there is no round");
}

pub(super) fn start_test_review(store: &mut Store, board_id: i64, key: &str) -> ItemReview {
    start_test_review_for(store, board_id, key, None)
}

/// The Reviewer that an Automatic Review starts.
pub(super) fn start_test_review_for(
    store: &mut Store,
    board_id: i64,
    key: &str,
    auto_review: Option<i64>,
) -> ItemReview {
    store
        .start_review(NewReview {
            board_id,
            key,
            reviewer_agent: "review-s-1",
            agent_kind: "claude",
            instead_of: None,
            reviewer_pane: Some("w10:p1"),
            reviewer_workspace: Some("w10"),
            reviewer_tab: Some("w10:t1"),
            token: "secret-token",
            base_ref: None,
            head_ref: None,
            commit: None,
            auto_review,
            settled: &[],
        })
        .expect("start review")
}

pub(super) fn start_test_finalize(store: &mut Store, board_id: i64, key: &str) -> ItemFinalize {
    store
        .start_finalize(NewFinalize {
            queued: None,
            board_id,
            key,
            agent: "finalize-s-1",
            pane_id: Some("w20:p1"),
            workspace_id: Some("w20"),
            tab_id: Some("w20:t1"),
            token: "finalize-token",
            base_ref: Some("main"),
            head_ref: Some("scrum/demo/s-1"),
            worktree_path: Some("/tmp/wt-s-1"),
            source_checkout: Some("/tmp/repo"),
            auto_review: None,
            ahead: None,
        })
        .expect("start finalize")
}
