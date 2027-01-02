//! `item finalize test`: a Finalizer that ends its turn until its tests are through has not
//! stopped, and its merge keeps its place in the Merge Queue.

use std::fs;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

use crate::auto_review::{Board, slow, succeeded};
use crate::common::{
    for_at_most, is_running, output_within_at_most, start, wait_until, write_config,
};
use crate::merge_queue::Queue;

/// Two accepted items. The Finalizer of S-1 had its brief a while ago, and S-2 waits.
struct Merging {
    queue: Queue,
}

impl Merging {
    fn new(config: &str) -> Self {
        let queue = Queue::accepted(2, config);
        queue.board.age("item_finalize", "requested_at", 60);
        queue.board.age("item_finalize", "briefed_at", 60);
        Self { queue }
    }

    /// What the Finalizer of S-1 runs as a test, in its checkout.
    fn test(&self, command: &[&str]) -> Command {
        let token = self.queue.token("finalize-demo-s-1");
        self.test_with(&token, command)
    }

    fn test_with(&self, token: &str, command: &[&str]) -> Command {
        let test = ["item", "finalize", "test", "S-1", "--token", token, "--"];
        let mut test = self.queue.board.command(&[&test[..], command].concat());
        test.current_dir(self.queue.checkout(1))
            .env("HERDR_PANE_ID", self.pane());
        test
    }

    fn pane(&self) -> String {
        let pane = self.queue.round(1)["pane_id"].clone();
        pane.as_str().expect("a pane").to_string()
    }

    /// The Finalizer has started a test that goes on until [`Self::let_it_end`].
    fn slow_test(&self) -> Child {
        self.hold();
        let slow = slow();
        let mut test = self.test(&["sh", "-c", &slow]);
        let test = test.stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        let test = test.expect("start the test");
        self.queue.board.wait_until_ran("begin");
        test
    }

    fn hold(&self) {
        fs::write(self.queue.board.temp.path().join("hold"), "").expect("hold the test");
    }

    fn let_it_end(&self) {
        fs::remove_file(self.queue.board.temp.path().join("hold")).expect("let it end");
    }

    /// Everybody sees that the Finalizer of S-1 is like this. What they do then is over.
    fn finalizer_is(&self, status: &str) {
        self.queue.agents(&[(1, status)]);
        self.queue.everybody_syncs();
    }

    /// The tests have ended so long ago that the Finalizer would have gone on by now.
    fn let_grace_pass(&self) {
        self.queue.board.age("finalizer_test", "ended_at", 60);
    }

    #[track_caller]
    fn assert_keeps_its_place(&self) {
        assert_eq!(self.queue.states(), ["pending", "queued"]);
        assert_eq!(self.queue.turns(), [""; 0]);
        assert_eq!(self.queue.round(1)["stopped_at"], Value::Null);
        assert_eq!(self.queue.events(1, "finalize_stopped"), [""; 0]);
        assert_eq!(self.your_turn(), 0);
        assert_eq!(self.queue.board.notifications(), "");
    }

    /// The human has to go on with S-1, was told so once, and it is the turn of S-2.
    #[track_caller]
    fn assert_waits_for_the_human(&self) {
        assert_eq!(self.queue.turns(), ["S-2"]);
        assert_eq!(self.queue.states()[0], "pending");
        assert!(self.queue.round(1)["stopped_at"].is_string());
        assert_eq!(self.your_turn(), 1);
        let told = self.queue.board.notifications();
        let stopped = "S-1 needs you: finalize-demo-s-1 stopped without a result";
        assert_eq!(told.matches(stopped).count(), 1, "{told}");
        assert_eq!(told.lines().count(), 1, "{told}");
    }

    /// How many items wait for the human.
    fn your_turn(&self) -> i64 {
        let boards = self.queue.board.ok(&["boards", "--json"]);
        let boards: Value = serde_json::from_str(&boards).expect("valid json");
        boards[0]["your_turn"].as_i64().expect("your_turn")
    }

    fn hook(&self) -> Command {
        let event = json!({
            "event": "pane_agent_status_changed",
            "data": { "pane_id": self.pane(), "agent_status": "done" },
        });
        let mut hook = self.queue.board.command(&["agent-event"]);
        hook.env("HERDR_PLUGIN_EVENT_JSON", event.to_string());
        hook
    }
}

#[test]
fn a_finalizer_that_waits_for_its_test_keeps_its_place() {
    for rest in ["done", "idle"] {
        let merging = Merging::new("");
        let mut test = merging.slow_test();
        merging.finalizer_is(rest);
        merging.assert_keeps_its_place();

        // It has yet to notice that the test is through.
        merging.let_it_end();
        assert!(test.wait().expect("wait").success());
        merging.finalizer_is(rest);
        merging.assert_keeps_its_place();

        merging.finalizer_is("working");
        merging.let_grace_pass();
        merging.finalizer_is("working");
        merging.assert_keeps_its_place();
        let finished = merging.queue.finish(1);
        assert!(
            finished.contains("S-2: its turn to be merged"),
            "{finished}"
        );
        assert_eq!(merging.queue.events(1, "finalize_stopped"), [""; 0]);
    }
}

#[test]
fn a_finalizer_without_a_result_after_its_test_gives_up_its_place() {
    let merging = Merging::new("");
    let mut test = merging.slow_test();
    merging.finalizer_is("idle");
    merging.let_it_end();
    test.wait().expect("wait");
    merging.finalizer_is("idle");
    merging.assert_keeps_its_place();
    merging.let_grace_pass();
    merging.finalizer_is("idle");
    merging.assert_waits_for_the_human();
}

/// The database still says that the test goes on, as after a restart of the computer.
#[test]
fn a_finalizer_does_not_wait_for_a_test_that_was_killed() {
    let merging = Merging::new("");
    let mut test = merging.slow_test();
    merging.finalizer_is("idle");
    test.kill().expect("kill");
    test.wait().expect("wait");
    // It may start over.
    merging.finalizer_is("idle");
    merging.assert_keeps_its_place();
    merging.let_grace_pass();
    merging.finalizer_is("idle");
    merging.assert_waits_for_the_human();
    merging.let_it_end();
}

#[test]
fn a_finalizer_that_exits_or_asks_during_its_test_gives_up_its_place_at_once() {
    for status in ["gone", "blocked"] {
        let merging = Merging::new("");
        let mut test = merging.slow_test();
        merging.finalizer_is("idle");
        merging.assert_keeps_its_place();
        match status {
            "gone" => {
                merging.queue.agents(&[]);
                merging.queue.everybody_syncs();
                assert_eq!(merging.queue.states()[0], "cancelled");
            }
            status => {
                merging.finalizer_is(status);
                assert_eq!(merging.queue.states()[0], "pending");
            }
        }
        assert_eq!(merging.queue.turns(), ["S-2"], "{status}");
        assert_eq!(merging.your_turn(), 1, "{status}");
        merging.let_it_end();
        test.wait().expect("wait");
    }
}

#[test]
fn what_a_test_leaves_running_does_not_count() {
    let merging = Merging::new("");
    let server = format!(
        "{} & echo $! > ../server",
        for_at_most(600, merging.queue.board.temp.path())
    );
    let mut test = merging.test(&["sh", "-c", &server]);
    let status = test.stdout(Stdio::null()).stderr(Stdio::null()).status();
    assert!(status.expect("run the test").success());
    let pid = merging.queue.board.temp.path().join("server");
    assert!(is_running(&pid), "the server");
    merging.let_grace_pass();
    merging.finalizer_is("idle");
    merging.assert_waits_for_the_human();
    let pid = fs::read_to_string(pid).expect("a pid");
    let killed = start("kill").arg(pid.trim()).status();
    assert!(killed.expect("kill").success());
}

#[test]
fn a_test_that_does_not_end_does_not_keep_the_others_waiting_forever() {
    let merging = Merging::new("");
    let mut test = merging.slow_test();
    merging.finalizer_is("idle");
    merging.assert_keeps_its_place();
    merging
        .queue
        .board
        .age("finalizer_test", "started_at", 60 * 60);
    merging.finalizer_is("idle");
    merging.assert_waits_for_the_human();

    // Its end alone is no sign that anybody goes on.
    merging.let_it_end();
    test.wait().expect("wait");
    merging.finalizer_is("idle");
    merging.assert_waits_for_the_human();
}

#[test]
fn a_finalizer_waits_until_the_last_of_its_tests_is_through() {
    let merging = Merging::new("");
    let mut slow = merging.slow_test();
    succeeded(merging.test(&["true"]).output().expect("run a test"));
    merging.let_grace_pass();
    merging.finalizer_is("idle");
    merging.assert_keeps_its_place();
    merging.let_it_end();
    slow.wait().expect("wait");
    merging.finalizer_is("idle");
    merging.assert_keeps_its_place();
    merging.let_grace_pass();
    merging.finalizer_is("idle");
    merging.assert_waits_for_the_human();
}

/// It has got its answer, and its turn was over again before anybody saw it at work.
#[test]
fn a_finalizer_that_starts_a_test_after_it_had_stopped_goes_on() {
    let merging = Merging::new("");
    merging.finalizer_is("idle");
    merging.assert_waits_for_the_human();
    let mut test = merging.slow_test();
    merging.finalizer_is("idle");
    assert_eq!(merging.queue.round(1)["stopped_at"], Value::Null);
    assert_eq!(merging.your_turn(), 0);
    merging.let_it_end();
    test.wait().expect("wait");
}

/// Herdr says that the Finalizer has stopped, and nothing when its test is through. The hook
/// ends at once; the process that ends the test has the board look again after the grace.
#[test]
fn the_event_hook_leaves_the_wait_for_the_test_to_its_end() {
    let merging = Merging::new("");
    merging.queue.agents(&[(1, "done")]);
    merging.hold();
    let mut command = merging.test(&["sh", "-c", &slow()]);
    command.env("HERDR_SCRUM_TEST_CHECKS_GRACE_MS", "1500");
    let mut test = command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the test");
    merging.queue.board.wait_until_ran("begin");
    let mut hook = merging.hook();
    hook.stdout(Stdio::piped());
    let output =
        output_within_at_most(hook, Duration::from_secs(5), "the hook while the test runs");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    merging.assert_keeps_its_place();
    merging.let_it_end();
    test.wait().expect("wait");
    wait_until("the merge queue follows after the test", || {
        merging.queue.round(1)["stopped_at"].is_string()
            && merging
                .queue
                .board
                .notifications()
                .contains("S-1 needs you: finalize-demo-s-1 stopped without a result")
    });
    merging.assert_waits_for_the_human();
}

/// `item check` is a test as well, whoever has started it.
#[test]
fn a_finalizer_that_waits_for_the_checks_of_its_item_keeps_its_place() {
    let dod = format!(
        "[dod]\nitems = [{{ text = \"tests pass\", check = \"{}\" }}]\n",
        slow()
    );
    let merging = Merging::new(&dod);
    let board = &merging.queue.board;
    fs::remove_file(board.temp.path().join("ran")).expect("the checks of the acceptance");
    merging.queue.commit(1, "merged");
    merging.hold();
    let mut check = board.command(&["item", "check", "S-1"]);
    let check = check.stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    let mut check = check.expect("item check");
    board.wait_until_ran("begin");
    merging.finalizer_is("idle");
    merging.assert_keeps_its_place();
    merging.let_it_end();
    assert!(check.wait().expect("wait").success());
    merging.finalizer_is("idle");
    merging.assert_keeps_its_place();
    board.age("item_check", "finished_at", 60);
    merging.finalizer_is("idle");
    merging.assert_waits_for_the_human();
}

#[test]
fn a_test_ends_like_its_command() {
    let merging = Merging::new("");
    let run = |command: &[&str]| merging.test(command).output().expect("run a test");
    let output = run(&["sh", "-c", "pwd; echo why >&2; exit 3"]);
    let checkout = merging.queue.checkout(1).canonicalize().expect("checkout");
    let here = String::from_utf8_lossy(&output.stdout).into_owned();
    assert_eq!(here.trim(), checkout.to_string_lossy());
    assert_eq!(String::from_utf8_lossy(&output.stderr), "why\n");
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(run(&["sh", "-c", "kill $$"]).status.code(), Some(128 + 15));
    // As an agent finds them in the instructions of a project.
    let output = run(&["THREADS=6", "nice", "-n", "1", "sh", "-c", "echo $THREADS"]);
    assert_eq!(succeeded(output), "6\n");
    let output = run(&["no-such-command"]);
    assert_eq!(output.status.code(), Some(127));
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("no-such-command"), "{said}");
}

#[test]
fn only_the_finalizer_at_work_can_run_a_test() {
    let merging = Merging::new("");
    let refused = |mut test: Command, why: &str| {
        let output = test.output().expect("run a test");
        assert!(!output.status.success(), "{output:?}");
        let error = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(error.contains(why), "{error}");
        assert_eq!(merging.queue.board.ran(), "");
    };
    let slow = slow();
    let command = ["sh", "-c", &slow];
    refused(merging.test_with("another", &command), "token");
    let test = merging.test(&command);
    merging
        .queue
        .board
        .ok(&["item", "finalize", "cancel", "S-1"]);
    refused(test, "no pending finalize");
}

#[test]
fn the_brief_says_how_to_run_tests() {
    for (language, before, after) in [
        (
            "en",
            "Run each test or build command like this",
            "wait for it",
        ),
        ("zh", "每条测试或构建命令都这样运行", "看板知道你在等它"),
    ] {
        let board = Board::new("");
        let config = format!("agent_language = \"{language}\"\n[finalize]\nagent = \"claude\"\n");
        write_config(&board.temp.path().join("config"), &config);
        board.report();
        let brief = board.ok(&["item", "finalize", "start", "S-1", "--dry-run"]);
        let command = "--board demo item finalize test S-1 --token ";
        let (rule, rest) = brief.split_once(command).expect("the command");
        assert!(rule.contains(before), "{brief}");
        assert!(rest.contains(" -- <") && rest.contains(after), "{brief}");
    }
}

/// A finalizer's test counts as long as `[agent_tests] max_mins` says, shorter or longer than an
/// hour.
#[test]
fn the_board_waits_for_a_finalizer_test_as_long_as_the_setting_says() {
    for (max_mins, until_running, until_stopped) in [(120, 90, 120), (5, 4, 5)] {
        let merging = Merging::new(&format!("[agent_tests]\nmax_mins = {max_mins}\n"));
        let mut test = merging.slow_test();
        merging.finalizer_is("idle");
        merging.assert_keeps_its_place();
        merging
            .queue
            .board
            .age("finalizer_test", "started_at", until_running * 60);
        merging.finalizer_is("idle");
        merging.assert_keeps_its_place();
        merging.queue.board.age(
            "finalizer_test",
            "started_at",
            (until_stopped - until_running) * 60,
        );
        merging.finalizer_is("idle");
        merging.assert_waits_for_the_human();
        merging.let_it_end();
        test.wait().expect("wait");
    }
}
