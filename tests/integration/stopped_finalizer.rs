//! A Finalizer that ends its turn without a result: the human is told once, and
//! goes on with or without it.

use std::process::{Command, Output};

use serde_json::Value;

use crate::auto_review::{Board, PANE, succeeded};
use crate::common::list_agents;
use crate::notifications::{everybody_syncs, finalize, finalizer, sent};

const BY_HUMAN: &str = "[finalize]\nagent = \"claude\"\n";
const AUTOMATIC: &str = "[review]\nauto = true\nauto_done = true\n[finalize]\nagent = \"claude\"\n";
const FINALIZER: &str = "finalize-demo-s-1";
const STOPPED: &str = "S-1 needs you: finalize-demo-s-1 stopped without a result; \
                       answer it in its tab, accept the item again, or return it";

/// A board on which S-1 was accepted, by the human or by Automatic Review, and its
/// Finalizer has just got its brief.
fn accepted(config: &str) -> Board {
    let board = Board::new(config);
    list_agents(&board.log, &[("dev", PANE, "done")]);
    board.commit("work");
    board.report();
    if config == AUTOMATIC {
        succeeded(board.run_tab());
        succeeded(board.verdict("approved", "fine").output().unwrap());
        succeeded(board.run_tab());
        assert_eq!(board.events("auto_accepted"), 1);
    } else {
        board.ok(&["item", "move", "S-1", "done"]);
    }
    assert_eq!(status(&board), "review");
    assert_eq!(finalizer(&board)["state"], "pending");
    board
}

/// The same, but the Finalizer has stopped, and everybody knows.
fn stopped(config: &str) -> Board {
    let board = accepted(config);
    it_stops(&board);
    board
}

fn it_stops(board: &Board) {
    finalizer_is(board, "done");
    board.age("item_finalize", "briefed_at", 60);
    everybody_syncs(board);
    assert_eq!(sent(board), [STOPPED]);
}

fn finalizer_is(board: &Board, status: &str) {
    let pane = pane(board);
    let agents = [("dev", PANE, "done"), (FINALIZER, &pane, status)];
    list_agents(&board.log, &agents);
}

fn pane(board: &Board) -> String {
    let pane = finalizer(board)["pane_id"].clone();
    pane.as_str().expect("a pane").to_string()
}

fn status(board: &Board) -> String {
    let shown = board.show();
    let status = shown["item"]["status"].as_str();
    status.expect("status").to_string()
}

fn error(output: Output) -> String {
    assert!(!output.status.success(), "{output:?}");
    String::from_utf8(output.stderr).expect("UTF-8")
}

#[test]
fn a_finalizer_that_stops_without_a_result_is_announced_once() {
    announced_once(BY_HUMAN);
}

#[test]
fn a_finalizer_that_stops_without_a_result_is_announced_once_after_an_automatic_acceptance() {
    announced_once(AUTOMATIC);
}

fn announced_once(config: &str) {
    for rest in ["done", "idle"] {
        let board = accepted(config);
        // It has not read its brief yet.
        finalizer_is(&board, "idle");
        board.ok(&["sync"]);
        // It takes its time.
        finalizer_is(&board, "working");
        board.age("item_finalize", "requested_at", 60 * 60);
        board.age("item_finalize", "briefed_at", 60 * 60);
        everybody_syncs(&board);
        assert_eq!(sent(&board), [""; 0]);
        assert!(board.show()["finalize"]["stopped_at"].is_null());
        let text = board.ok(&["item", "show", "S-1"]);
        assert!(!text.contains("needs you"), "{text}");

        finalizer_is(&board, rest);
        for _ in 0..2 {
            everybody_syncs(&board);
            assert_eq!(sent(&board), [STOPPED], "{rest}: {config}");
        }
        assert_eq!(board.events("finalize_stopped"), 1);
        assert_eq!(status(&board), "review");

        let why = STOPPED.strip_prefix("S-1 needs you: ").unwrap();
        let text = board.ok(&["item", "show", "S-1"]);
        let line = format!("  finalize:    needs you ({why})\n");
        assert!(text.contains(&line), "{text}");
        let text = board.ok(&["item", "finalize", "show", "S-1"]);
        assert!(text.contains(&format!("needs you · {FINALIZER}")), "{text}");
        assert!(text.contains(&format!("note: {why}\n")), "{text}");
        let round = finalizer(&board);
        assert_eq!(round["state"], "pending");
        assert!(round["stopped_at"].is_string(), "{round}");
    }
}

#[test]
fn a_sync_says_which_finalizer_has_stopped() {
    let board = accepted(BY_HUMAN);
    finalizer_is(&board, "idle");
    board.age("item_finalize", "briefed_at", 60);
    let output = board.run(&["sync", "--json"]);
    let said = String::from_utf8(output.stderr.clone()).expect("UTF-8");
    assert!(said.contains(STOPPED), "{said}");
    let changes = succeeded(output);
    let changes: Value = serde_json::from_str(&changes).expect("valid json");
    assert_eq!(changes, serde_json::json!([]));
    let output = board.ok(&["sync"]);
    assert!(
        output.contains("no agent-driven status changes"),
        "{output}"
    );
}

#[test]
fn a_result_that_comes_late_still_counts() {
    a_late_result(BY_HUMAN);
}

#[test]
fn a_result_that_comes_late_still_counts_after_an_automatic_acceptance() {
    a_late_result(AUTOMATIC);
}

fn a_late_result(config: &str) {
    let board = stopped(config);
    succeeded(finalize(&board, "finish", "merged"));
    assert_eq!(status(&board), "done");
    assert_eq!(finalizer(&board)["state"], "completed");
    let accepted = board.show()["automatic_acceptance"].clone();
    assert_eq!(accepted.is_null(), config == BY_HUMAN, "{accepted}");
    everybody_syncs(&board);
    assert_eq!(sent(&board), [STOPPED]);

    let board = stopped(config);
    succeeded(finalize(&board, "fail", "two conflicts"));
    assert_eq!(status(&board), "review");
    everybody_syncs(&board);
    let failed = "S-1 needs you: the merge failed · two conflicts";
    assert_eq!(sent(&board), [STOPPED, failed]);
}

#[test]
fn a_human_goes_on_without_a_finalizer_that_stopped() {
    goes_on_without_it(BY_HUMAN);
}

#[test]
fn a_human_goes_on_without_a_finalizer_that_stopped_after_an_automatic_acceptance() {
    goes_on_without_it(AUTOMATIC);
}

fn goes_on_without_it(config: &str) {
    let accept: &[&str] = &["item", "move", "S-1", "done"];
    let rework: &[&str] = &["item", "rework", "S-1", "add tests"];
    let give_back: &[&str] = &["item", "move", "S-1", "in-progress"];
    let review: &[&str] = &["item", "review", "start", "S-1"];
    for (go_on, then) in [
        (accept, "review"),
        (rework, "in_progress"),
        (give_back, "in_progress"),
        (review, "review"),
    ] {
        // Not while it is at work.
        let board = accepted(config);
        if go_on != give_back {
            let error = board.fails(go_on);
            assert!(error.contains(FINALIZER), "{go_on:?}: {error}");
        }

        it_stops(&board);
        board.ok(go_on);
        assert_eq!(status(&board), then, "{go_on:?}");
        // A move says itself that the item has left Review.
        let cancelled = usize::from(go_on != give_back);
        assert_eq!(board.events("finalize_cancelled"), cancelled, "{go_on:?}");
        let error = error(finalize(&board, "finish", "merged"));
        assert!(
            error.contains("no pending finalize") || error.contains("token"),
            "{go_on:?}: {error}"
        );
        assert_eq!(status(&board), then, "{go_on:?}");
        // Nobody tells the human what they did themselves.
        let rounds = board.ok(&["item", "finalize", "show", "S-1", "--json"]);
        let rounds: Value = serde_json::from_str(&rounds).expect("valid json");
        assert_eq!(rounds["finalizes"][0]["state"], "cancelled", "{go_on:?}");
        if go_on == accept {
            let second = &rounds["current"];
            assert_eq!(second["state"], "pending");
            assert!(second["stopped_at"].is_null());
            assert_ne!(second["agent"], FINALIZER);
        }
        board.ok(&["sync"]);
        assert_eq!(sent(&board), [STOPPED], "{go_on:?}");
    }
}

#[test]
fn an_answer_sends_a_finalizer_back_to_work() {
    let board = stopped(BY_HUMAN);
    finalizer_is(&board, "working");
    everybody_syncs(&board);
    assert!(finalizer(&board)["stopped_at"].is_null());
    let error = board.fails(&["item", "move", "S-1", "done"]);
    assert!(error.contains("is being merged by"), "{error}");
    assert_eq!(sent(&board), [STOPPED]);

    finalizer_is(&board, "done");
    everybody_syncs(&board);
    assert_eq!(sent(&board), [STOPPED, STOPPED], "it has another question");
}

/// The human who knows that it stopped has nothing new to do once it is gone.
#[test]
fn a_finalizer_that_exits_after_it_stopped_is_not_announced_again() {
    let board = stopped(BY_HUMAN);
    list_agents(&board.log, &[("dev", PANE, "done")]);
    board.age("item_finalize", "requested_at", 600);
    everybody_syncs(&board);
    assert_eq!(finalizer(&board)["state"], "cancelled");
    assert_eq!(board.events("finalize_aborted"), 1);
    assert_eq!(sent(&board), [STOPPED]);
}

#[test]
fn the_hook_waits_for_a_finalizer_that_stopped_at_once() {
    let board = accepted(BY_HUMAN);
    finalizer_is(&board, "done");
    // Two seconds before the board believes it, with the long grace of the test. No other event
    // will come.
    board.age("item_finalize", "briefed_at", 28);
    let event = serde_json::json!({
        "event": "pane_agent_status_changed",
        "data": { "pane_id": pane(&board), "agent_status": "done" },
    });
    let mut hook: Command = board.command(&["agent-event"]);
    hook.env("HERDR_PLUGIN_EVENT_JSON", event.to_string());
    let output = succeeded(hook.output().expect("run the hook"));
    assert!(output.contains(STOPPED), "{output}");
    assert_eq!(sent(&board), [STOPPED]);
}
