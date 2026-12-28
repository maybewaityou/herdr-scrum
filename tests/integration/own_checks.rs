//! A Developer Agent runs the Definition of Done checks itself, once, before it reports.
//! What has passed then does not run again.

use std::fs;
use std::io::Read;
use std::process::{Child, Output, Stdio};

use crate::auto_review::{AUTO, Board, CHECKS, PANE, succeeded};
use crate::common::list_agent;

const REFUSED: &str = "only In Progress and Review items can be checked";

/// One check that goes on while `hold` exists.
const SLOW: &str = r#"
[dod]
items = [{ text = "tests pass", check = """
echo begin >> ../ran; while test -f ../hold; do sleep 0.02; done; echo end >> ../ran""" }]
"#;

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
        let board = Board::new(&format!("{AUTO}{SLOW}"));
        fs::write(board.temp.path().join("hold"), "").expect("hold the check");
        let mut run = board.command(&["item", "check", "S-1"]);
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

    let mut check = board.command(&["item", "check", "S-1"]);
    let check = check.env("HERDR_PANE_ID", PANE).output();
    succeeded(check.expect("item check"));
    assert_eq!(board.show()["item"]["status"], "in_progress");
    assert_eq!(board.round()["state"], "passed");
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
        let board = Board::with_an_item("");
        // The language comes before every section.
        let configure = |config: String| {
            crate::common::write_config(&board.temp.path().join("config"), &config);
        };
        let brief = || board.ok(&["item", "start", "S-1", "--agent", "claude", "--dry-run"]);
        configure(settings("worktree", language, ""));
        let text = brief();
        assert!(text.contains(check) && text.contains(few_tests), "{text}");
        assert!(!text.contains(merge), "nobody tests the merge: {text}");
        for mode in ["shared", "per-item"] {
            configure(settings(mode, language, finalizer));
            let text = brief();
            assert!(!text.contains(check) && !text.contains(few_tests), "{text}");
        }

        configure(settings("worktree", language, finalizer));
        let text = brief();
        assert!(text.contains(check) && text.contains(merge), "{text}");
        board.ok(&["item", "start", "S-1", "--agent", "claude"]);
        board.report();
        board.ok(&["item", "rework", "S-1", "no tests"]);
        let agent = board.show()["item"]["agent_name"].clone();
        let told = board.prompts(agent.as_str().expect("an agent")).pop();
        let told = told.expect("a message");
        assert!(told.contains("no tests"), "{told}");
        assert!(told.contains(check) && told.contains(merge), "{told}");
    }
}
