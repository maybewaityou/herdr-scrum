//! A Developer Agent runs the Definition of Done checks itself, once, before it reports.
//! What has passed then does not run again, and an agent that waits for them has not stopped.

use std::fs;
use std::io::Read;
use std::process::{Child, Command, Output, Stdio};
use std::sync::Barrier;
use std::sync::Condvar;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::agent_event::hook_args;
use crate::auto_review::{AUTO, Board, CHECKS, PANE, succeeded};
use crate::common::{PATIENCE, list_agent, list_agents, output_within_at_most, wait_until};

const REFUSED: &str = "only In Progress and Review items can be checked";

/// One check that goes on while `hold` exists.
fn slow() -> String {
    let tests = std::process::id();
    format!(
        r#"
[dod]
items = [{{ text = "tests pass", check = """
echo begin >> ../ran; while test -f ../hold && kill -0 {tests} 2>/dev/null; do sleep 0.02; done; echo end >> ../ran""" }}]
"#
    )
}

/// S-1 in progress with a check that goes on until [`Slow::end`].
struct Slow {
    board: Board,
    run: Child,
}

impl Slow {
    fn started() -> Self {
        Self::started_with(&[])
    }

    fn started_with(options: &[&str]) -> Self {
        Self::started_on(Board::new(&format!("{AUTO}{}", slow())), None, options, &[])
    }

    /// The agent of S-1 has started them in the background and is still at work.
    fn by_the_agent(config: &str) -> Self {
        let board = Board::new(&format!("{config}{}", slow()));
        list_agent(&board.log, "dev", PANE, "working");
        Self::started_on(board, Some(PANE), &[], &[])
    }

    fn started_on(
        board: Board,
        pane: Option<&str>,
        options: &[&str],
        envs: &[(&str, &str)],
    ) -> Self {
        fs::write(board.temp.path().join("hold"), "").expect("hold the check");
        let mut run = board.command(&["item", "check", "S-1"]);
        run.envs(pane.map(|pane| ("HERDR_PANE_ID", pane)));
        run.envs(envs.iter().copied());
        let run = run.args(options);
        let run = run.stdout(Stdio::piped()).stderr(Stdio::piped());
        let run = run.spawn().expect("item check");
        // A round is running a moment before its commit is known.
        board.wait_until_ran("begin");
        Self { board, run }
    }

    fn end(&mut self) -> Output {
        fs::remove_file(self.board.temp.path().join("hold")).expect("let it end");
        let status = self.run.wait().expect("wait");
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let mut pipe = self.run.stdout.take().expect("piped");
        pipe.read_to_end(&mut stdout).expect("read stdout");
        let mut pipe = self.run.stderr.take().expect("piped");
        pipe.read_to_end(&mut stderr).expect("read stderr");
        Output {
            status,
            stdout,
            stderr,
        }
    }

    /// The error of a run that ends without a result.
    fn end_without_result(&mut self) -> String {
        let output = self.end();
        assert!(!output.status.success(), "{output:?}");
        let error = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(
            error.contains("the checks of S-1 have no result: "),
            "{error}"
        );
        error
    }

    fn kill(&mut self) {
        self.run.kill().expect("kill");
        self.run.wait().expect("wait");
    }
}

/// The agent of S-1 is like this from now on. Nothing has happened to the item for a while, and a
/// sync looks at both. Returns what that says.
pub fn agent_is(board: &Board, status: &str) -> String {
    list_agent(&board.log, "dev", PANE, status);
    board.age("item", "updated_at", 60);
    board.ok(&["sync"])
}

/// The status of S-1, and how many items wait for the human.
pub fn state(board: &Board) -> (String, i64) {
    let status = board.show()["item"]["status"].clone();
    let boards: Value = serde_json::from_str(&board.ok(&["boards", "--json"])).expect("json");
    let turns = boards[0]["your_turn"].as_i64().expect("your_turn");
    (status.as_str().expect("status").to_string(), turns)
}

pub fn in_progress() -> (String, i64) {
    ("in_progress".to_string(), 0)
}

pub fn in_review_for_the_human() -> (String, i64) {
    ("review".to_string(), 1)
}

/// What the board says about the agent of S-1.
pub fn agent_status(board: &Board) -> Value {
    let standup: Value = serde_json::from_str(&board.ok(&["standup", "--json"])).expect("json");
    standup["today"][0]["agent_status"].clone()
}

/// The checks of S-1 have ended so long ago that its agent would have gone on by now.
fn let_grace_pass(board: &Board) {
    board.age("item_check", "finished_at", 60);
}

pub const STOPPED: &str = "S-1 needs you: agent stopped without a Completion Report";

#[test]
fn only_what_is_in_progress_or_in_review_can_be_checked() {
    let board = Board::with_an_item(CHECKS);
    let refused = |status: &str| {
        let error = board.fails(&["item", "check", "S-1"]);
        assert!(
            error.contains(&format!("S-1 is {status}; {REFUSED}")),
            "{error}"
        );
    };
    refused("Ready");
    board.ok(&["item", "move", "S-1", "backlog"]);
    refused("Backlog");
    board.ok(&["item", "move", "S-1", "cancelled"]);
    refused("Cancelled");
    for status in ["backlog", "ready", "in-progress"] {
        board.ok(&["item", "move", "S-1", status]);
    }
    board.ok(&["item", "block", "S-1", "--reason", "no access"]);
    refused("Blocked");
    assert_eq!(board.ran(), "");

    board.ok(&["item", "unblock", "S-1"]);
    board.commit("ok");
    board.ok(&["item", "check", "S-1"]);
    board.report();
    board.ok(&["item", "check", "S-1"]);
    board.ok(&["item", "move", "S-1", "done"]);
    refused("Done");
    assert_eq!(board.ran(), "lint test", "all of that is about one commit");
}

#[test]
fn what_passed_before_the_report_does_not_run_again() {
    let board = Board::new(&format!("{AUTO}{CHECKS}"));
    let commit = board.commit("ok");
    let output = board.run(&["item", "check", "S-1"]);
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    let output = succeeded(output);
    let passed = format!("2/2 DoD checks passed on commit {}", &commit[..7]);
    assert!(output.contains(&passed), "{output}");
    assert_eq!(
        latest_check_note(&board),
        format!("2/2 DoD checks passed on {}", &commit[..7])
    );
    let shown = board.show();
    assert_eq!(shown["item"]["status"], "in_progress");
    assert_eq!(shown["check_round"]["state"], "passed");
    assert_eq!(shown["check_round"]["commit"], commit);

    let output = board.report();
    assert!(output.contains("have already passed"), "{output}");
    assert!(output.contains("starting a Reviewer from tab"), "{output}");
    let tabs = board.tab_commands();
    assert!(
        tabs.len() == 1 && !tabs[0].contains("item check"),
        "{tabs:?}"
    );
    assert_eq!(board.ran(), "lint test");

    board.commit("more");
    board.report();
    succeeded(board.run_tab());
    assert_eq!(board.ran(), "lint test lint test", "another commit");
}

#[test]
fn only_what_failed_before_the_report_runs_again() {
    let board = Board::new(&format!("{AUTO}{CHECKS}"));
    let error = board.fails(&["item", "check", "S-1"]);
    let advice = "S-1 fails 1 of 2 DoD checks; fix that, commit, and run `item check S-1` again";
    assert!(error.contains(advice), "{error}");
    assert_eq!(board.round()["state"], "failed");
    assert_eq!(board.notifications(), "", "its agent goes on");

    board.report();
    let transcript = succeeded(board.run_tab());
    assert!(transcript.contains("passed earlier on"), "{transcript}");
    assert_eq!(board.ran(), "lint test test");
}

/// What it finds in Review is about the item as it was reported.
#[test]
fn a_failure_before_the_report_is_not_one_of_the_review() {
    let board = Board::new(CHECKS);
    board.fails(&["item", "check", "S-1"]);
    board.commit("ok");
    board.report();
    assert!(board.round().is_null(), "{}", board.round());
}

#[test]
fn results_on_uncommitted_changes_are_said_not_to_count() {
    let board = Board::new(&format!("{AUTO}{CHECKS}"));
    let advice = "do not count once S-1 is reported: commit, then run `item check S-1` again";
    fs::write(board.project.join("ok"), "").expect("write");
    let output = board.run(&["item", "check", "S-1"]);
    let warning = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(warning.contains(advice), "{warning}");
    let transcript = succeeded(output);
    let before = transcript.split("[1/2]").next().expect("the beginning");
    assert!(before.contains(advice), "{transcript}");
    assert!(board.round()["commit"].is_null());

    board.commit("ok");
    board.report();
    succeeded(board.run_tab());
    assert_eq!(board.ran(), "lint test lint test");
}

#[test]
fn results_on_a_checkout_that_has_changed_are_said_not_to_count() {
    let commits = "git add . && git commit --quiet --allow-empty -m generated";
    for (check, advice) in [
        ("touch generated", "commit, then run `item check S-1` again"),
        (commits, "run `item check S-1` again"),
    ] {
        let dod = format!("[dod]\nitems = [{{ text = \"generate\", check = \"{check}\" }}]\n");
        let board = Board::new(&dod);
        let output = board.run(&["item", "check", "S-1", "--json"]);
        let warning = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(warning.contains("do not count once"), "{check}: {warning}");
        assert!(warning.contains(advice), "{check}: {warning}");
        succeeded(output);
    }
}

#[test]
fn a_report_while_they_run_waits_for_that_run() {
    let mut slow = Slow::started();
    let output = slow.board.report();
    assert!(!output.contains("DoD checks"), "{output}");
    slow.board.ok(&["sync"]);
    assert_eq!(slow.board.tab_commands(), [""; 0]);
    assert_eq!(slow.board.step(), "checking");

    succeeded(slow.end());
    assert_eq!(slow.board.ran(), "begin end");
    assert_eq!(slow.board.step(), "asking");
    assert_eq!(slow.board.tab_commands().len(), 1);
}

#[test]
fn a_report_of_another_commit_runs_them_after_the_run_that_goes_on() {
    let mut slow = Slow::started();
    slow.board.commit("late");
    slow.board.report();
    let mut tab = slow.board.tab();
    let tab = tab.stdout(Stdio::null()).stderr(Stdio::null());
    let mut tab = tab.spawn().expect("run the tab's command");
    slow.board.wait_for_round("running");
    assert_eq!(slow.board.ran(), "begin");

    let error = slow.end_without_result();
    assert!(error.contains("a run of its own"), "{error}");
    assert!(
        error.contains("`item show S-1` shows its result"),
        "{error}"
    );
    assert!(tab.wait().expect("wait").success());
    assert_eq!(slow.board.ran(), "begin end begin end");
    assert_eq!(slow.board.step(), "reviewing");
}

/// `item check S-1 && item move S-1 review` must not report it then.
#[test]
fn a_run_whose_item_was_moved_meanwhile_fails() {
    let again = "run `item check S-1` again";
    for (moves, why, advice) in [
        (&["ready"][..], "it is Ready now", again),
        (&["cancelled"], "it is Cancelled now", "nobody needs them"),
        (&["ready", "in-progress"], "it was moved", again),
    ] {
        let mut slow = Slow::started();
        for status in moves {
            slow.board.ok(&["item", "move", "S-1", status]);
        }
        let error = slow.end_without_result();
        assert!(error.contains(why) && error.contains(advice), "{error}");
        assert_eq!(slow.board.events("dod_checked"), 0, "{moves:?}");
    }
}

#[test]
fn a_run_without_a_result_prints_no_json() {
    let mut slow = Slow::started_with(&["--json"]);
    slow.board.ok(&["item", "move", "S-1", "ready"]);
    let output = slow.end();
    assert!(!output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
}

/// A tool of the agent may give a command less time than the checks take.
#[test]
fn a_run_that_was_stopped_does_not_hold_up_the_report() {
    for synced in [false, true] {
        let mut slow = Slow::started();
        slow.kill();
        if synced {
            let output = slow.board.ok(&["sync"]);
            assert!(!output.contains("DoD checks"), "{output}");
            assert_eq!(slow.board.round()["state"], "cancelled");
        }
        let output = slow.board.report();
        assert!(output.contains("running the DoD checks in tab"), "{output}");
        assert_eq!(slow.board.notifications(), "", "synced: {synced}");
    }
}

#[test]
fn a_run_that_ends_with_its_agent_after_the_report_starts_over_in_a_tab() {
    let mut slow = Slow::started();
    slow.board.report();
    slow.kill();
    let output = slow.board.ok(&["sync"]);
    assert!(output.contains("running the DoD checks in tab"), "{output}");
    fs::remove_file(slow.board.temp.path().join("hold")).expect("let it end");
    succeeded(slow.board.run_tab());
    assert_eq!(slow.board.step(), "reviewing");
    assert_eq!(slow.board.notifications(), "");
}

#[test]
fn an_agent_that_ends_its_turn_until_its_checks_are_through_has_not_stopped() {
    for rest in ["done", "idle"] {
        let mut slow = Slow::by_the_agent("");
        assert_eq!(agent_status(&slow.board), "working");
        let said = agent_is(&slow.board, rest);
        assert!(said.contains("no agent-driven status changes"), "{said}");
        assert_eq!(state(&slow.board), in_progress());
        assert_eq!(agent_status(&slow.board), "checking");

        // It has yet to notice that they are through.
        succeeded(slow.end());
        agent_is(&slow.board, rest);
        assert_eq!(state(&slow.board), in_progress());
        assert_eq!(agent_status(&slow.board), rest);

        agent_is(&slow.board, "working");
        slow.board.report();
        agent_is(&slow.board, rest);
        let shown = slow.board.show();
        assert_eq!(shown["item"]["status"], "review");
        assert_eq!(shown["completion_report"]["state"], "reported", "{shown}");
        assert_eq!(slow.board.events("agent_sync"), 0);
        assert!(!slow.board.notifications().contains("agent stopped"));
    }
}

#[test]
fn an_agent_that_does_not_go_on_after_its_checks_has_stopped() {
    let mut slow = Slow::by_the_agent("");
    agent_is(&slow.board, "idle");
    succeeded(slow.end());
    agent_is(&slow.board, "idle");
    assert_eq!(state(&slow.board), in_progress());
    assert_eq!(slow.board.notifications(), "");

    let_grace_pass(&slow.board);
    let said = agent_is(&slow.board, "idle");
    assert!(said.contains("no Completion Report"), "{said}");
    assert_eq!(state(&slow.board), in_review_for_the_human());
    assert_eq!(slow.board.show()["completion_report"]["state"], "missing");
    let told = slow.board.notifications();
    assert!(told.contains(STOPPED), "{told}");
}

/// The database still says that they run, as after a restart of the computer.
#[test]
fn an_agent_does_not_wait_forever_for_checks_that_were_killed() {
    let mut slow = Slow::by_the_agent("");
    agent_is(&slow.board, "idle");
    slow.kill();
    assert_eq!(slow.board.round()["state"], "running");
    assert_eq!(agent_status(&slow.board), "idle", "nobody runs them");
    agent_is(&slow.board, "idle");
    assert_eq!(slow.board.round()["state"], "cancelled");
    assert_eq!(state(&slow.board), in_progress(), "it may start over");

    let_grace_pass(&slow.board);
    agent_is(&slow.board, "idle");
    assert_eq!(state(&slow.board), in_review_for_the_human());
}

#[test]
fn an_agent_that_exits_while_its_checks_run_is_noticed_at_once() {
    let mut slow = Slow::by_the_agent("");
    agent_is(&slow.board, "idle");
    list_agents(&slow.board.log, &[]);
    slow.board.ok(&["sync"]);
    assert_eq!(state(&slow.board), in_review_for_the_human());
    let told = slow.board.notifications();
    let exited = "S-1 needs you: agent exited without a Completion Report";
    assert!(told.contains(exited), "{told}");
    slow.kill();
}

#[test]
fn an_agent_that_waits_for_approval_while_its_checks_run_is_blocked() {
    let mut slow = Slow::by_the_agent("");
    agent_is(&slow.board, "blocked");
    assert_eq!(slow.board.show()["item"]["blocked_by"], "agent");
    assert_eq!(state(&slow.board), ("blocked".to_string(), 1));

    // It got the approval, and its turn was over before a sync saw it at work.
    agent_is(&slow.board, "done");
    assert_eq!(state(&slow.board), in_progress());
    succeeded(slow.end());
}

/// The agent cannot run them a second time meanwhile, so it may wait for these.
#[test]
fn it_does_not_matter_that_a_human_has_started_the_checks() {
    let mut slow = Slow::started();
    agent_is(&slow.board, "done");
    assert_eq!(state(&slow.board), in_progress());
    succeeded(slow.end());
    let_grace_pass(&slow.board);
    agent_is(&slow.board, "done");
    assert_eq!(state(&slow.board), in_review_for_the_human());
}

/// They were about what the agent had reported. Nobody waits for them any more.
#[test]
fn checks_of_an_automatic_review_excuse_no_agent_that_has_the_item_back() {
    let board = Board::new(&format!("{AUTO}{}", slow()));
    fs::write(board.temp.path().join("hold"), "").expect("hold the check");
    board.report();
    let mut tab = board.tab();
    let tab = tab.stdout(Stdio::null()).stderr(Stdio::null());
    let mut tab = tab.spawn().expect("run the tab's command");
    board.wait_until_ran("begin");
    board.ok(&["item", "move", "S-1", "in-progress"]);
    agent_is(&board, "working");
    assert_eq!(state(&board), in_progress());
    agent_is(&board, "done");
    assert_eq!(state(&board), in_review_for_the_human());
    fs::remove_file(board.temp.path().join("hold")).expect("let it end");
    tab.wait().expect("wait");
}

#[test]
fn an_item_whose_agent_waits_for_its_checks_keeps_its_place_in_progress() {
    let mut slow = Slow::by_the_agent("[wip_limits]\nin_progress = 1\n");
    let board = &slow.board;
    board.ok(&["item", "new", "next"]);
    board.ok(&["item", "move", "S-2", "ready"]);
    board.ok(&["item", "start", "S-2", "--queue", "--agent", "claude"]);
    let started = |board: &Board| {
        let commands = board.tab_commands().into_iter();
        commands
            .filter(|command| command.contains(" item start-queued S-2"))
            .count()
    };
    agent_is(board, "idle");
    assert_eq!(started(board), 0);

    succeeded(slow.end());
    let board = &slow.board;
    agent_is(board, "idle");
    assert_eq!(started(board), 0);
    let_grace_pass(board);
    agent_is(board, "idle");
    assert_eq!(started(board), 1, "there is room now");
}

/// Herdr says that the agent has stopped, and nothing when the checks are through. The hook
/// ends at once, without waiting for the checks and without looking again and again.
#[test]
fn the_event_hook_ends_while_the_checks_run() {
    let mut slow = Slow::started_on(
        Board::new(&format!("{AUTO}{}", slow())),
        None,
        &[],
        &[("HERDR_SCRUM_TEST_CHECKS_GRACE_MS", "300")],
    );
    let args = hook_args();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let hook = |board: &Board| -> Command {
        let event = json!({
            "event": "pane_agent_status_changed",
            "data": { "type": "pane_agent_status_changed", "pane_id": PANE },
        });
        let mut hook = board.command(&args);
        hook.env("HERDR_PLUGIN_EVENT_JSON", event.to_string());
        hook.env("HERDR_SCRUM_TEST_CHECKS_GRACE_MS", "300");
        hook.stdout(Stdio::piped());
        hook
    };
    list_agent(&slow.board.log, "dev", PANE, "done");
    slow.board.age("item", "updated_at", 60);
    let calls = || {
        let log = fs::read_to_string(&slow.board.log).unwrap_or_default();
        log.matches("agent list").count()
    };
    let output =
        output_within_at_most(hook(&slow.board), PATIENCE, "the hook while the checks run");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(state(&slow.board), in_progress());
    let read = calls();
    // Nothing looks again, now or a few checks graces later, while they still run.
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(calls(), read, "the hook runs again and again");
    succeeded(slow.end());
}

/// No background timer, no live connection and no event: the process that ends the checks has
/// the board look again when the agent counts as stopped.
#[test]
fn the_board_follows_after_the_checks_end_without_a_timer() {
    let board = Board::new(&format!("{AUTO}{}", slow()));
    list_agent(&board.log, "dev", PANE, "working");
    let mut slow = Slow::started_on(
        board,
        Some(PANE),
        &[],
        &[("HERDR_SCRUM_TEST_CHECKS_GRACE_MS", "1500")],
    );
    list_agent(&slow.board.log, "dev", PANE, "done");
    slow.board.age("item", "updated_at", 60);
    succeeded(slow.end());
    wait_until("the board follows after the checks", || {
        state(&slow.board) == in_review_for_the_human()
    });
    assert_eq!(slow.board.show()["completion_report"]["state"], "missing");
    wait_until("the human is told", || {
        slow.board.notifications().contains(STOPPED)
    });
    let told = slow.board.notifications();
    assert_eq!(told.lines().count(), 1, "{told}");
}

/// The agent was still at work when the checks ended, and stopped within their grace. The hook
/// leaves the wait to a sync of its own as well, and ends at once.
#[test]
fn the_hook_hands_the_grace_after_the_checks_to_a_sync() {
    let board = Board::new(&format!("{AUTO}{}", slow()));
    list_agent(&board.log, "dev", PANE, "working");
    let mut slow = Slow::started_on(
        board,
        Some(PANE),
        &[],
        &[("HERDR_SCRUM_TEST_CHECKS_GRACE_MS", "1500")],
    );
    slow.board.age("item", "updated_at", 60);
    succeeded(slow.end());
    assert_eq!(state(&slow.board), in_progress());

    list_agent(&slow.board.log, "dev", PANE, "done");
    let event = json!({
        "event": "pane_agent_status_changed",
        "data": { "type": "pane_agent_status_changed", "pane_id": PANE },
    });
    let mut hook = slow.board.command(&["agent-event"]);
    hook.env("HERDR_PLUGIN_EVENT_JSON", event.to_string());
    hook.env("HERDR_SCRUM_TEST_CHECKS_GRACE_MS", "1500");
    hook.stdout(Stdio::piped());
    let output = output_within_at_most(hook, PATIENCE, "the hook after the checks ended");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    wait_until("the board follows after the checks grace", || {
        state(&slow.board) == in_review_for_the_human()
    });
    wait_until("the human is told", || {
        slow.board.notifications().contains(STOPPED)
    });
    let told = slow.board.notifications();
    assert_eq!(told.lines().count(), 1, "{told}");
}

/// Herdr 0.9.5 runs at most 32 plugin commands at the same time and drops the rest. With
/// several long checks and 40 events, every hook ends soon enough for all of them to run.
#[test]
fn forty_events_with_long_checks_do_not_use_up_the_herdr_slots() {
    const EVENTS: usize = 40;
    const SLOTS: usize = 32;
    let boards: Vec<Board> = (0..4)
        .map(|_| Board::new(&format!("{AUTO}{}", slow())))
        .collect();
    let mut checks: Vec<Child> = boards
        .iter()
        .map(|board| {
            fs::write(board.temp.path().join("hold"), "").expect("hold the checks");
            let mut check = board.command(&["item", "check", "S-1"]);
            check
                .env("HERDR_SCRUM_TEST_CHECKS_GRACE_MS", "300")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("run the checks")
        })
        .collect();
    for board in &boards {
        board.wait_until_ran("begin");
        list_agent(&board.log, "dev", PANE, "done");
    }

    let barrier = Barrier::new(EVENTS);
    let slots = Mutex::new(0usize);
    let freed = Condvar::new();
    let dropped = AtomicUsize::new(0);
    let completed = AtomicUsize::new(0);
    thread::scope(|scope| {
        let mut hooks = Vec::new();
        for event in 0..EVENTS {
            let board = &boards[event % boards.len()];
            let barrier = &barrier;
            let slots = &slots;
            let freed = &freed;
            let dropped = &dropped;
            let completed = &completed;
            hooks.push(scope.spawn(move || {
                barrier.wait();
                // PATIENCE only keeps a hook that never ends, or a full row of them, from
                // hanging the test.
                let deadline = Instant::now() + PATIENCE;
                let mut count = slots.lock().expect("slots");
                loop {
                    if *count < SLOTS {
                        *count += 1;
                        break;
                    }
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        dropped.fetch_add(1, Ordering::SeqCst);
                        return;
                    }
                    let (guard, timeout) = freed.wait_timeout(count, left).expect("wait");
                    count = guard;
                    if timeout.timed_out() && *count >= SLOTS {
                        dropped.fetch_add(1, Ordering::SeqCst);
                        return;
                    }
                }
                drop(count);
                let event = json!({
                    "event": "pane_agent_status_changed",
                    "data": { "type": "pane_agent_status_changed", "pane_id": PANE },
                });
                let mut hook = board.command(&["agent-event"]);
                hook.env("HERDR_PLUGIN_EVENT_JSON", event.to_string());
                hook.stdout(Stdio::null()).stderr(Stdio::null());
                let mut child = hook.spawn().expect("start the hook");
                let begun = Instant::now();
                loop {
                    if child.try_wait().expect("ask for its end").is_some() {
                        completed.fetch_add(1, Ordering::SeqCst);
                        break;
                    }
                    if begun.elapsed() >= PATIENCE {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                let mut count = slots.lock().expect("slots");
                *count -= 1;
                freed.notify_one();
            }));
        }
        for hook in hooks {
            hook.join().expect("a hook");
        }
    });
    assert_eq!(
        dropped.load(Ordering::SeqCst),
        0,
        "events were lost when Herdr's slots were full"
    );
    assert_eq!(completed.load(Ordering::SeqCst), EVENTS, "every hook ended");

    for board in &boards {
        fs::remove_file(board.temp.path().join("hold")).expect("let the checks end");
    }
    for check in &mut checks {
        assert!(check.wait().expect("wait").success());
    }
}

/// It had to ask before it could run the command, so the board shows it as blocked.
#[test]
fn an_agent_that_got_the_approval_for_it_is_not_refused() {
    let board = Board::new(CHECKS);
    board.commit("ok");
    list_agent(&board.log, "dev", PANE, "blocked");
    board.age("item", "updated_at", 60);
    board.ok(&["sync"]);
    assert_eq!(board.show()["item"]["blocked_by"], "agent");
    let error = board.fails(&["item", "check", "S-1"]);
    assert!(error.contains("S-1 is Blocked"), "a human: {error}");

    fs::write(&board.log, "").expect("forget the calls so far");
    let mut check = board.command(&["item", "check", "S-1"]);
    let check = check.env("HERDR_PANE_ID", PANE).output();
    succeeded(check.expect("item check"));
    assert_eq!(board.show()["item"]["status"], "in_progress");
    assert_eq!(board.round()["state"], "passed");
    let calls = fs::read_to_string(&board.log).expect("the log");
    let badge = format!("pane report-metadata {PANE} ");
    let is_current = |call: &str| call.contains(&badge) && call.contains("status=in_progress");
    assert!(
        calls.lines().any(is_current),
        "the badge follows at once: {calls}"
    );
}

#[test]
fn the_brief_and_a_rework_say_how_to_run_them_once() {
    let settings = |mode: &str, language: &str, finalizer: &str| {
        format!(
            "agent_language = \"{language}\"\n{finalizer}{CHECKS}\
             [boards.demo]\nworkspace_mode = \"{mode}\"\n"
        )
    };
    let finalizer = "[finalize]\nagent = \"claude\"\n";
    let check = "--board demo item check S-1\n";
    let merge = "`git merge main`";
    for (language, few_tests) in [
        ("en", "run only the tests"),
        ("zh", "只运行和改动有关的测试"),
    ] {
        let once = match language {
            "en" => "do not merge and check again, even if `main` has new commits",
            _ => "即使 `main` 这期间又有了新提交，也不要再合并、再校验",
        };
        let stops = match language {
            "en" => "It stops at the first check that fails, and the checks after it do not run.",
            _ => "有一条没通过就会停下，后面的不运行。",
        };
        // The merge comes first, then the checks, and then the report.
        let assert_once = |text: &str| {
            assert_eq!(text.matches(merge).count(), 1, "{text}");
            let parts = [merge, check, stops, once, "item move S-1 review"];
            let places =
                parts.map(|part| text.find(part).unwrap_or_else(|| panic!("{part}: {text}")));
            assert!(places.is_sorted(), "{places:?} in {text}");
        };
        let board = Board::with_an_item("");
        // The language comes before every section.
        let configure = |config: String| {
            crate::common::write_config(&board.temp.path().join("config"), &config);
        };
        let brief = || board.ok(&["item", "start", "S-1", "--agent", "claude", "--dry-run"]);
        configure(settings("worktree", language, ""));
        let text = brief();
        assert!(text.contains(check) && text.contains(few_tests), "{text}");
        assert!(text.contains(stops), "{text}");
        assert!(!text.contains(merge), "nobody tests the merge: {text}");
        assert!(!text.contains(once), "{text}");
        assert!(!text.contains("test -f ok"), "{text}");
        for mode in ["shared", "per-item"] {
            configure(settings(mode, language, finalizer));
            let text = brief();
            assert!(!text.contains(check) && !text.contains(few_tests), "{text}");
            assert!(!text.contains(merge) && !text.contains(once), "{text}");
            assert!(text.contains("test -f ok"), "{text}");
        }

        configure(settings("worktree", language, finalizer));
        let text = brief();
        assert_once(&text);
        board.ok(&["item", "start", "S-1", "--agent", "claude"]);
        board.report();
        board.ok(&["item", "rework", "S-1", "no tests"]);
        let agent = board.show()["item"]["agent_name"].clone();
        let told = board.prompts(agent.as_str().expect("an agent")).pop();
        let told = told.expect("a message");
        assert!(told.contains("no tests"), "{told}");
        assert_once(&told);
    }
}

/// The first check fails until `ok` exists; the other two pass.
const FIRST_FAILS: &str = r#"
[dod]
items = [
  { text = "lint clean", check = "echo lint >> ../ran; echo 'the cause' >&2; test -f ok" },
  { text = "tests pass", check = "echo test >> ../ran" },
  { text = "build", check = "echo build >> ../ran" },
  { text = "docs updated" },
]
"#;

/// Four checks; the first fails until `ok` exists.
const FOUR_CHECKS: &str = r#"
[dod]
items = [
  { text = "lint clean", check = "echo lint >> ../ran; echo 'the cause' >&2; test -f ok" },
  { text = "tests pass", check = "echo test >> ../ran" },
  { text = "build", check = "echo build >> ../ran" },
  { text = "docs build", check = "echo docs >> ../ran" },
]
"#;

/// The note of the latest `dod_checked` event of S-1.
fn latest_check_note(board: &Board) -> String {
    let shown = board.show();
    let events = shown["events"].as_array().expect("events");
    events
        .iter()
        .rev()
        .find(|event| event["kind"] == "dod_checked")
        .and_then(|event| event["note"].as_str())
        .expect("the note of the run")
        .to_string()
}

/// Two checks that fail, and a manual entry.
const BOTH_FAIL: &str = r#"
[dod]
enforce = "block"
items = [
  { text = "lint clean", check = "echo lint >> ../ran; echo 'lint failed' >&2; exit 1" },
  { text = "tests pass", check = "echo test >> ../ran; echo 'tests failed' >&2; exit 2" },
  { text = "docs updated" },
]
"#;

#[test]
fn a_failed_check_stops_the_rest_until_all_are_asked_for() {
    let board = Board::new(&format!("{AUTO}{FIRST_FAILS}"));
    let output = board.run(&["item", "check", "S-1"]);
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(
        board.ran(),
        "lint",
        "the checks after the failure did not run"
    );
    assert!(stdout.contains("[1/3] lint clean"), "{stdout}");
    assert!(stdout.contains("✗ failed with exit code 1"), "{stdout}");
    for part in [
        "not run because `lint clean` failed:",
        "  - tests pass",
        "  - build",
        "run `item check S-1 --all` to run all checks",
    ] {
        assert!(stdout.contains(part), "{part} in {stdout}");
    }
    assert!(!stdout.contains("[2/3]"), "{stdout}");
    let last = stdout
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .expect("a summary");
    assert!(
        last.starts_with("S-1: 0/3 DoD checks passed on commit "),
        "{last}"
    );
    assert!(
        stderr.contains("S-1 fails 1 of 3 DoD checks; fix that, commit, and run"),
        "{stderr}"
    );

    let shown = board.show();
    assert_eq!(shown["item"]["status"], "in_progress");
    assert_eq!(shown["check_round"]["state"], "failed");
    assert_eq!(shown["dod"]["entries"][0]["check_passed"], false);
    for entry in [1, 2, 3] {
        assert!(
            shown["dod"]["entries"][entry]["check_passed"].is_null(),
            "{}",
            shown["dod"]
        );
    }
    let text = board.ok(&["item", "show", "S-1"]);
    for part in [
        "[!] lint clean",
        "[ ] tests pass",
        "[ ] build",
        "[ ] docs updated",
    ] {
        assert!(text.contains(part), "{part} in {text}");
    }
    let line = text
        .lines()
        .find(|line| line.contains("tests pass"))
        .expect("the entry");
    assert!(!line.contains('('), "{line}");
}

#[test]
fn the_history_counts_the_checks_that_did_not_run() {
    let board = Board::new(&format!("{AUTO}{FOUR_CHECKS}"));
    let commit = board.commit("work");
    let short = &commit[..7];
    let output = board.run(&["item", "check", "S-1"]);
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert_eq!(board.ran(), "lint", "the rest did not run");
    let last = stdout
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .expect("a summary");
    assert_eq!(
        last,
        format!("S-1: 0/4 DoD checks passed on commit {short}")
    );
    let note = latest_check_note(&board);
    assert_eq!(
        note,
        format!("0/4 DoD checks passed on {short}; failed: lint clean; not run: 3")
    );
    let total = |text: &str| {
        text.split_whitespace()
            .find(|word| word.contains('/'))
            .expect("a total")
            .to_string()
    };
    assert_eq!(
        total(last),
        total(&note),
        "the command line and the history count the same: {last} / {note}"
    );
}

#[test]
fn json_lists_the_checks_that_did_not_run() {
    let board = Board::new(FIRST_FAILS);
    let output = board.run(&["item", "check", "S-1", "--json"]);
    assert!(!output.status.success());
    let result: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    assert_eq!(result["passed"], false);
    let results = result["results"].as_array().expect("results");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["text"], "lint clean");
    assert_eq!(results[0]["passed"], false);
    let not_run = result["not_run"].as_array().expect("not_run");
    assert_eq!(not_run.len(), 2);
    assert_eq!(not_run[0]["text"], "tests pass");
    assert_eq!(not_run[0]["command"], "echo test >> ../ran");
    assert_eq!(not_run[1]["text"], "build");
    assert_eq!(board.ran(), "lint");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("not run because `lint clean` failed:"),
        "{stderr}"
    );
    assert!(
        stderr.contains("run `item check S-1 --all` to run all checks"),
        "{stderr}"
    );
}

#[test]
fn all_runs_every_check_even_after_a_failure_and_a_new_commit_runs_them_again() {
    let board = Board::new(&format!("{AUTO}{FIRST_FAILS}"));
    let output = board.run(&["item", "check", "S-1", "--all"]);
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert_eq!(board.ran(), "lint test build", "every check ran");
    assert!(stdout.contains("[2/3] tests pass"), "{stdout}");
    assert!(stdout.contains("[3/3] build"), "{stdout}");
    assert!(stdout.contains("2/3 DoD checks passed"), "{stdout}");
    assert!(!stdout.contains("not run"), "{stdout}");
    let shown = board.show();
    assert_eq!(shown["dod"]["entries"][0]["check_passed"], false);
    assert_eq!(shown["dod"]["entries"][1]["check_passed"], true);
    assert_eq!(shown["dod"]["entries"][2]["check_passed"], true);
    assert!(shown["dod"]["entries"][3]["check_passed"].is_null());
    let run_commit = shown["check_round"]["commit"].as_str().expect("commit");
    assert_eq!(
        latest_check_note(&board),
        format!(
            "2/3 DoD checks passed on {}; failed: lint clean",
            &run_commit[..7]
        ),
        "a run with --all reads as before"
    );

    // After a fix, the new commit runs all checks again, and once they have passed the
    // report does not run them a second time.
    let commit = board.commit("ok");
    let output = board.run(&["item", "check", "S-1"]);
    let stdout = succeeded(output);
    assert!(
        stdout.contains(&format!("3/3 DoD checks passed on commit {}", &commit[..7])),
        "{stdout}"
    );
    assert_eq!(
        latest_check_note(&board),
        format!("3/3 DoD checks passed on {}", &commit[..7])
    );
    assert_eq!(board.ran(), "lint test build lint test build");
    let written = board.report();
    assert!(written.contains("have already passed"), "{written}");
    let tabs = board.tab_commands();
    assert!(
        tabs.iter().all(|command| !command.contains("item check")),
        "{tabs:?}"
    );
    assert_eq!(board.ran(), "lint test build lint test build");
}

#[test]
fn automatic_review_runs_every_check_and_reports_all_failures() {
    let board = Board::new(&format!("{AUTO}{BOTH_FAIL}"));
    list_agent(&board.log, "dev", PANE, "done");
    let reported = board.report();
    assert!(
        reported.contains("running the DoD checks in tab"),
        "{reported}"
    );
    let transcript = succeeded(board.run_tab());
    assert_eq!(
        board.ran(),
        "lint test",
        "both checks ran, although the first failed"
    );
    assert!(
        transcript.contains("✗ failed with exit code 1"),
        "{transcript}"
    );
    assert!(
        transcript.contains("✗ failed with exit code 2"),
        "{transcript}"
    );
    assert!(transcript.contains("0/2 DoD checks passed"), "{transcript}");
    assert!(!transcript.contains("not run"), "{transcript}");
    let shown = board.show();
    assert_eq!(shown["item"]["status"], "in_progress");
    assert_eq!(shown["rework"]["kind"], "checks");
    let reason = shown["rework"]["reason"].as_str().expect("reason");
    for part in ["lint clean", "tests pass", "lint failed", "tests failed"] {
        assert!(reason.contains(part), "{part} in {reason}");
    }
    let told = board.prompts("dev").pop().expect("the agent is told");
    for part in ["lint clean", "tests pass", "lint failed", "tests failed"] {
        assert!(told.contains(part), "{part} in {told}");
    }
}

#[test]
fn acceptance_runs_every_check_and_gives_all_failures() {
    let board = Board::new(BOTH_FAIL);
    board.report();
    let error = board.fails(&["item", "move", "S-1", "done"]);
    assert_eq!(
        board.ran(),
        "lint test",
        "both checks ran, although the first failed"
    );
    assert!(
        error.contains("S-1 does not meet the Definition of Done:"),
        "{error}"
    );
    for part in ["lint clean", "tests pass", "lint failed", "tests failed"] {
        assert!(error.contains(part), "{part} in {error}");
    }
    let shown = board.show();
    assert_eq!(shown["item"]["status"], "review");
    assert_eq!(shown["dod"]["entries"][0]["check_passed"], false);
    assert_eq!(shown["dod"]["entries"][1]["check_passed"], false);
}
