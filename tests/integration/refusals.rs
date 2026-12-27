//! What the CLI says when a guard that it shares with the board refuses something:
//! only here is there a `--force`. `src/tui/app/refusal_tests.rs` has the same cases
//! for the board.

use std::fs;
use std::process::Stdio;
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::auto_review::{Board, PANE, succeeded};
use crate::common::PATIENCE;

/// A board with S-1 in Ready and S-2 in the backlog.
fn board(config: &str) -> Board {
    let board = Board::with_an_item(config);
    board.ok(&["item", "new", "second"]);
    board
}

fn to_review(board: &Board) {
    for status in ["in-progress", "review"] {
        board.ok(&["item", "move", "S-1", status]);
    }
}

/// The error of a command, without the word in front of it.
fn refused(board: &Board, args: &[&str]) -> String {
    let error = board.fails(args);
    let error = error.trim_end();
    error.strip_prefix("Error: ").unwrap_or(error).to_string()
}

#[test]
fn open_dependencies() {
    let board = board("");
    board.ok(&["item", "depend", "S-1", "--on", "S-2"]);
    let error = "S-1 is blocked by S-2; finish those first or pass --force";

    for args in [
        &["item", "move", "S-1", "in-progress"][..],
        &["item", "move", "--to", "in-progress", "--key", "S-1"],
        &["item", "start", "S-1"],
    ] {
        assert_eq!(refused(&board, args), error);
    }
    assert_eq!(
        refused(&board, &["item", "start", "S-1", "S-2"]),
        format!("{error}\nS-2 is Backlog; move it to Ready before starting")
    );

    board.ok(&["item", "move", "S-1", "in-progress", "--force"]);
    board.ok(&["item", "move", "S-1", "review"]);
    let rework = ["item", "rework", "S-1", "once more"];
    assert_eq!(refused(&board, &rework), error);
}

#[test]
fn the_definition_of_ready() {
    let board = board("");
    // Only now, because S-1 has no estimate either.
    board.configure("[dor]\nenforce = \"block\"\nrequire_points = true\n");
    let error = "S-2 is not ready: not estimated\n\
                 refine it first (for example `item refine S-2`), or pass --force";

    for args in [
        &["item", "move", "S-2", "ready"][..],
        &["item", "move", "--to", "ready", "--key", "S-2"],
    ] {
        assert_eq!(refused(&board, args), error);
    }
}

#[test]
fn the_definition_of_done() {
    let checks = r#"
[dod]
enforce = "block"
items = [{ text = "tests pass", check = "echo nope; exit 1" }]
"#;
    let board = board(checks);
    to_review(&board);
    let error = "S-1 does not meet the Definition of Done:\n  \
                 - tests pass (`echo nope; exit 1` exit 1): nope\n\
                 fix the failing entries, or pass --force to accept anyway (recorded)";

    for args in [
        &["item", "move", "S-1", "done"][..],
        &["item", "move", "--to", "done", "--key", "S-1"],
    ] {
        assert_eq!(refused(&board, args), error);
    }
}

#[test]
fn checks_that_are_running() {
    // They end by themselves, should the test fail before it lets them.
    let checks = r#"
[dod]
items = [{ text = "slow", check = "for i in $(seq 600); do test -f go && exit; sleep 0.05; done" }]
"#;
    let board = board(checks);
    to_review(&board);
    let running = board
        .command(&["item", "check", "S-1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run the checks");
    let deadline = Instant::now() + PATIENCE;
    while board.round()["state"] != "running" {
        assert!(Instant::now() < deadline, "the checks do not start");
        sleep(Duration::from_millis(20));
    }

    assert_eq!(
        refused(&board, &["item", "move", "S-1", "done"]),
        "the DoD checks of S-1 are running; wait for them or stop them there, \
         or pass --force to accept without them (recorded)"
    );

    fs::write(board.project.join("go"), "").expect("let them end");
    succeeded(running.wait_with_output().expect("wait for the checks"));
}

#[test]
fn a_review_or_a_merge_that_goes_on() {
    let board = board("[finalize]\nagent = \"claude\"\n");
    to_review(&board);
    // Without an agent, there would be nothing to merge.
    board.ok(&["item", "link", "S-1", "--pane", PANE, "--agent", "dev"]);
    let commands: [&[&str]; 4] = [
        &["item", "review", "start", "S-1"],
        &["item", "move", "S-1", "done"],
        &["item", "finalize", "start", "S-1"],
        &["item", "rework", "S-1", "once more"],
    ];

    board.ok(&["item", "review", "start", "S-1"]);
    for args in commands {
        assert_eq!(
            refused(&board, args),
            "S-1 is being reviewed by review-demo-s-1; wait for the verdict, \
             or run `item review cancel S-1` first"
        );
    }
    board.ok(&["item", "review", "cancel", "S-1"]);

    board.ok(&["item", "move", "S-1", "done"]);
    for args in commands {
        assert_eq!(
            refused(&board, args),
            "S-1 is being merged by finalize-demo-s-1; wait for the result, \
             or run `item finalize cancel S-1` first"
        );
    }
    board.ok(&["item", "finalize", "cancel", "S-1"]);
    board.ok(&["item", "review", "start", "S-1"]);
}

#[test]
fn a_batch_to_done_with_a_finalizer() {
    let board = board("[finalize]\nagent = \"codex\"\n");
    to_review(&board);

    assert_eq!(
        refused(&board, &["item", "move", "--to", "done", "--key", "S-1"]),
        "bulk Done is disabled while [finalize] is enabled; move Review items one at a time, \
         or pass --force to skip the merge/cleanup gate"
    );
}
