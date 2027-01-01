//! `s` on the board: what starts now, what waits, and changing one's mind.

use std::fs;

use serde_json::Value;

use crate::common::{list_agents, wait_until};
use crate::screen::{Screen, Switch};

/// S-1 and S-2, which depends on it, are Ready and marked. S-3 is Ready as well.
/// S-2 is selected.
fn board() -> Screen {
    // It looks for a stopped agent within a second, not ten.
    let mut board = Screen::open("[ui]\nrefresh_secs = 1");
    for title in ["second", "third"] {
        board.scrum(&["item", "new", title, "--json"]);
    }
    for key in ["S-1", "S-2", "S-3"] {
        board.scrum(&["item", "move", key, "ready", "--json"]);
    }
    board.scrum(&["item", "depend", "S-2", "--on", "S-1", "--json"]);
    board.wait_to_see("Ready (3)");
    board.send("l j ");
    // Otherwise the order can change in between, and another item gets the mark.
    board.wait_to_see("2 marked");
    board
}

fn queued(board: &Screen, key: &str) -> Value {
    board.scrum(&["item", "show", key, "--json"])["queued_start"].clone()
}

fn started(board: &Screen) -> usize {
    let log = fs::read_to_string(board.herdr_log()).unwrap_or_default();
    log.matches("agent start scrum-").count()
}

/// The agent that the fake Herdr was asked to start last: its name and its pane.
fn started_agent(board: &Screen) -> (String, String) {
    let mut found = None;
    wait_until("the agent to start", || {
        let log = fs::read_to_string(board.herdr_log()).unwrap_or_default();
        found = log.lines().rev().find_map(|line| {
            let rest = line.strip_prefix("agent start ")?;
            let (name, rest) = rest.split_once(' ')?;
            let (_, pane) = rest.split_once(" --pane ")?;
            let pane = pane.split_whitespace().next()?;
            Some((name.to_string(), pane.to_string()))
        });
        found.is_some()
    });
    found.expect("the agent to start")
}

/// Herdr lists the agent of the item just started as done. The board takes the item for
/// stopped then, without waiting for the settle grace that protects a fresh link.
fn agent_stops(board: &Screen) {
    let (agent, pane) = started_agent(board);
    list_agents(
        &board.herdr_log(),
        &[(agent.as_str(), pane.as_str(), "done")],
    );
}

#[test]
fn marked_items_start_or_wait_as_the_dialog_says() {
    let mut board = board();
    board.send("s");
    board.wait_to_see("Start 2 marked item(s)");
    board.wait_to_see("S-1  starts now");
    board.wait_to_see("S-2  waits for S-1");
    assert_eq!(queued(&board, "S-2"), Value::Null);
    // The list of agents, the dry run and the button.
    board.send("\t\t\r");
    // A narrow card has it on two lines, below its title.
    board.wait_to_see("│    starts after");
    board.wait_to_see("│    S-1");
    board.wait_until("started", |_| started(&board) == 1);
    agent_stops(&board);
    board.wait_to_see("Review (1)");
    assert_eq!(queued(&board, "S-2")["waits_for"][0], "S-1");

    // Nobody touches the board. S-1 is accepted elsewhere, and S-2 follows.
    board.scrum(&["item", "move", "S-1", "done", "--json"]);
    board.wait_until("a tab", |_| {
        let log = fs::read_to_string(board.herdr_log()).expect("log");
        log.contains("item start-queued S-2")
    });
    assert_eq!(started(&board), 1, "that is what the tab is for");
}

#[test]
fn an_item_in_the_queue_does_not_keep_the_other_marked_ones_out() {
    let mut board = board();
    // What is in the queue is above the rest, so S-1 is below S-2 now.
    let queue = |board: &mut Screen| {
        board.scrum(&["item", "start", "S-2", "--queue", "--json"]);
        board.wait_to_see("starts after");
    };
    queue(&mut board);
    // Without the mark of S-1, everything is in the queue. The hint says what to press.
    board.send("j s");
    board.wait_to_see("all marked items are queued already; press Esc to clear");
    board.send("\x1b");
    board.wait_to_see("selection cleared");
    board.send("ks");
    board.wait_to_see("c Leave the queue");
    board.send("cy");
    board.wait_to_see("S-2: taken out of the queue; it stays Ready");
    assert_eq!(queued(&board, "S-2"), Value::Null);
    board.wait_until("out of the queue", |shown| !shown.contains("starts after"));

    queue(&mut board);
    let before = queued(&board, "S-2");
    assert_eq!(before["waits_for"][0], "S-1");
    board.send(" j s");
    board.wait_to_see("S-1  starts now");
    board.wait_to_see("S-2  already queued · waits for S-1");
    board.send("\t\t\r");
    board.wait_until("started", |_| started(&board) == 1);
    agent_stops(&board);
    board.wait_to_see("Review (1)");
    assert_eq!(queued(&board, "S-2"), before, "nothing changes for it");
}

#[test]
fn an_item_is_taken_out_of_the_queue_while_its_agent_starts() {
    let mut board = board();
    let slow = Switch::on(&board, "agents_slow");
    board.send("s");
    board.wait_to_see("S-1  starts now");
    board.send("\t\t\r");
    board.wait_until("started", |_| started(&board) == 1);

    // The keys of the board work meanwhile. S-2 is selected.
    board.send("s");
    board.wait_to_see("Waiting to be started");
    board.wait_to_see("c Leave the queue");
    board.send("cy");
    board.wait_to_see("S-2: taken out of the queue; it stays Ready");
    assert_eq!(queued(&board, "S-2"), Value::Null);

    board.send("k");
    board.send("s");
    board.wait_to_see("Starting its agent");
    board.wait_to_see("c Cancel the start");
    board.send("cy");
    board.wait_to_see("S-1: taken out of the queue; it stays Ready");
    slow.off();
    board.wait_until("over", |shown| !shown.contains("starting…"));
    let item = board.scrum(&["item", "show", "S-1", "--json"]);
    assert_eq!(item["item"]["status"], "ready");
    let log = fs::read_to_string(board.herdr_log()).expect("log");
    assert!(!log.contains("agent prompt"), "nobody works on it: {log}");
}
