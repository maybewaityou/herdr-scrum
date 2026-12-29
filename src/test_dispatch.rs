//! An item that another Machine works on, as the databases of both computers have it: what is
//! there once the Main Machine has dispatched it and the agent has started. The integration
//! tests include this file as well, so it writes to the database itself. A unit test compares
//! that with what the methods of `Handling` write.

// Neither of the two needs all of it.
#![allow(dead_code)]

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

/// SQL: this moment, as the store writes it.
const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%SZ', 'now')";

/// The agent that works on the item at the other Machine.
pub const AGENT: &str = "scrum-demo-s-1";
/// Its pane there.
pub const PANE: &str = "w1:p1";

/// A Dispatch, as both computers know it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestDispatch {
    pub id: String,
    /// What the Hub calls the board.
    pub board: String,
    /// The id of the Main Machine.
    pub main_machine: String,
    pub key: String,
}

/// For a test that only has the other Machine.
impl Default for TestDispatch {
    fn default() -> Self {
        Self {
            id: "0b0e5c1a-0000-4000-8000-000000000001".to_string(),
            board: "b_1".to_string(),
            main_machine: "m_mac".to_string(),
            key: "S-1".to_string(),
        }
    }
}

impl TestDispatch {
    /// What the `start` message contains.
    pub fn start(&self) -> Value {
        json!({
            "format": 1,
            "key": self.key,
            "item": {
                "title": "work",
                "kind": "task",
                "points": null,
                "priority": 3,
                "labels": [],
                "description": null,
                "acceptance": null
            },
            "branch": format!("scrum/demo/{}", self.key.to_lowercase()),
            "base": { "branch": "main", "commit": "1f0c5b0d4b7f0a3f7f3c0e6a9f2f7f0f7c1d2e3a" },
            "agent": "claude",
            "language": "en",
            "setup": null,
            "definition_of_done": [],
            "check_timeout_secs": 600
        })
    }

    /// The payload of a message about it, to which the caller adds what its kind needs.
    pub fn payload(&self) -> Value {
        json!({ "format": 1, "key": self.key, "dispatch": self.id })
    }
}

/// The only item with this key, and what the Hub calls its board if that is shared.
fn item(conn: &Connection, key: &str) -> (i64, Option<String>) {
    let found = conn.query_row(
        "SELECT i.id, s.hub_board_id FROM item i
         LEFT JOIN shared_board s ON s.board_id = i.board_id WHERE i.key = ?1",
        [key],
        |row| Ok((row.get(0)?, row.get(1)?)),
    );
    found.unwrap_or_else(|error| panic!("the item {key}: {error}"))
}

fn is_started(conn: &Connection, item: i64, note: &str) {
    let start = "UPDATE item SET status = 'in_progress', agent_name = ?2, always_worktree = 1,
                                 base_branch = 'main'
                 WHERE id = ?1";
    conn.execute(start, params![item, AGENT]).expect("start");
    let event = format!(
        "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
         VALUES (?1, {NOW}, 'started', 'ready', 'in_progress', ?2)"
    );
    conn.execute(&event, params![item, note]).expect("history");
}

/// On the Main Machine: the item `key` of a Shared Board is at the Machine called `machine`,
/// and its agent has started there.
pub fn dispatched(conn: &Connection, key: &str, machine: &str) -> TestDispatch {
    let (item, board) = item(conn, key);
    let find = "SELECT id FROM machine WHERE name = ?1";
    let machine_id: Option<String> = conn
        .query_row(find, [machine], |row| row.get(0))
        .optional()
        .expect("the machines");
    let machine_id = machine_id.unwrap_or_else(|| panic!("the hub knows no machine {machine}"));
    let main_machine = conn.query_row("SELECT machine_id FROM hub", [], |row| row.get(0));
    let count = conn.query_row("SELECT count(*) + 1 FROM dispatch", [], |row| {
        row.get::<_, i64>(0)
    });
    let dispatch = TestDispatch {
        id: format!("0b0e5c1a-0000-4000-8000-{:012}", count.expect("count")),
        board: board.expect("the board is shared"),
        main_machine: main_machine.expect("connected to the hub"),
        key: key.to_string(),
    };
    let base = &dispatch.start()["base"];
    conn.execute(
        &format!(
            "INSERT INTO dispatch (id, item_id, machine_id, machine, base_branch, base_commit,
                                   dispatched_at, started_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, {NOW}, {NOW})"
        ),
        params![
            dispatch.id,
            item,
            machine_id,
            machine,
            base["branch"].as_str(),
            base["commit"].as_str(),
        ],
    )
    .expect("the dispatch");
    let assign = "UPDATE item SET machine = ?2 WHERE id = ?1";
    conn.execute(assign, params![item, machine])
        .expect("assign");
    is_started(conn, item, &format!("{AGENT} on {machine}"));
    dispatch
}

/// On the other Machine: the item with the same key came with this Dispatch, and its agent is
/// at work in [`PANE`].
///
/// The board itself is not joined, as it would be in reality. Commands then only show the copy
/// of the board of the Main Machine.
pub fn received(conn: &Connection, dispatch: &TestDispatch) {
    let (item, _) = item(conn, &dispatch.key);
    conn.execute(
        &format!(
            "INSERT INTO received_dispatch (id, hub_board_id, main_machine, key, payload,
                                            item_id, step, received_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'started', {NOW})"
        ),
        params![
            dispatch.id,
            dispatch.board,
            dispatch.main_machine,
            dispatch.key,
            dispatch.start().to_string(),
            item,
        ],
    )
    .expect("the dispatch");
    let link = "UPDATE item SET workspace_id = 'w1', pane_id = ?2 WHERE id = ?1";
    conn.execute(link, params![item, PANE]).expect("link");
    is_started(conn, item, AGENT);
}
