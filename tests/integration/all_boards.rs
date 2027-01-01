//! All boards at once: the list on the board and what `boards` prints.

use std::fs;

use serde_json::json;

use crate::common::*;
use crate::screen::{Screen, Switch};

/// The board `project` is open, and there is another one with an item, `web`.
fn two_boards() -> Screen {
    let board = Screen::open("");
    board.wait_to_see("first");
    board.scrum_in("web", &["item", "new", "new page", "--json"]);
    board
}

/// Go to the other of two boards.
pub fn switch(board: &mut Screen, to: &str) {
    board.send("o");
    board.wait_to_see("Boards · ");
    // It is above or below the selected one, and the selection goes around.
    if !board.shown().contains(&format!("▸ {to}")) {
        board.send("j");
    }
    board.wait_to_see(&format!("▸ {to}"));
    board.send("\r");
    board.wait_to_see(&format!("switched to {to}"));
}

/// The start hangs before the human leaves its board, and ends while they are away.
#[test]
fn a_start_goes_on_while_the_human_is_on_another_board() {
    let mut board = two_boards();
    board.scrum(&["item", "move", "S-1", "ready", "--json"]);
    board.wait_to_see("Ready (1)");
    let slow = Switch::on(&board, "agents_slow");
    board.send("l");
    board.send("s");
    board.wait_to_see("Start S-1");
    board.send("\t\t\r");
    board.wait_to_see("starting S-1");
    // Herdr lists the agent as at work once it has its brief. The stand-in lists none unless
    // the test says so, and without it the board would take the fresh link for a stop when
    // the settle grace is over.
    let agent = "scrum-project-s-1";
    let mut pane = String::new();
    wait_until("the agent to start", || {
        let log = fs::read_to_string(board.herdr_log()).unwrap_or_default();
        let started = |line: &&str| line.starts_with(&format!("agent start {agent} "));
        pane = log
            .lines()
            .find(started)
            .and_then(|line| line.split_once(" --pane "))
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .unwrap_or_default()
            .to_string();
        !pane.is_empty()
    });
    list_agents(&board.herdr_log(), &[(agent, pane.as_str(), "working")]);

    switch(&mut board, "web");
    let shown = board.shown();
    assert!(
        shown.contains("new page") && !shown.contains("first"),
        "{shown}"
    );
    board.wait_to_see("project: starting S-1");
    // S-1 of this board does not start, so its details open as usual.
    board.send("\r");
    board.wait_to_see("new page");
    board.send("\x1b");

    slow.off();
    board.wait_to_see("project: a result waits");
    let shown = board.shown();
    assert!(!shown.contains("started S-1"), "{shown}");
    let item = board.scrum(&["item", "show", "S-1", "--json"]);
    assert_eq!(item["item"]["status"], "in_progress");
    let other = board.scrum_in("web", &["item", "show", "S-1", "--json"]);
    assert_eq!(other["item"]["status"], "backlog");

    switch(&mut board, "project");
    board.wait_to_see("started S-1 as ");
    board.wait_to_see("In Progress (1)");
    let shown = board.shown();
    assert!(
        shown.contains("first") && !shown.contains("new page"),
        "{shown}"
    );
    assert!(!shown.contains("a result waits"), "{shown}");
}

/// What runs without a directory of its own runs in the repository of the open board.
#[test]
fn the_process_goes_along_to_the_directory_of_the_board() {
    let mut board = two_boards();
    // Coming back from the editor, the board asks where the cursor is.
    let questions = |board: &Screen| board.output().matches("\x1b[6n").count();
    let mut edit = |project: &str| {
        switch(&mut board, project);
        board.wait_to_see("▸ S-1");
        let before = questions(&board);
        board.send("e");
        board.wait_until("asked", |_| questions(&board) > before);
        board.send("\x1b[1;1R");
        board.wait_to_see("S-1 updated");
        let place = fs::read_to_string(&board.edited).expect("its directory");
        place.trim().rsplit('/').next().expect("a name").to_string()
    };
    assert_eq!(edit("web"), "web");
    assert_eq!(edit("project"), "project");
}

#[test]
fn the_header_counts_what_waits_on_other_boards() {
    let mut board = two_boards();
    assert!(!board.shown().contains("other boards"), "{}", board.shown());

    for status in ["ready", "in-progress"] {
        board.scrum_in("web", &["item", "move", "S-1", status, "--json"]);
    }
    let reason = ["item", "block", "S-1", "--reason", "which one?", "--json"];
    board.scrum_in("web", &reason);
    // As if its agent had asked, and not the human.
    board.sql("UPDATE item_event SET by_human = 0 WHERE kind = 'blocked'");
    board.wait_to_see("⚠ other boards: 1 (o)");

    // The list begins with it, and it is selected.
    board.send("o");
    board.wait_to_see("▸ web  ⚠ your turn: 1");
    board.wait_to_see("no active sprint · In Progress 0 · Blocked 1");
    board.send("\r");
    board.wait_to_see("⚠ your turn: 1 (y)");
    assert!(!board.shown().contains("other boards"), "{}", board.shown());

    board.scrum_in("web", &["item", "unblock", "S-1", "--json"]);
    board.wait_until("over", |shown| !shown.contains('⚠'));
}

/// Another repository gets the id of the deleted board, and with it items of the same keys.
#[test]
fn a_window_says_that_its_board_is_deleted_and_goes_on_with_another() {
    let mut board = Screen::open("");
    board.wait_to_see("first");
    board.scrum(&["boards", "delete", "project", "--yes", "--json"]);
    board.wait_to_see("project has been deleted");
    board.wait_to_see("There is no other board.");
    let shown = board.shown();
    assert!(!shown.contains("Backlog"), "{shown}");

    let new = board.scrum_in("web", &["item", "new", "new page", "--json"]);
    assert_eq!((&new["key"], &new["board_id"]), (&"S-1".into(), &1.into()));
    board.wait_to_see("o/⏎ Other boards");
    // These would mark the new item and archive it.
    board.send(" A");
    board.send("o");
    board.wait_to_see("▸ web");
    let shown = board.shown();
    assert!(!shown.contains("new page"), "{shown}");
    board.send("\r");
    board.wait_to_see("switched to web");
    board.wait_to_see("new page");
    let item = board.scrum_in("web", &["item", "show", "S-1", "--json"]);
    assert_eq!(item["item"]["archived_at"], json!(null));

    board.scrum_in("web", &["boards", "delete", "web", "--yes", "--json"]);
    board.wait_to_see("web has been deleted");
    board.send("q");
    board.wait_for_the_end();
}

/// The next command in the repository makes a new board, with the same id and slug and
/// mostly in the same second.
#[test]
fn a_new_board_of_the_same_repository_is_not_taken_for_the_deleted_one() {
    let mut board = Screen::open("");
    board.wait_to_see("first");
    let identity = |board: &Screen| {
        let boards = board.scrum(&["boards", "--json"]);
        json!([boards[0]["id"], boards[0]["slug"]])
    };
    let before = identity(&board);
    board.scrum(&["boards", "delete", "project", "--yes", "--json"]);
    board.scrum(&["item", "new", "second", "--json"]);
    assert_eq!(identity(&board), before);

    board.wait_to_see("project has been deleted");
    let shown = board.shown();
    assert!(!shown.contains("second"), "{shown}");
    switch(&mut board, "project");
    board.wait_to_see("second");
}

#[test]
fn boards_prints_how_every_board_stands() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = |name: &str| temp.path().join(name);
    let (state, config) = (path("state"), path("config"));
    for project in ["api", "web"] {
        fs::create_dir(path(project)).expect("project dir");
    }
    let run = |project: &str, args: &[&str]| scrum_json(&state, &config, &path(project), args);
    let started = ["sprint", "start", "--name", "s1", "--days", "7", "--json"];
    let sprint = run("api", &started);
    for (key, status) in [("S-1", "done"), ("S-2", "blocked"), ("S-3", "in-progress")] {
        let new = [
            "item", "new", "work", "--points", "3", "--sprint", "current",
        ];
        run("api", &[&new[..], &["--json"]].concat());
        for step in ["ready", "in-progress"] {
            run("api", &["item", "move", key, step, "--json"]);
        }
        match status {
            "done" => {
                run("api", &["item", "move", key, "review", "--json"]);
                run("api", &["item", "move", key, "done", "--json"]);
            }
            "blocked" => {
                run(
                    "api",
                    &["item", "block", key, "--reason", "which?", "--json"],
                );
            }
            _ => {}
        }
    }
    let db = rusqlite::Connection::open(state.join("scrum.db")).expect("database");
    let asked = "UPDATE item_event SET by_human = 0 WHERE kind = 'blocked'";
    assert_eq!(db.execute(asked, []).expect("update"), 1);
    run("web", &["item", "new", "new page", "--json"]);

    let boards = run("web", &["boards", "--json"]);
    let numbers = |board: usize| {
        let of = |name: &str| boards[board][name].clone();
        json!([
            of("slug"),
            of("your_turn"),
            of("in_progress"),
            of("blocked")
        ])
    };
    assert_eq!(numbers(0), json!(["api", 1, 1, 1]));
    assert_eq!(numbers(1), json!(["web", 0, 0, 0]));
    assert_eq!(
        boards[0]["sprint"],
        json!({
            "name": "s1",
            "starts_on": sprint["starts_on"],
            "ends_on": sprint["ends_on"],
            "days_left": 7,
            "days_overdue": null,
            "progress": { "unit": "points", "done": 3, "total": 9 },
        })
    );
    assert_eq!(boards[1]["sprint"], json!(null));

    let print = || {
        let output = scrum(&state, &config, &path("web"), &["boards"]);
        String::from_utf8(output.stdout).expect("utf-8")
    };
    let listed = print();
    let lines: Vec<&str> = listed.lines().map(str::trim).collect();
    assert_eq!(lines.len(), 5, "{listed}");
    assert_eq!(
        [lines[2], lines[4]],
        [
            "your turn: 1 · 1 in progress · 1 blocked · s1: 3/9pt, 7d left",
            "your turn: 0 · 0 in progress · 0 blocked · no active sprint",
        ]
    );

    // It ended two days ago, on the first day that nobody could work on it.
    let past = "UPDATE sprint SET ends_on = date('now', 'localtime', '-3 days')";
    assert_eq!(db.execute(past, []).expect("update"), 1);
    let listed = print();
    assert!(listed.contains("s1: 3/9pt, overdue "), "{listed}");
    let sprint = &run("web", &["boards", "--json"])[0]["sprint"];
    assert_eq!(sprint["days_left"], json!(0));
    assert!(sprint["days_overdue"].as_i64() > Some(0), "{sprint}");
}
