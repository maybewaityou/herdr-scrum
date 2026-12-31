//! What the CLI says when a guard that it shares with the board refuses something:
//! only here is there a `--force`. `src/tui/app/refusal_tests.rs` has the same cases
//! for the board.

use std::fs;
use std::process::Stdio;
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::auto_review::{Board, PANE, succeeded};
use crate::common::{PATIENCE, git_run, list_agent};

const WORKTREES: &str = "[boards.demo]\nworkspace_mode = \"worktree\"\n";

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

    let hint = "`item start --queue` starts an item with open dependencies by itself once \
                they are Done";

    for args in [
        &["item", "move", "S-1", "in-progress"][..],
        &["item", "move", "--to", "in-progress", "--key", "S-1"],
    ] {
        assert_eq!(refused(&board, args), error);
    }
    assert_eq!(
        refused(&board, &["item", "start", "S-1"]),
        format!("{error}\n{hint}")
    );
    assert_eq!(
        refused(&board, &["item", "start", "S-1", "S-2"]),
        format!("{error}\nS-2 is Backlog; move it to Ready before starting\n{hint}")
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
    let tests = std::process::id();
    let checks = format!(
        r#"
[dod]
items = [{{ text = "slow", check = "for i in $(seq 600); do test -f go && exit; kill -0 {tests} 2>/dev/null || exit 1; sleep 0.05; done" }}]
"#
    );
    let board = board(&checks);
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

#[test]
fn a_status_that_does_not_allow_it() {
    let board = board("[finalize]\nagent = \"claude\"\n");
    let refusals: [(&[&str], &str); 4] = [
        (
            &["item", "start", "S-2"],
            "S-2 is Backlog; move it to Ready before starting",
        ),
        (
            &["item", "review", "start", "S-1"],
            "S-1 is Ready; move it to Review before requesting a review",
        ),
        (
            &["item", "rework", "S-1", "once more"],
            "S-1 is Ready; only an item in Review can be returned for Rework",
        ),
        (
            &["item", "finalize", "start", "S-1"],
            "S-1 is Ready; only Review items can be finalized",
        ),
    ];
    for (args, error) in refusals {
        assert_eq!(refused(&board, args), error);
    }
    assert_eq!(
        refused(&board, &["item", "start", "S-9"]),
        "item not found: S-9"
    );
}

#[test]
fn an_archived_item() {
    let board = board("");
    board.ok(&["item", "archive", "S-1"]);
    assert_eq!(
        refused(&board, &["item", "start", "S-1"]),
        "S-1 is archived; restore it first"
    );

    board.ok(&["item", "unarchive", "S-1"]);
    to_review(&board);
    board.ok(&["item", "archive", "S-1"]);
    assert_eq!(
        refused(&board, &["item", "review", "start", "S-1"]),
        "S-1 is archived; unarchive it before requesting a review"
    );
    assert_eq!(
        refused(&board, &["item", "rework", "S-1", "once more"]),
        "item S-1 is archived; unarchive it first"
    );
}

#[test]
fn an_agent_that_is_still_there() {
    let board = board("");
    board.ok(&["item", "link", "S-1", "--pane", PANE, "--agent", "dev"]);
    list_agent(&board.log, "dev", PANE, "idle");
    assert_eq!(
        refused(&board, &["item", "start", "S-1"]),
        "S-1 is already linked to agent dev / pane w1:p1; unlink it first (`item unlink S-1`)"
    );

    to_review(&board);
    list_agent(&board.log, "dev", PANE, "blocked");
    let rework = ["item", "rework", "S-1", "once more"];
    assert_eq!(
        refused(&board, &rework),
        "S-1 stays in Review: dev is Waiting for Approval; answer it first \
         (`herdr agent focus dev`), then return the item again"
    );

    let agents = format!("{}.state/agents.json", board.log.display());
    fs::write(agents, "no list").expect("break the list");
    let unknown = refused(&board, &rework);
    let known =
        "S-1 stays in Review: cannot tell whether its agent is still running\n\nCaused by:\n";
    assert!(unknown.starts_with(known), "{unknown}");
}

#[test]
fn a_repository_that_no_worktree_can_start_from() {
    let board = board(WORKTREES);
    let start = ["item", "start", "S-1"];
    let repo = board.project.canonicalize().expect("path");
    let repo = repo.display();

    git_run(&board.project, &["checkout", "--quiet", "--detach"]);
    assert_eq!(
        refused(&board, &start),
        format!(
            "no base branch: the main checkout of {repo} is not on a branch; \
             set [worktree] base_branch"
        )
    );

    board.configure(&format!(
        "{WORKTREES}[worktree]\nbase_branch = \"develop\"\n"
    ));
    assert_eq!(
        refused(&board, &start),
        format!(
            "base branch develop does not exist in {repo} or has no commit yet; \
             create it, or set [worktree] base_branch to another local branch"
        )
    );

    git_run(&board.project, &["branch", "develop"]);
    board.ok(&start);
    board.ok(&["item", "move", "S-1", "ready"]);
    git_run(&board.project, &["branch", "--quiet", "-D", "develop"]);
    assert_eq!(
        refused(&board, &start),
        "S-1 was started from develop, which no longer exists; restore that branch, \
         or remove the item's worktree and its branch scrum/demo/s-1 to start over"
    );
}

#[test]
fn a_branch_that_is_checked_out_in_the_main_checkout() {
    let board = board(WORKTREES);
    // The fake Herdr only has a list of worktrees once there is one.
    board.ok(&["item", "move", "S-2", "ready"]);
    board.ok(&["item", "start", "S-2"]);
    let main = r#"{"path":"/repo","branch":"scrum/demo/s-1","is_linked_worktree":false},"#;
    let listed = format!("{}.state/earlier_worktrees", board.log.display());
    fs::write(listed, main).expect("list the main checkout");

    assert_eq!(
        refused(&board, &["item", "start", "S-1"]),
        "branch scrum/demo/s-1 is checked out in the main checkout /repo; \
         switch it away before starting S-1"
    );
}

/// Even `--force` starts no agent here, because the board would show another machine.
#[test]
fn an_item_that_is_assigned_to_a_machine() {
    let board = board("");
    board.ok(&["item", "edit", "S-1", "--machine", "mini"]);
    let error = "S-1 is assigned to the machine mini, so it cannot be started here; \
                 `item edit S-1 --clear-machine` cancels the assignment";
    let started = || board.ok(&["item", "show", "S-1"]).contains("agent:");

    for args in [
        &["item", "start", "S-1"][..],
        &["item", "start", "S-1", "--force"],
        &["item", "start", "S-1", "--dry-run"],
        &["item", "start", "S-1", "--queue"],
    ] {
        assert_eq!(refused(&board, args), error, "{args:?}");
        assert!(!started());
    }
    // Nor does one for a Rework.
    to_review(&board);
    assert_eq!(
        refused(&board, &["item", "rework", "S-1", "once more"]),
        error
    );
    assert_eq!(board.show()["item"]["status"], "review");

    board.ok(&["item", "edit", "S-1", "--clear-machine"]);
    board.ok(&["item", "rework", "S-1", "once more"]);
    assert!(started());

    // An agent works on it here now.
    let assign = ["item", "edit", "S-1", "--machine", "mini"];
    let agent = board.show()["item"]["agent_name"].clone();
    let agent = agent.as_str().expect("an agent");
    assert_eq!(
        refused(&board, &assign),
        format!("S-1 is linked to {agent} on this computer; unlink it first (`item unlink S-1`)")
    );
}

#[test]
fn an_item_in_the_start_queue_is_not_assigned() {
    let board = board("");
    board.ok(&["item", "depend", "S-1", "--on", "S-2"]);
    board.ok(&["item", "start", "S-1", "--queue"]);
    let assign = ["item", "edit", "S-1", "--machine", "mini"];
    assert_eq!(
        refused(&board, &assign),
        "S-1 is already in the start queue (queued to start · waits for S-2); \
         `item unqueue S-1` takes it out of the queue"
    );
    board.ok(&["item", "unqueue", "S-1"]);
    board.ok(&assign);
    assert_eq!(board.show()["item"]["machine"], "mini");
}
