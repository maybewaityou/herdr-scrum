//! `item review test`: a Reviewer that ends its turn until its tests are through has not stopped,
//! and Automatic Review goes on. `finalizer_tests.rs` has the same for a Finalizer, and what the
//! two commands have in common.

use std::fs;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

use crate::auto_review::{AUTO, Board, PANE, slow, succeeded};
use crate::common::{list_agents, output_within_at_most, wait_until, write_config};
use crate::notifications::everybody_syncs;

/// S-1 in Automatic Review. Its Reviewer had its brief a while ago.
struct Reviewing {
    board: Board,
    name: String,
    pane: String,
}

impl Reviewing {
    fn new(config: &str) -> Self {
        let board = Board::new(&format!("{AUTO}{config}"));
        list_agents(&board.log, &[("dev", PANE, "done")]);
        board.report();
        succeeded(board.run_tab());
        assert_eq!(board.step(), "reviewing");
        for (table, column) in [
            ("item_review", "requested_at"),
            ("auto_review", "opened_at"),
            ("item_check", "finished_at"),
        ] {
            board.age(table, column, 60);
        }
        let review = board.review();
        let [name, pane] = ["reviewer_agent", "reviewer_pane"]
            .map(|it| review[it].as_str().expect("text").to_string());
        Self { board, name, pane }
    }

    fn token(&self) -> String {
        let brief = self.board.prompts(&self.name).pop().expect("a brief");
        let (_, token) = brief.rsplit_once(" --token ").expect("token");
        token.split_whitespace().next().expect("token").to_string()
    }

    /// What the Reviewer runs as a test, in the checkout.
    fn test(&self, command: &[&str]) -> Command {
        self.run_test("review", &self.token(), command)
    }

    fn run_test(&self, round: &str, token: &str, command: &[&str]) -> Command {
        let test = ["item", round, "test", "S-1", "--token", token, "--"];
        let mut test = self.board.command(&[&test[..], command].concat());
        test.env("HERDR_PANE_ID", &self.pane);
        test
    }

    /// The Reviewer has started a test that goes on until [`Self::let_it_end`].
    fn slow_test(&self) -> Child {
        self.hold();
        let mut test = self.test(&["sh", "-c", &slow()]);
        let test = test.stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        let test = test.expect("start the test");
        self.board.wait_until_ran("begin");
        test
    }

    fn hold(&self) {
        fs::write(self.board.temp.path().join("hold"), "").expect("hold the test");
    }

    fn let_it_end(&self) {
        fs::remove_file(self.board.temp.path().join("hold")).expect("let it end");
    }

    fn herdr_says(&self, status: &str) {
        let agents = [("dev", PANE, "done"), (&self.name, &self.pane, status)];
        let agents = if status == "gone" {
            &agents[..1]
        } else {
            &agents
        };
        list_agents(&self.board.log, agents);
    }

    /// Everybody sees that the Reviewer is like this. What they do then is over.
    fn reviewer_is(&self, status: &str) {
        self.herdr_says(status);
        everybody_syncs(&self.board);
    }

    /// The tests have ended so long ago that the Reviewer would have gone on by now.
    fn let_grace_pass(&self) {
        self.board.age("finalizer_test", "ended_at", 60);
    }

    /// How many items wait for the human.
    fn your_turn(&self) -> i64 {
        let boards = self.board.ok(&["boards", "--json"]);
        let boards: Value = serde_json::from_str(&boards).expect("valid json");
        boards[0]["your_turn"].as_i64().expect("your_turn")
    }

    #[track_caller]
    fn assert_goes_on(&self) {
        assert_eq!(self.board.step(), "reviewing");
        assert_eq!(self.board.review()["state"], "pending");
        assert_eq!(self.board.events("auto_review_stopped"), 0);
        assert_eq!(self.your_turn(), 0);
        assert_eq!(self.board.notifications(), "");
    }

    /// The human has to go on, and was told so once.
    #[track_caller]
    fn assert_stopped(&self) {
        assert_eq!(self.board.step(), "stopped");
        assert_eq!(self.board.events("auto_review_stopped"), 1);
        assert_eq!(self.your_turn(), 1);
        let told = self.board.notifications();
        let why = format!("S-1 needs you: {} ended without a verdict", self.name);
        assert_eq!(told.matches(&why).count(), 1, "{told}");
        assert_eq!(told.lines().count(), 1, "{told}");
    }

    fn hook(&self) -> Command {
        let event = json!({
            "event": "pane_agent_status_changed",
            "data": { "pane_id": self.pane, "agent_status": "done" },
        });
        let mut hook = self.board.command(&["agent-event"]);
        hook.env("HERDR_PLUGIN_EVENT_JSON", event.to_string());
        hook
    }
}

#[test]
fn a_reviewer_that_waits_for_its_test_has_not_stopped() {
    for rest in ["done", "idle"] {
        let reviewing = Reviewing::new("");
        let mut test = reviewing.slow_test();
        reviewing.reviewer_is(rest);
        reviewing.assert_goes_on();

        // It has yet to notice that the test is through.
        reviewing.let_it_end();
        assert!(test.wait().expect("wait").success());
        reviewing.reviewer_is(rest);
        reviewing.assert_goes_on();

        reviewing.reviewer_is("working");
        reviewing.let_grace_pass();
        reviewing.reviewer_is("working");
        reviewing.assert_goes_on();
        let verdict = reviewing.board.verdict("approved", "tests pass").output();
        succeeded(verdict.expect("finish"));
        reviewing.reviewer_is(rest);
        assert_eq!(reviewing.board.step(), "approved");
        assert_eq!(reviewing.board.events("auto_review_stopped"), 0);
    }
}

#[test]
fn a_reviewer_without_a_verdict_after_its_test_has_stopped() {
    let reviewing = Reviewing::new("");
    let mut test = reviewing.slow_test();
    reviewing.reviewer_is("idle");
    reviewing.let_it_end();
    test.wait().expect("wait");
    reviewing.reviewer_is("idle");
    reviewing.assert_goes_on();
    reviewing.let_grace_pass();
    reviewing.reviewer_is("idle");
    reviewing.assert_stopped();
}

/// The database still says that the test goes on, as after a restart of the computer.
#[test]
fn a_reviewer_does_not_wait_for_a_test_that_was_killed() {
    let reviewing = Reviewing::new("");
    let mut test = reviewing.slow_test();
    reviewing.reviewer_is("idle");
    test.kill().expect("kill");
    test.wait().expect("wait");
    // It may start over.
    reviewing.reviewer_is("idle");
    reviewing.assert_goes_on();
    reviewing.let_grace_pass();
    reviewing.reviewer_is("idle");
    reviewing.assert_stopped();
    reviewing.let_it_end();
}

#[test]
fn a_reviewer_that_exits_or_asks_during_its_test_needs_the_human_at_once() {
    for status in ["gone", "blocked"] {
        let reviewing = Reviewing::new("");
        let mut test = reviewing.slow_test();
        reviewing.reviewer_is("idle");
        reviewing.assert_goes_on();
        reviewing.reviewer_is(status);
        assert_eq!(reviewing.your_turn(), 1, "{status}");
        assert_ne!(reviewing.board.notifications(), "", "{status}");
        let review = reviewing.board.review();
        if status == "gone" {
            assert_eq!(review["state"], "cancelled");
            assert_eq!(reviewing.board.step(), "stopped");
        } else {
            assert_eq!(review["state"], "pending");
            let shown = reviewing.board.show();
            assert_eq!(shown["item"]["status"], "blocked");
            assert_eq!(shown["item"]["waiting"]["role"], "reviewer");
        }
        reviewing.let_it_end();
        test.wait().expect("wait");
    }
}

#[test]
fn a_test_that_does_not_end_does_not_keep_the_review_waiting_forever() {
    let reviewing = Reviewing::new("");
    let mut test = reviewing.slow_test();
    reviewing.reviewer_is("idle");
    reviewing.assert_goes_on();
    let board = &reviewing.board;
    board.age("finalizer_test", "started_at", 60 * 60);
    reviewing.reviewer_is("idle");
    reviewing.assert_stopped();
    reviewing.let_it_end();
    test.wait().expect("wait");
}

/// `item check` is a test as well, whoever has started it.
#[test]
fn a_reviewer_that_waits_for_the_checks_of_its_item_has_not_stopped() {
    let slow = slow();
    let dod = format!("[dod]\nitems = [{{ text = \"tests pass\", check = \"{slow}\" }}]\n");
    let reviewing = Reviewing::new(&dod);
    let board = &reviewing.board;
    fs::remove_file(board.temp.path().join("ran")).expect("the checks of the report");
    // On more than a commit, the check runs again.
    fs::write(board.project.join("more"), "").expect("write");
    reviewing.hold();
    let mut check = board.command(&["item", "check", "S-1"]);
    let check = check.stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    let mut check = check.expect("item check");
    board.wait_until_ran("begin");
    reviewing.reviewer_is("idle");
    reviewing.assert_goes_on();
    reviewing.let_it_end();
    assert!(check.wait().expect("wait").success());
    reviewing.reviewer_is("idle");
    reviewing.assert_goes_on();
    board.age("item_check", "finished_at", 60);
    reviewing.reviewer_is("idle");
    reviewing.assert_stopped();
}

/// Herdr says that the Reviewer has stopped, and nothing when its test is through. The hook
/// ends at once; the process that ends the test has Automatic Review look again after the grace.
#[test]
fn the_event_hook_leaves_the_wait_for_the_test_to_its_end() {
    let reviewing = Reviewing::new("");
    reviewing.hold();
    let mut command = reviewing.test(&["sh", "-c", &slow()]);
    command.env("HERDR_SCRUM_TEST_CHECKS_GRACE_MS", "1500");
    let mut test = command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the test");
    reviewing.board.wait_until_ran("begin");
    reviewing.herdr_says("done");
    let mut hook = reviewing.hook();
    hook.stdout(Stdio::piped());
    let output =
        output_within_at_most(hook, Duration::from_secs(5), "the hook while the test runs");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    reviewing.assert_goes_on();
    reviewing.let_it_end();
    test.wait().expect("wait");
    wait_until("Automatic Review follows after the test", || {
        reviewing.board.step() == "stopped"
    });
    let why = format!("S-1 needs you: {} ended without a verdict", reviewing.name);
    wait_until("the human is told", || {
        reviewing.board.notifications().contains(&why)
    });
    reviewing.assert_stopped();
}

/// It does so for a review that a human has asked for as well.
#[test]
fn only_the_reviewer_at_work_can_run_a_test() {
    let reviewing = Reviewing::new("");
    let board = &reviewing.board;
    board.ok(&["item", "review", "cancel", "S-1"]);
    board.ok(&["item", "review", "start", "S-1"]);
    let review = board.review();
    let name = review["reviewer_agent"].as_str().expect("a name");
    let reviewing = Reviewing {
        name: name.to_string(),
        ..reviewing
    };
    let mut test = reviewing.test(&["sh", "-c", "echo out; echo why >&2; exit 3"]);
    let output = test.output().expect("run a test");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "out\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "why\n");
    assert_eq!(output.status.code(), Some(3));

    let refused = |mut test: Command, why: &str| {
        let output = test.output().expect("run a test");
        assert!(!output.status.success(), "{output:?}");
        let error = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(error.contains(why), "{error}");
        assert_eq!(reviewing.board.ran(), "");
    };
    let token = reviewing.token();
    let slow = slow();
    let command = ["sh", "-c", &slow];
    refused(reviewing.run_test("review", "another", &command), "token");
    let merge = reviewing.run_test("finalize", &token, &command);
    refused(merge, "no pending finalize");
    let test = reviewing.test(&command);
    reviewing.board.ok(&["item", "review", "cancel", "S-1"]);
    refused(test, "no pending review");
}

#[test]
fn the_brief_says_how_to_run_tests() {
    for (language, before, after) in [
        (
            "en",
            "Run each test or build command like this",
            "ends the automatic review",
        ),
        ("zh", "每条测试或构建命令都这样运行", "停止自动审核"),
    ] {
        let board = Board::new("");
        let config = format!("agent_language = \"{language}\"\n");
        write_config(&board.temp.path().join("config"), &config);
        board.report();
        let brief = board.ok(&["item", "review", "start", "S-1", "--dry-run"]);
        let command = "--board demo item review test S-1 --token ";
        let (rule, rest) = brief.split_once(command).expect("the command");
        assert!(rule.contains(before), "{brief}");
        assert!(rest.contains(" -- <") && rest.contains(after), "{brief}");
        assert!(!brief.contains("item finalize test"), "{brief}");
    }
}

/// A reviewer's test counts as long as `[agent_tests] max_mins` says, shorter or longer than an
/// hour.
#[test]
fn the_board_waits_for_a_reviewer_test_as_long_as_the_setting_says() {
    for (max_mins, until_running, until_stopped) in [(120, 90, 120), (5, 4, 5)] {
        let reviewing = Reviewing::new(&format!("[agent_tests]\nmax_mins = {max_mins}\n"));
        let mut test = reviewing.slow_test();
        reviewing.reviewer_is("idle");
        reviewing.assert_goes_on();
        reviewing
            .board
            .age("finalizer_test", "started_at", until_running * 60);
        reviewing.reviewer_is("idle");
        reviewing.assert_goes_on();
        reviewing.board.age(
            "finalizer_test",
            "started_at",
            (until_stopped - until_running) * 60,
        );
        reviewing.reviewer_is("idle");
        reviewing.assert_stopped();
        reviewing.let_it_end();
        test.wait().expect("wait");
    }
}
