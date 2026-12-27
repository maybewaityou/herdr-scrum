//! `v` and `d` on the board while somebody reviews or merges the item.

use std::fs;

use serde_json::Value;

use crate::screen::{Screen, Switch};

const REVIEWER: &str = "review-project-s-1";
const FINALIZER: &str = "finalize-project-s-1";

/// S-1 has an agent, is in Review and selected.
fn board() -> Screen {
    let mut board = Screen::open("[finalize]\nagent = \"claude\"\n");
    for status in ["ready", "in-progress", "review"] {
        board.scrum(&["item", "move", "S-1", status, "--json"]);
    }
    // Without one, there would be nothing to merge.
    let link = ["item", "link", "S-1", "--pane", "w1:p1", "--agent", "dev"];
    board.scrum(&[&link[..], &["--json"]].concat());
    board.wait_to_see("Review (1)");
    board.send("llll");
    board
}

fn item(board: &Screen) -> Value {
    board.scrum(&["item", "show", "S-1", "--json"])["item"].clone()
}

/// The states of all rounds of `kind`, oldest first.
fn rounds(board: &Screen, kind: &str) -> Vec<String> {
    let shown = board.scrum(&["item", kind, "show", "S-1", "--json"]);
    let rounds = shown[format!("{kind}s")].as_array().expect("rounds");
    let state = |round: &Value| round["state"].as_str().expect("state").to_string();
    rounds.iter().map(state).collect()
}

fn log(board: &Screen) -> String {
    fs::read_to_string(board.herdr_log()).expect("log")
}

#[test]
fn a_review_can_be_cancelled_and_requested_again() {
    let mut board = board();
    board.scrum(&["item", "review", "start", "S-1", "--json"]);
    board.wait_to_see("reviewing");
    board.send("v");
    board.wait_to_see("Review in progress");
    for text in [REVIEWER, "less than a minute", "c Cancel the review"] {
        board.wait_to_see(text);
    }
    assert!(!board.shown().contains("herdr-scrum item"));

    // Nothing is cancelled without the answer.
    board.send("c");
    board.wait_to_see("Cancel the review?");
    board.send("\r");
    board.send("n");
    board.wait_until("back", |shown| !shown.contains("Cancel the review?"));
    assert_eq!(rounds(&board, "review"), ["pending"]);

    board.send("cy");
    board.wait_to_see("S-1: review cancelled; it stays in Review");
    assert_eq!(rounds(&board, "review"), ["cancelled"]);
    assert_eq!(item(&board)["status"], "review");

    board.send("v");
    board.wait_to_see("Review S-1");
    // The list of agents, the dry run and the button.
    board.send("\t\t\r");
    let briefed = |board: &Screen| log(board).matches("agent prompt").count();
    board.wait_until("reviewed again", |_| briefed(&board) == 2);
    assert_eq!(rounds(&board, "review"), ["cancelled", "pending"]);
}

#[test]
fn a_review_that_ends_meanwhile_is_not_cancelled() {
    let mut board = board();
    board.scrum(&["item", "review", "start", "S-1", "--json"]);
    board.wait_to_see("reviewing");
    board.send("vc");
    board.wait_to_see("Cancel the review?");

    board.scrum(&["item", "review", "cancel", "S-1", "--json"]);
    board.wait_to_see("Review is over");
    board.wait_to_see("There is nothing to cancel any more.");
    board.send("y");
    board.send("\x1b");
    board.wait_until("closed", |shown| !shown.contains("Review is over"));

    // The board is still there, and the item as well.
    board.send("d");
    board.wait_to_see("Confirm Done");
    assert_eq!(rounds(&board, "review"), ["cancelled"]);
}

/// The Finalizer hangs before it has anything to do.
#[test]
fn a_merge_can_be_cancelled_while_its_finalizer_starts() {
    let mut board = board();
    let slow = Switch::on(&board, "agents_slow");
    board.send("d");
    board.wait_to_see("Confirm Done");
    board.send("y");
    board.wait_to_see("finalizing");
    board.wait_until("recorded", |_| log(&board).contains("agent start"));

    board.send("d");
    board.wait_to_see("Merge in progress");
    board.wait_to_see(FINALIZER);
    board.send("cy");
    board.wait_to_see("S-1: merge cancelled; it stays in Review");
    slow.off();

    board.wait_to_see("the merge of S-1 was cancelled while its finalizer started");
    assert!(!log(&board).contains("agent prompt"), "nobody merges it");
    assert_eq!(rounds(&board, "finalize"), ["cancelled"]);
    assert_eq!(item(&board)["status"], "review");

    // It can be accepted at once.
    board.send("d");
    board.wait_to_see("Confirm Done");
    board.send("y");
    board.wait_until("accepted", |_| log(&board).contains("agent prompt"));
    assert_eq!(rounds(&board, "finalize"), ["cancelled", "pending"]);
}
