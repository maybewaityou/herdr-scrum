//! `item test`: a Developer Agent that ends its turn until a command of its own is through has not
//! stopped, and its item stays In Progress. `own_checks.rs` has the same for `item check`, and
//! `finalizer_tests.rs` what all commands that run tests have in common.

use std::fs;
use std::io::Write;
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

use serde_json::json;

use crate::auto_review::{Board, PANE, slow};
use crate::common::{herdr_scrum, list_agent, output_within_at_most, wait_until, write_config};
use crate::notifications::everybody_syncs;
use crate::own_checks::{
    STOPPED, agent_is, agent_status, in_progress, in_review_for_the_human, state,
};
use crate::reports_from_machines::{CHECKS, Machines, database, show, status};
use crate::test_dispatch::{AGENT as DISPATCH_AGENT, PANE as DISPATCH_PANE};

/// S-1 in progress. Its agent was started a while ago and is at work.
fn at_work() -> Board {
    at_work_with("")
}

fn at_work_with(config: &str) -> Board {
    let board = Board::new(config);
    agent_is(&board, "working");
    board
}

/// What the agent runs, in its checkout.
fn test(board: &Board, key: &str, command: &[&str]) -> Command {
    let mut test = board.command(&[&["item", "test", key, "--"], command].concat());
    test.env("HERDR_PANE_ID", PANE);
    test
}

/// The agent has started a command that goes on until [`let_it_end`].
fn slow_test(board: &Board) -> Child {
    fs::write(board.temp.path().join("hold"), "").expect("hold the test");
    let mut test = test(board, "S-1", &["sh", "-c", &slow()]);
    let test = test.stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    let test = test.expect("start the test");
    board.wait_until_ran("begin");
    test
}

fn let_it_end(board: &Board) {
    fs::remove_file(board.temp.path().join("hold")).expect("let it end");
}

/// The test has ended so long ago that the agent would have gone on by now.
fn let_grace_pass(board: &Board) {
    board.age("finalizer_test", "ended_at", 60);
}

#[track_caller]
fn assert_goes_on(board: &Board) {
    assert_eq!(state(board), in_progress());
    assert_eq!(board.events("agent_sync"), 0);
    assert_eq!(board.notifications(), "");
}

/// It is marked as having no Completion Report, and the human was told so once, however many
/// processes look at it.
#[track_caller]
fn assert_stopped(board: &Board) {
    everybody_syncs(board);
    assert_eq!(state(board), in_review_for_the_human());
    assert_eq!(board.show()["completion_report"]["state"], "missing");
    let told = board.notifications();
    assert_eq!(told.matches(STOPPED).count(), 1, "{told}");
    assert_eq!(told.lines().count(), 1, "{told}");
}

#[test]
fn an_agent_that_waits_for_its_own_command_has_not_stopped() {
    for rest in ["done", "idle"] {
        let board = at_work();
        let mut test = slow_test(&board);
        agent_is(&board, rest);
        assert_goes_on(&board);
        assert_eq!(agent_status(&board), "working");

        // It has yet to notice that the command is through.
        let_it_end(&board);
        assert!(test.wait().expect("wait").success());
        agent_is(&board, rest);
        assert_goes_on(&board);
        assert_eq!(agent_status(&board), rest);

        agent_is(&board, "working");
        let_grace_pass(&board);
        agent_is(&board, "working");
        assert_goes_on(&board);
        board.report();
        agent_is(&board, rest);
        let shown = board.show();
        assert_eq!(shown["completion_report"]["state"], "reported", "{shown}");
        assert!(!board.notifications().contains(STOPPED));
    }
}

#[test]
fn an_agent_that_does_not_go_on_after_its_command_has_stopped() {
    let board = at_work();
    let mut test = slow_test(&board);
    agent_is(&board, "idle");
    let_it_end(&board);
    test.wait().expect("wait");
    agent_is(&board, "idle");
    assert_goes_on(&board);
    let_grace_pass(&board);
    agent_is(&board, "idle");
    assert_stopped(&board);
}

/// The database still says that the command goes on, as after a restart of the computer.
#[test]
fn an_agent_does_not_wait_for_a_command_that_was_killed() {
    let board = at_work();
    let mut test = slow_test(&board);
    agent_is(&board, "idle");
    test.kill().expect("kill");
    test.wait().expect("wait");
    assert_eq!(agent_status(&board), "idle", "nobody runs it");
    // It may start over.
    agent_is(&board, "idle");
    assert_goes_on(&board);
    let_grace_pass(&board);
    agent_is(&board, "idle");
    assert_stopped(&board);
    let_it_end(&board);
}

#[test]
fn a_command_that_does_not_end_does_not_keep_the_item_in_progress_forever() {
    let board = at_work();
    let mut test = slow_test(&board);
    agent_is(&board, "idle");
    assert_goes_on(&board);
    board.age("finalizer_test", "started_at", 60 * 60);
    assert_eq!(agent_status(&board), "idle");
    agent_is(&board, "idle");
    assert_stopped(&board);

    // Its end alone is no sign that anybody goes on.
    let_it_end(&board);
    assert!(test.wait().expect("wait").success());
    agent_is(&board, "idle");
    assert_stopped(&board);
}

/// Herdr says that the agent has stopped, and nothing when its command is through. The hook
/// ends at once; the process that ends the command has the board look again after the grace.
#[test]
fn the_event_hook_leaves_the_wait_for_the_command_to_its_end() {
    let board = at_work();
    fs::write(board.temp.path().join("hold"), "").expect("hold the test");
    let mut command = test(&board, "S-1", &["sh", "-c", &slow()]);
    command.env("HERDR_SCRUM_TEST_CHECKS_GRACE_MS", "1500");
    let mut test = command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the test");
    board.wait_until_ran("begin");
    list_agent(&board.log, "dev", PANE, "done");
    let event = json!({
        "event": "pane_agent_status_changed",
        "data": { "pane_id": PANE, "agent_status": "done" },
    });
    let mut hook = board.command(&["agent-event"]);
    hook.env("HERDR_PLUGIN_EVENT_JSON", event.to_string());
    hook.stdout(Stdio::piped());
    let output = output_within_at_most(
        hook,
        Duration::from_secs(5),
        "the hook while the command runs",
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_goes_on(&board);
    let_it_end(&board);
    test.wait().expect("wait");
    wait_until("the board follows after the command", || {
        state(&board) == in_review_for_the_human()
    });
    wait_until("the human is told", || {
        board.notifications().contains(STOPPED)
    });
    let told = board.notifications();
    assert_eq!(told.lines().count(), 1, "{told}");
    assert!(told.contains(STOPPED), "{told}");
}

/// Run a command that reads its input, and compare all that can be seen of it.
#[track_caller]
fn assert_runs_as_usual(mut test: Command, why: &str) {
    let test = test.stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut test = test.stderr(Stdio::piped()).spawn().expect("run a test");
    let mut input = test.stdin.take().expect("piped");
    input.write_all(b"in\n").expect("write");
    drop(input);
    let Output {
        status,
        stdout,
        stderr,
    } = test.wait_with_output().expect("wait");
    let said = [stdout, stderr].map(|said| String::from_utf8_lossy(&said).into_owned());
    assert_eq!(said, ["in\nout\n", "why\n"], "{why}");
    assert_eq!(status.code(), Some(3), "{why}");
}

const COMMAND: [&str; 3] = ["sh", "-c", "cat; echo out; echo why >&2; exit 3"];

/// It is a part of the work, whatever the board says.
#[test]
fn the_command_runs_as_usual_also_if_the_board_cannot_take_it_down() {
    let board = at_work();
    let taken_down = || -> i64 {
        let database = rusqlite::Connection::open(board.temp.path().join("state/scrum.db"));
        let count = "SELECT COUNT(*) FROM finalizer_test";
        let count = database
            .expect("open")
            .query_row(count, [], |row| row.get(0));
        count.expect("count")
    };
    assert_runs_as_usual(test(&board, "S-1", &COMMAND), "an item in progress");
    assert_eq!(taken_down(), 1);

    assert_runs_as_usual(test(&board, "S-9", &COMMAND), "no such item");
    let mut elsewhere = herdr_scrum();
    elsewhere.args(["--board", "nowhere", "item", "test", "S-1", "--"]);
    let state = board.temp.path().join("state");
    elsewhere
        .args(COMMAND)
        .env("HERDR_PLUGIN_STATE_DIR", &state)
        .env("HERDR_PLUGIN_CONFIG_DIR", board.temp.path().join("config"));
    assert_runs_as_usual(elsewhere, "no such board");

    let other = board.temp.path().join("other");
    let in_other = || {
        let mut test = test(&board, "S-1", &COMMAND);
        test.env("HERDR_PLUGIN_STATE_DIR", &other);
        test
    };
    assert_runs_as_usual(in_other(), "no database");
    assert!(!other.join("scrum.db").exists(), "nothing was created");
    fs::create_dir_all(&other).expect("a directory");
    fs::write(other.join("scrum.db"), "no database".repeat(100)).expect("write");
    assert_runs_as_usual(in_other(), "no readable database");

    board.report();
    assert_runs_as_usual(test(&board, "S-1", &COMMAND), "an item in Review");
    assert_eq!(taken_down(), 1, "nobody works on it");
}

#[test]
fn the_brief_says_how_to_wait_for_a_command() {
    for (language, before) in [
        ("en", "Start a background command that you will wait for"),
        ("zh", "放到后台、并且要等它结束的命令这样运行"),
    ] {
        let board = Board::with_an_item("");
        let config = format!("agent_language = \"{language}\"\n");
        write_config(&board.temp.path().join("config"), &config);
        let brief = board.ok(&["item", "start", "S-1", "--agent", "claude", "--dry-run"]);
        let command = "--board demo item test S-1 -- <";
        assert_eq!(brief.matches(command).count(), 1, "{brief}");
        let (rule, _) = brief.split_once(command).expect("the command");
        let rule = rule.lines().rev().nth(1).expect("the line before");
        assert!(rule.contains(before), "{brief}");
    }
}

/// The board waits as long as `[agent_tests] max_mins` says, shorter or longer than an hour.
#[test]
fn the_board_waits_for_a_command_as_long_as_the_setting_says() {
    for (max_mins, until_running, until_stopped) in [(120, 90, 120), (5, 4, 5)] {
        let board = at_work_with(&format!("[agent_tests]\nmax_mins = {max_mins}\n"));
        let mut test = slow_test(&board);
        agent_is(&board, "idle");
        assert_goes_on(&board);
        board.age("finalizer_test", "started_at", until_running * 60);
        assert_eq!(agent_status(&board), "working");
        agent_is(&board, "idle");
        assert_goes_on(&board);
        board.age(
            "finalizer_test",
            "started_at",
            (until_stopped - until_running) * 60,
        );
        assert_eq!(agent_status(&board), "idle");
        agent_is(&board, "idle");
        assert_stopped(&board);
        let_it_end(&board);
        test.wait().expect("wait");
    }
}

/// A command that already runs follows the setting that the board reads now, without a restart.
#[test]
fn a_command_that_already_runs_follows_the_current_setting() {
    let board = at_work();
    let mut test = slow_test(&board);
    agent_is(&board, "idle");
    assert_goes_on(&board);
    board.age("finalizer_test", "started_at", 90 * 60);
    board.configure("[agent_tests]\nmax_mins = 120\n");
    assert_eq!(agent_status(&board), "working");
    agent_is(&board, "idle");
    assert_goes_on(&board);
    board.configure("[agent_tests]\nmax_mins = 60\n");
    assert_eq!(agent_status(&board), "idle");
    agent_is(&board, "idle");
    assert_stopped(&board);
    let_it_end(&board);
    test.wait().expect("wait");
}

/// A command that runs on another machine counts as long as the `[agent_tests] max_mins` there
/// says, not as the one of the main machine.
#[test]
fn a_command_at_another_machine_counts_by_the_setting_there() {
    let machines = Machines::new(1, "[agent_tests]\nmax_mins = 5\n");
    let Machines { hub, mac, mini, .. } = &machines;
    mini.configure(&format!("[agent_tests]\nmax_mins = 120\n{CHECKS}"));
    // The agent starts a test that goes on until the test lets it end.
    fs::write(mini.path("hold"), "").expect("hold the test");
    let mut command = mini.command(&["item", "test", "S-1", "--", "sh", "-c", &slow()]);
    command
        .current_dir(machines.worktree(1))
        .env("HERDR_PANE_ID", DISPATCH_PANE)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut test = command.spawn().expect("start the test");
    wait_until("the test begins", || mini.path("ran").exists());
    // Herdr says that the agent has ended its turn while its command runs.
    list_agent(
        &mini.path("herdr.log"),
        DISPATCH_AGENT,
        DISPATCH_PANE,
        "idle",
    );
    // The command has run longer than the five minutes of the main machine, and shorter than
    // the 120 minutes of the machine where it runs.
    let aged = "UPDATE finalizer_test
                SET started_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-10 minutes')";
    assert_eq!(database(mini).execute(aged, []).expect("age the test"), 1);
    let link_was_long_ago = "UPDATE item
                             SET updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-1 hour')";
    assert_eq!(
        database(mini)
            .execute(link_was_long_ago, [])
            .expect("age the link"),
        1
    );
    machines.pass_on();
    // Only the setting of the machine where the command runs counts.
    assert_eq!(status(mini, 1), "in_progress");
    assert_eq!(status(mac, 1), "in_progress");
    let told = hub.told_about("S-1");
    let last = told.last().map(|told| &told[0]);
    assert_eq!(last, Some(&json!("working")), "{told:?}");

    // Once the setting at the machine where the command runs is shorter, it counts no longer.
    mac.configure(&format!(
        "enabled = true\n[agent_tests]\nmax_mins = 120\n{CHECKS}"
    ));
    mini.configure(&format!("[agent_tests]\nmax_mins = 5\n{CHECKS}"));
    machines.pass_on();
    assert_eq!(status(mini, 1), "review");
    assert_eq!(status(mac, 1), "review");
    assert_eq!(show(mac, 1)["completion_report"]["state"], "missing");

    fs::remove_file(mini.path("hold")).expect("let the test end");
    let ended = test.wait().expect("wait for the test");
    assert!(ended.success(), "{ended:?}");
}
