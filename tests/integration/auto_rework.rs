//! Automatic Review after the checks: the Reviewer, and Rework without a human.

use std::fs;
use std::os::unix::net::UnixListener;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rusqlite::Connection;

use crate::auto_review::{AUTO, Board, CHECKS, PANE, succeeded};
use crate::common::{PATIENCE, git, list_agent, list_agents};

const REVIEWER: &str = "review-demo-s-1";
/// The Reviewer that comes while `REVIEWER` is still there.
const SECOND_REVIEWER: &str = "review-demo-s-1-2";

/// `CHECKS`, whose failures return the item at once.
fn blocking_checks() -> String {
    CHECKS.replace("[dod]", "[dod]\nenforce = \"block\"")
}

/// A board on which S-1 has a Reviewer at work.
pub fn under_review(config: &str) -> Board {
    let board = Board::new(config);
    list_agent(&board.log, "dev", PANE, "done");
    board.commit("work");
    board.report();
    succeeded(board.run_tab());
    assert_eq!(board.step(), "reviewing");
    board
}

/// The same, but the Reviewer has stopped without a verdict, and Automatic Review
/// with it. The Developer Agent `dev` is still there.
pub fn without_verdict(config: &str) -> Board {
    let board = under_review(config);
    let pane = board.review()["reviewer_pane"].clone();
    let pane = pane.as_str().expect("a pane");
    list_agents(
        &board.log,
        &[("dev", PANE, "done"), (REVIEWER, pane, "idle")],
    );
    board.age("item_review", "requested_at", 60);
    board.age("auto_review", "opened_at", 60);
    // It could be about to go on after them.
    board.age("item_check", "finished_at", 60);
    board.ok(&["sync"]);
    assert_eq!(board.step(), "stopped");
    assert_eq!(board.review()["state"], "pending");
    assert_eq!(board.events("auto_review_stopped"), 1);
    board
}

/// What `command` prints in the Herdr session that listens on `socket`.
pub fn in_session(mut command: Command, socket: &str) -> String {
    command.env("HERDR_SOCKET_PATH", socket);
    succeeded(command.output().expect("run herdr-scrum"))
}

fn status(board: &Board) -> String {
    let shown = board.show();
    shown["item"]["status"]
        .as_str()
        .expect("status")
        .to_string()
}

#[test]
fn a_reviewer_follows_the_checks_and_its_approval_waits_for_the_human() {
    let board = Board::new(&format!("{AUTO}{CHECKS}"));
    list_agent(&board.log, "dev", PANE, "done");
    let commit = board.commit("ok");
    board.report();
    assert_eq!(board.step(), "checking");

    let transcript = succeeded(board.run_tab());
    assert!(transcript.contains("2/2 DoD checks passed"), "{transcript}");
    assert!(
        transcript.contains(&format!("{REVIEWER} reviews S-1")),
        "{transcript}"
    );
    assert_eq!(board.step(), "reviewing");
    assert_eq!(board.tab_commands().len(), 1, "one tab does both");
    let brief = board.prompts(REVIEWER).pop().expect("a brief");
    for part in [
        format!("What the checks found on commit {}:", &commit[..7]),
        "- lint clean: passed (`echo lint >> ../ran`)".to_string(),
        "Automatic Review returns the item for Rework".to_string(),
    ] {
        assert!(brief.contains(&part), "{part} in {brief}");
    }
    assert!(!brief.contains("Not every check passed"), "{brief}");

    let output = succeeded(board.verdict("approved", "fine").output().expect("finish"));
    assert!(output.contains("item stays in Review"), "{output}");
    assert_eq!(
        (status(&board), board.step()),
        ("review".into(), "approved".into())
    );
    board.ok(&["sync"]);
    assert_eq!(status(&board), "review", "a human accepts it");
    assert_eq!(board.prompts("dev").len(), 0);
}

#[test]
fn without_checks_the_reviewer_comes_at_once() {
    let board = Board::new(AUTO);
    let output = board.report();
    assert!(
        output.contains("S-1: starting a Reviewer from tab w9:t1"),
        "{output}"
    );
    assert!(board.round().is_null());
    let command = board.tab_commands().pop().expect("a command");
    assert!(
        command.contains(" item review continue S-1 --id "),
        "{command}"
    );

    succeeded(board.run_tab());
    assert_eq!(board.step(), "reviewing");
    let brief = board.prompts(REVIEWER).pop().expect("a brief");
    assert!(!brief.contains("What the checks found"), "{brief}");

    // The tab has done its work. That of the Reviewer has not.
    board.ok(&["sync"]);
    assert_eq!(board.closed(), "w9:t1\n");
}

#[test]
fn under_warn_the_reviewer_judges_a_failed_check() {
    let board = Board::new(&format!("{AUTO}{CHECKS}"));
    board.report();
    succeeded(board.run_tab());
    assert_eq!(
        (status(&board), board.step()),
        ("review".into(), "reviewing".into())
    );
    let brief = board.prompts(REVIEWER).pop().expect("a brief");
    for part in [
        "test -f ok` failed with exit code 1\n    the cause\n",
        "Not every check passed",
    ] {
        assert!(brief.contains(part), "{part} in {brief}");
    }
    assert_eq!(board.events("auto_rework_requested"), 0);
    assert_eq!(board.notifications(), "", "nobody has to do anything");
}

#[test]
fn under_block_a_failed_check_returns_the_item_twice_in_a_row() {
    let board = Board::new(&format!("{AUTO}{}", blocking_checks()));
    list_agent(&board.log, "dev", PANE, "done");
    for round in 1..=2 {
        board.commit(&format!("attempt {round}"));
        board.report();
        let transcript = succeeded(board.run_tab());
        assert!(
            transcript.contains("S-1 is In Progress again, with dev"),
            "{transcript}"
        );
        assert_eq!(status(&board), "in_progress");
        assert_eq!(board.events("auto_rework_requested"), round);
        let shown = board.show();
        assert_eq!(shown["rework"]["kind"], "checks", "{shown}");
        assert_eq!(shown["rework"]["by"], "checks");
        assert_eq!(shown["rework"]["count"], round);
        assert!(
            shown["rework"]["reason"].as_str().is_some_and(
                |reason| reason.starts_with("Checks of the Definition of Done failed:")
            ),
            "{shown}"
        );
        let text = board.ok(&["item", "show", "S-1"]);
        let time = if round == 1 { "1st" } else { "2nd" };
        let end = format!(" · {time} time");
        assert!(
            text.lines().any(|line| {
                line.starts_with("  rework:      checks · automatic checks · ")
                    && line.ends_with(&end)
            }),
            "{text}"
        );
        assert!(
            text.contains("\n    Checks of the Definition of Done failed:\n"),
            "{text}"
        );
    }
    let told = board.prompts("dev");
    assert_eq!(told.len(), 2);
    for part in [
        "Checks of the Definition of Done failed:\n- tests pass: `",
        "    the cause\n",
    ] {
        assert!(told[1].contains(part), "{part} in {}", told[1]);
    }
    assert_eq!(board.notifications(), "");

    board.commit("attempt 3");
    board.report();
    let transcript = succeeded(board.run_tab());
    let why = "S-1 needs you: no automatic Rework left; DoD checks failed: tests pass";
    assert!(transcript.contains(why), "{transcript}");
    assert_eq!(
        (status(&board), board.step()),
        ("review".into(), "stopped".into())
    );
    board.ok(&["sync"]);
    assert_eq!(board.notifications(), format!("herdr-scrum · demo|{why}\n"));
    assert!(
        board.prompts(REVIEWER).is_empty(),
        "a Reviewer has nothing to add"
    );
    let text = board.ok(&["item", "show", "S-1"]);
    assert!(
        text.contains("auto review: needs you (no automatic Rework left; "),
        "{text}"
    );

    // The human sends it back: the agent has two attempts again.
    board.ok(&["item", "rework", "S-1", "create `ok`"]);
    for round in 3..=4 {
        board.commit(&format!("attempt {}", round + 1));
        board.report();
        succeeded(board.run_tab());
        assert_eq!(board.events("auto_rework_requested"), round);
    }
    board.commit("attempt 6");
    board.report();
    succeeded(board.run_tab());
    assert_eq!(board.step(), "stopped");
    assert_eq!(board.notifications().lines().count(), 2);
}

#[test]
fn a_rejection_goes_back_to_the_agent_until_the_limit() {
    let board = under_review("[review]\nauto = true\nmax_rework = 1\n");
    let output = succeeded(
        board
            .verdict("rejected", "no tests\nfor retries")
            .output()
            .unwrap(),
    );
    assert!(
        output.contains("S-1 review rejected; Automatic Review takes it from here\n"),
        "{output}"
    );
    assert!(
        output.contains("S-1: returning it for Rework from tab"),
        "{output}"
    );
    assert_eq!(
        status(&board),
        "review",
        "the Reviewer does not wait for it"
    );
    succeeded(board.run_tab());
    assert_eq!(status(&board), "in_progress");
    assert_eq!(board.events("auto_rework_requested"), 1);
    let shown = board.show();
    assert_eq!(shown["rework"]["kind"], "review", "{shown}");
    assert_eq!(shown["rework"]["by"], "claude", "{shown}");
    assert_eq!(shown["rework"]["count"], 1);
    assert_eq!(shown["rework"]["reason"], "no tests\nfor retries");
    let text = board.ok(&["item", "show", "S-1"]);
    assert!(
        text.lines().any(|line| {
            line.starts_with("  rework:      review · Reviewer Agent claude · ")
                && line.ends_with(" · 1st time")
        }),
        "{text}"
    );
    assert!(text.contains("\n    no tests\n    for retries\n"), "{text}");
    let told = board.prompts("dev").pop().expect("the reason");
    assert!(told.contains("\nno tests\nfor retries\n"), "{told}");

    board.commit("tests");
    board.report();
    succeeded(board.run_tab());
    assert_eq!(board.step(), "reviewing");
    let output = succeeded(board.verdict("rejected", "still wrong").output().unwrap());
    let why =
        format!("S-1 needs you: no automatic Rework left; {REVIEWER} rejected it: still wrong");
    assert!(output.contains(&why), "{output}");
    board.ok(&["sync"]);
    assert_eq!(
        (status(&board), board.step()),
        ("review".into(), "stopped".into())
    );
    assert_eq!(board.events("auto_rework_requested"), 1);
    assert_eq!(board.notifications(), format!("herdr-scrum · demo|{why}\n"));

    // An agent that takes the item back by itself does not get another round.
    board.ok(&["item", "move", "S-1", "in-progress"]);
    board.commit("once more");
    board.report();
    succeeded(board.run_tab());
    succeeded(board.verdict("rejected", "wrong again").output().unwrap());
    assert_eq!(board.step(), "stopped");
    assert_eq!(board.events("auto_rework_requested"), 1);
}

#[test]
fn the_next_reviewer_gets_every_reason_and_its_suggestions_are_shown() {
    let board = under_review(AUTO);
    let brief = |reviewer: &str| board.prompts(reviewer).pop().expect("a brief");
    let returned = "Rework: this item was returned from Review";
    assert!(!brief(REVIEWER).contains(returned));

    let work_again = |file: &str| {
        board.commit(file);
        board.report();
        succeeded(board.run_tab());
        assert_eq!(board.step(), "reviewing");
    };
    succeeded(board.verdict("rejected", "no tests").output().unwrap());
    succeeded(board.run_tab());
    work_again("tests");
    let second = brief(REVIEWER);
    assert!(second.contains(&format!("{returned} once,")), "{second}");
    assert!(second.contains(", by Automatic Review:\nno tests\n"));

    // The human does not agree that this is enough.
    succeeded(board.verdict("approved", "fine").output().unwrap());
    board.ok(&["item", "rework", "S-1", "no docs\nfor retries"]);
    work_again("docs");
    let third = brief(REVIEWER);
    assert!(third.contains(&format!("{returned} 2 times,")), "{third}");
    let auto = third.find(", by Automatic Review:\nno tests\n");
    let human = third.find(", by a human:\nno docs\nfor retries\n");
    assert!(auto.is_some() && auto < human, "{third}");

    let note = "All resolved.\nSuggestions:\n- a shorter name for `retry`";
    succeeded(board.verdict("approved", note).output().unwrap());
    let shown = board.ok(&["item", "show", "S-1"]);
    let section = format!(
        "\n  review:      agent approved · {REVIEWER} (claude)\n    All resolved.\n    Suggestions:\n    \
         - a shorter name for `retry`\n"
    );
    assert!(shown.contains(&section), "{shown}");
    assert_eq!(shown.matches("a shorter name").count(), 1, "{shown}");
    let review = &board.show()["review"];
    assert_eq!(review["note"], note);
    assert!(review["token"].is_null(), "token leaked");
}

#[test]
fn an_agent_that_is_gone_is_replaced_for_the_rework() {
    let board = under_review(AUTO);
    list_agents(&board.log, &[(REVIEWER, "w9:p9", "working")]);
    succeeded(board.verdict("rejected", "no tests").output().unwrap());
    succeeded(board.run_tab());
    assert_eq!(status(&board), "in_progress");
    let agent = board.show()["item"]["agent_name"].clone();
    let agent = agent.as_str().expect("an agent");
    assert_ne!(agent, "dev");
    let brief = board.prompts(agent).pop().expect("a brief");
    assert!(
        brief.contains("by Automatic Review:\nno tests\n"),
        "{brief}"
    );
}

#[test]
fn what_was_returned_is_not_judged_again_without_a_new_commit() {
    let board = under_review(AUTO);
    succeeded(board.verdict("rejected", "no tests").output().unwrap());
    succeeded(board.run_tab());
    let tabs = board.tab_commands().len();

    let output = board.report();
    let why = "S-1 needs you: reported without a new commit since the Rework";
    assert!(output.contains(why), "{output}");
    assert_eq!(
        (status(&board), board.step()),
        ("review".into(), "stopped".into())
    );
    board.report();
    board.ok(&["sync"]);
    assert_eq!(
        board.tab_commands().len(),
        tabs,
        "neither checked nor reviewed"
    );
    assert_eq!(board.prompts(REVIEWER).len(), 1);
    assert_eq!(board.notifications(), format!("herdr-scrum · demo|{why}\n"));

    // The same goes for a Rework by the human.
    board.ok(&["item", "rework", "S-1", "add tests"]);
    let output = board.report();
    assert!(output.contains(why), "{output}");

    // The agents of a shared checkout are not told to commit.
    fs::write(board.project.join("tests"), "").expect("write");
    let output = board.report();
    assert!(output.contains("starting a Reviewer"), "{output}");
}

#[test]
fn in_a_worktree_only_commits_are_new_work() {
    let board = Board::new(&format!(
        "{AUTO}[boards.demo]\nworkspace_mode = \"worktree\"\n"
    ));
    let checkout = board.temp.path().join("s-1");
    let path = checkout.to_str().expect("UTF-8");
    git(
        &board.project,
        &["worktree", "add", "--quiet", "-b", "scrum/demo/s-1", path],
    );
    list_agent(&board.log, "dev", PANE, "done");
    board.report();
    board.ok(&["item", "rework", "S-1", "no tests"]);

    fs::write(checkout.join("tests"), "").expect("write");
    let output = board.report();
    assert!(
        output.contains("without a new commit since the Rework"),
        "{output}"
    );

    // The agent notices it and goes on without being told to.
    git(&checkout, &["add", "."]);
    git(&checkout, &["commit", "--quiet", "-m", "tests"]);
    let output = board.report();
    assert!(output.contains("starting a Reviewer"), "{output}");
}

#[test]
fn turning_it_off_stops_what_has_begun() {
    let board = Board::new(AUTO);
    board.report();
    board.configure("");
    succeeded(board.run_tab());
    board.ok(&["sync"]);
    assert_eq!((status(&board), board.step()), ("review".into(), "".into()));
    assert!(board.prompts(REVIEWER).is_empty());
}

#[test]
fn a_reviewer_that_leaves_without_a_verdict_is_reported_once() {
    let board = under_review(AUTO);
    board.age("item_review", "requested_at", 60);
    let output = board.ok(&["sync"]);
    let why = format!("S-1 needs you: {REVIEWER} ended without a verdict");
    assert!(output.contains(&why), "{output}");
    board.ok(&["sync"]);
    assert_eq!(
        (status(&board), board.step()),
        ("review".into(), "stopped".into())
    );
    assert_eq!(board.notifications(), format!("herdr-scrum · demo|{why}\n"));
    assert_eq!(board.prompts(REVIEWER).len(), 1, "there is no second one");
    assert_eq!(board.events("auto_rework_requested"), 0);
}

#[test]
fn a_reviewer_that_stops_can_still_give_its_verdict() {
    let board = under_review(AUTO);
    let idle = [("dev", PANE, "done"), (REVIEWER, "w9:p9", "idle")];
    list_agents(&board.log, &idle);
    board.age("item_review", "requested_at", 60);
    board.ok(&["sync"]);
    assert_eq!(board.step(), "reviewing", "it has only just got its brief");
    board.age("auto_review", "opened_at", 60);
    let output = board.ok(&["sync"]);
    assert!(output.contains("ended without a verdict"), "{output}");
    assert_eq!(board.review()["state"], "pending");

    succeeded(board.verdict("rejected", "no tests").output().unwrap());
    succeeded(board.run_tab());
    assert_eq!(status(&board), "in_progress");
    assert_eq!(board.notifications().lines().count(), 1);
}

/// Whoever is first, the board, the hook, the timer or the Reviewer itself, stops
/// it, and the others have nothing to add.
#[test]
fn a_stop_that_another_process_noticed_first_is_not_repeated() {
    let board = under_review("[review]\nauto = true\nmax_rework = 0\n");
    // The process of the Reviewer has recorded the verdict and got no further.
    let mut finish = board.verdict("rejected", "no tests");
    let database = Connection::open(board.temp.path().join("state/scrum.db")).expect("open");
    database
        .execute(
            "UPDATE item_review SET state = 'rejected', note = 'no tests',
                 finished_at = strftime('%Y-%m-%dT%H:%M:%SZ')",
            [],
        )
        .expect("reject");
    let output = board.ok(&["sync"]);
    assert!(output.contains("no automatic Rework left"), "{output}");

    // Now it goes on.
    database
        .execute("UPDATE item_review SET state = 'pending'", [])
        .expect("give the round back");
    let output = succeeded(finish.output().expect("finish"));
    assert!(!output.contains("needs you"), "{output}");
    board.ok(&["sync"]);
    assert_eq!(board.step(), "stopped");
    assert_eq!(board.events("auto_review_stopped"), 1);
    assert_eq!(board.notifications().lines().count(), 1);
}

#[test]
fn a_human_goes_on_without_the_verdict_of_a_reviewer_that_stopped() {
    // Returning it.
    let board = without_verdict(AUTO);
    let mut late = board.verdict("rejected", "too late");
    board.ok(&["item", "rework", "S-1", "add tests"]);
    assert_eq!(status(&board), "in_progress");
    assert_eq!(board.events("review_cancelled"), 1);
    assert!(!late.output().expect("finish").status.success());
    assert_eq!(status(&board), "in_progress");
    assert_eq!(board.prompts("dev").len(), 1, "only what the human said");

    // Accepting it, with somebody to merge it.
    let finalize = "[finalize]\nagent = \"claude\"\n";
    let board = without_verdict(&format!("{AUTO}{finalize}"));
    let mut late = board.verdict("rejected", "too late");
    let output = board.ok(&["item", "move", "S-1", "done"]);
    assert!(output.contains("finalize-demo-s-1"), "{output}");
    assert_eq!(board.review()["state"], "cancelled");
    assert_eq!(board.step(), "", "nobody has to do anything");
    assert!(!late.output().expect("finish").status.success());
    board.ok(&["sync"]);
    assert_eq!(status(&board), "review", "until it is merged");
    assert!(board.prompts("dev").is_empty());

    // Asking somebody else.
    let board = without_verdict(AUTO);
    let mut late = board.verdict("rejected", "too late");
    board.ok(&["item", "review", "start", "S-1"]);
    let review = board.review();
    assert_eq!(
        (&review["state"], &review["reviewer_agent"]),
        (&"pending".into(), &SECOND_REVIEWER.into())
    );
    assert_eq!(board.step(), "", "the human's Reviewer is at work");
    assert!(!late.output().expect("finish").status.success());
    assert_eq!(board.review()["state"], "pending");
    // Nothing follows by itself from what this one says.
    succeeded(board.verdict("rejected", "no tests").output().unwrap());
    board.ok(&["sync"]);
    assert_eq!(status(&board), "review");
    let notifications = board.notifications();
    let sent: Vec<&str> = notifications.lines().collect();
    let gave_up = format!("herdr-scrum · demo|S-1 needs you: {REVIEWER} ended without a verdict");
    let rejected = format!(
        "herdr-scrum · demo|S-1 needs you: rejected · reviewer {SECOND_REVIEWER}: no tests"
    );
    assert_eq!(sent, [gave_up, rejected]);
}

/// The Definition of Done may take minutes, and nothing is merged or moved yet.
#[test]
fn a_verdict_does_not_count_while_the_human_accepts_the_item() {
    let tests = std::process::id();
    let check = format!(
        "echo test >> ../ran; while test -f ../hold && kill -0 {tests} 2>/dev/null; \
         do sleep 0.02; done"
    );
    let dod = format!("[dod]\nitems = [{{ text = \"tests pass\", check = \"{check}\" }}]\n");
    let board = without_verdict(&format!("{AUTO}{dod}"));
    assert_eq!(board.ran(), "test");
    let mut late = board.verdict("rejected", "too late");
    // On more than a commit, the check runs again.
    fs::write(board.project.join("more"), "").expect("write");
    let hold = board.temp.path().join("hold");
    fs::write(&hold, "").expect("write");
    let mut accept = board.command(&["item", "move", "S-1", "done"]);
    let accept = accept.stdout(Stdio::piped()).spawn().expect("accept");
    let deadline = Instant::now() + PATIENCE;
    while board.ran() != "test test" {
        assert!(Instant::now() < deadline, "the check does not run");
        std::thread::sleep(Duration::from_millis(20));
    }

    assert!(!late.output().expect("finish").status.success());
    board.ok(&["sync"]);
    assert_eq!(status(&board), "review");
    fs::remove_file(&hold).expect("let the check finish");
    succeeded(accept.wait_with_output().expect("wait"));
    assert_eq!(status(&board), "done");
    assert!(board.prompts("dev").is_empty());
}

#[test]
fn a_human_who_only_looks_leaves_the_reviewer_its_verdict() {
    let board = without_verdict(AUTO);
    board.ok(&["item", "review", "start", "S-1", "--dry-run"]);
    // Refused: its agent waits for an answer.
    let pane = board.review()["reviewer_pane"].clone();
    let pane = pane.as_str().expect("a pane");
    let agents = |dev| list_agents(&board.log, &[("dev", PANE, dev), (REVIEWER, pane, "idle")]);
    agents("blocked");
    let error = board.fails(&["item", "rework", "S-1", "add tests"]);
    assert!(error.contains("dev is Waiting for Approval"), "{error}");
    agents("done");
    assert_eq!(board.review()["state"], "pending");

    let output = succeeded(board.verdict("rejected", "no tests").output().unwrap());
    assert!(output.contains("returning it for Rework"), "{output}");
    succeeded(board.run_tab());
    assert_eq!(status(&board), "in_progress");
    assert_eq!(board.events("auto_rework_requested"), 1);
}

/// It cannot be told what the human has in mind once that failed, except that
/// the Reviewer's word does not count any more.
#[test]
fn what_a_human_could_not_finish_still_needs_them() {
    let board = without_verdict(AUTO);
    let mut late = board.verdict("approved", "too late");
    let state = std::path::PathBuf::from(format!("{}.state", board.log.display()));
    fs::write(state.join("prompt_blocked"), "").expect("block prompts");
    board.fails(&["item", "rework", "S-1", "add tests"]);
    assert_eq!(
        (status(&board), board.step()),
        ("review".into(), "stopped".into())
    );
    assert_eq!(board.review()["state"], "cancelled");
    assert!(!late.output().expect("finish").status.success());

    fs::remove_file(state.join("prompt_blocked")).expect("answer it");
    board.ok(&["item", "rework", "S-1", "add tests"]);
    assert_eq!(status(&board), "in_progress");
    assert_eq!(board.events("auto_review_stopped"), 1);
}

#[test]
fn a_reviewer_at_work_or_asked_by_a_human_is_not_passed_over() {
    let finalize = "[finalize]\nagent = \"claude\"\n";
    let config = format!("{AUTO}{finalize}");
    let at_work = under_review(&config);
    let pane = at_work.review()["reviewer_pane"].clone();
    let pane = pane.as_str().expect("a pane");
    let agents = [("dev", PANE, "done"), (REVIEWER, pane, "working")];
    list_agents(&at_work.log, &agents);

    let by_human = Board::new(&config);
    list_agent(&by_human.log, "dev", PANE, "done");
    by_human.report();
    by_human.ok(&["item", "review", "start", "S-1"]);
    let agents = [("dev", PANE, "done"), (REVIEWER, "w9:p9", "idle")];
    list_agents(&by_human.log, &agents);

    // The human asked the second one, which has stopped as well.
    let second = without_verdict(&config);
    second.ok(&["item", "review", "start", "S-1"]);
    let agents = [("dev", PANE, "done"), (SECOND_REVIEWER, "w9:p9", "idle")];
    list_agents(&second.log, &agents);

    for board in [at_work, by_human, second] {
        board.age("item_review", "requested_at", 60);
        board.age("auto_review", "opened_at", 60);
        board.ok(&["sync"]);
        for args in [
            &["item", "rework", "S-1", "add tests"][..],
            &["item", "move", "S-1", "done"],
            &["item", "finalize", "start", "S-1"],
            &["item", "review", "start", "S-1"],
        ] {
            let error = board.fails(args);
            assert!(error.contains("is being reviewed by"), "{args:?}: {error}");
        }
        assert_eq!(board.review()["state"], "pending");
        assert_eq!(status(&board), "review");
    }
}

/// A Herdr session, which exists until it is dropped, and its socket.
fn open_session(board: &Board, name: &str) -> (UnixListener, String) {
    let socket = board.temp.path().join(format!("{name}.sock"));
    let session = UnixListener::bind(&socket).expect("listen");
    (session, socket.to_str().expect("UTF-8").to_string())
}

/// Every Herdr session numbers its tabs and panes from 1.
#[test]
fn a_sync_leaves_the_automatic_reviews_of_other_sessions_alone() {
    let board = Board::new(AUTO);
    let [(_work, work), (_play, play)] = ["work", "play"].map(|name| open_session(&board, name));
    let (work, play) = (work.as_str(), play.as_str());
    let link = ["item", "link", "S-1", "--pane", PANE, "--agent", "dev"];
    board.ok(&["item", "unlink", "S-1"]);
    in_session(board.command(&link), work);
    list_agent(&board.log, "dev", PANE, "done");

    // The sandbox of its agent keeps it from opening the tab.
    board.commit("work");
    let mut report = board.command(&["item", "move", "S-1", "review", "--summary", "done"]);
    report.env("HERDR_BIN_PATH", "/usr/bin/false");
    in_session(report, work);
    let sync = |socket| in_session(board.command(&["sync"]), socket);
    let output = sync(play);
    assert!(!output.contains("S-1"), "{output}");
    assert!(board.tab_commands().is_empty(), "not its tab to open");
    assert!(sync(work).contains("starting a Reviewer from tab w9:t1"));

    // The tab is done, but `play` has another one of that name.
    succeeded(board.tab().env("HERDR_SOCKET_PATH", work).output().unwrap());
    assert_eq!(board.step(), "reviewing");
    sync(play);
    assert_eq!(board.closed(), "");
    sync(work);
    assert_eq!(board.closed(), "w9:t1\n");

    // An agent with the pane id of the Reviewer has stopped.
    let pane = board.review()["reviewer_pane"].clone();
    let pane = pane.as_str().expect("a pane");
    list_agents(&board.log, &[("somebody", pane, "idle")]);
    board.age("auto_review", "opened_at", 60);
    let output = sync(play);
    assert!(!output.contains("S-1"), "{output}");
    assert_eq!(board.step(), "reviewing");
    assert_eq!(board.notifications(), "");
    assert!(sync(work).contains("ended without a verdict"));
    assert_eq!(board.notifications().lines().count(), 1);
}

#[test]
fn a_move_from_another_session_leaves_the_tab_to_the_right_one() {
    let board = Board::new(AUTO);
    let [(_work, work), (_play, play)] = ["work", "play"].map(|name| open_session(&board, name));
    let (work, play) = (work.as_str(), play.as_str());
    let link = ["item", "link", "S-1", "--pane", PANE, "--agent", "dev"];
    board.ok(&["item", "unlink", "S-1"]);
    in_session(board.command(&link), work);
    list_agent(&board.log, "dev", PANE, "done");

    let output = in_session(board.command(&["item", "move", "S-1", "review"]), play);
    let why = "S-1: the next sync starts a Reviewer (its agent runs in another Herdr session)";
    assert!(output.contains(why), "{output}");
    assert!(board.tab_commands().is_empty());
    let output = in_session(board.command(&["sync"]), work);
    assert!(output.contains("starting a Reviewer from tab"), "{output}");
}

#[test]
fn a_reviewer_can_give_up_and_a_human_can_send_it_away() {
    for by_reviewer in [true, false] {
        let board = under_review(AUTO);
        let pane = board.review()["reviewer_pane"].clone();
        let mut cancel = board.command(&["item", "review", "cancel", "S-1"]);
        if by_reviewer {
            cancel.env("HERDR_PANE_ID", pane.as_str().expect("a pane"));
        }
        succeeded(cancel.output().expect("cancel"));
        board.ok(&["sync"]);
        assert_eq!(status(&board), "review");
        assert_eq!(board.step(), if by_reviewer { "stopped" } else { "" });
        assert_eq!(
            board.notifications().lines().count(),
            usize::from(by_reviewer)
        );
        assert_eq!(board.prompts(REVIEWER).len(), 1);
    }
}

#[test]
fn after_a_reviewer_in_a_sandbox_the_next_sync_goes_on() {
    for hook in [false, true] {
        let board = under_review(AUTO);
        let review = board.review();
        let pane = review["reviewer_pane"].as_str().expect("a pane");
        let agents = [("dev", PANE, "done"), (REVIEWER, pane, "done")];
        // The sandbox does not let the Reviewer reach the Herdr socket.
        let mut finish = board.verdict("rejected", "no tests");
        finish.env("HERDR_BIN_PATH", "/usr/bin/false");
        let output = succeeded(finish.output().expect("finish"));
        assert!(
            output.contains("S-1: the next sync returns it for Rework ("),
            "{output}"
        );
        assert_eq!(
            (status(&board), board.step()),
            ("review".into(), "returning".into())
        );
        let tabs = board.tab_commands().len();

        list_agents(&board.log, &agents);
        let output = if hook {
            let event = serde_json::json!({
                "event": "pane_agent_status_changed",
                "data": { "pane_id": pane, "agent_status": "done" },
            });
            let mut command = board.command(&["agent-event"]);
            command.env("HERDR_PLUGIN_EVENT_JSON", event.to_string());
            succeeded(command.output().expect("run the hook"))
        } else {
            board.ok(&["sync"])
        };
        assert!(
            output.contains("S-1: returning it for Rework from tab"),
            "{output}"
        );
        board.ok(&["sync"]);
        assert_eq!(board.tab_commands().len(), tabs + 1, "one tab is enough");
        succeeded(board.run_tab());
        assert_eq!(status(&board), "in_progress");
    }
}

#[test]
fn a_notification_a_sandbox_prevents_comes_with_the_next_sync() {
    let board = under_review("[review]\nauto = true\nmax_rework = 0\n");
    let notifier = board.temp.path().join("notify.sh");
    let hidden = board.temp.path().join("hidden");
    fs::rename(&notifier, &hidden).expect("hide the notifier");
    succeeded(board.verdict("rejected", "no tests").output().unwrap());
    assert_eq!(board.step(), "stopped");
    assert_eq!(board.notifications(), "");
    fs::rename(&hidden, &notifier).expect("bring it back");
    board.ok(&["sync"]);
    board.ok(&["sync"]);
    assert_eq!(board.notifications().lines().count(), 1);
}

#[test]
fn a_step_that_fails_or_is_interrupted_is_up_to_the_human() {
    let board = Board::new(AUTO);
    let state = std::path::PathBuf::from(format!("{}.state", board.log.display()));
    fs::write(state.join("agents_broken"), "").expect("break agents");
    board.report();
    let transcript = succeeded(board.run_tab());
    assert!(
        transcript.contains("S-1 needs you: cannot start a Reviewer:"),
        "{transcript}"
    );
    assert_eq!(board.notifications().lines().count(), 1);
    fs::remove_file(state.join("agents_broken")).expect("repair agents");

    // A new report is a new start.
    board.commit("work");
    board.report();
    board.ok(&["sync"]);
    assert_eq!(board.step(), "asking", "the shell is starting");
    board.age("auto_review", "opened_at", 180);
    let output = board.ok(&["sync"]);
    let why = "S-1 needs you: starting a Reviewer was interrupted";
    assert!(output.contains(why), "{output}");
    succeeded(board.run_tab());
    assert!(
        board.prompts(REVIEWER).is_empty(),
        "nobody waits for it any more"
    );

    // An agent that has a question cannot take the reason.
    let board = under_review(AUTO);
    list_agent(&board.log, "dev", PANE, "blocked");
    succeeded(board.verdict("rejected", "no tests").output().unwrap());
    succeeded(board.run_tab());
    assert_eq!(
        (status(&board), board.step()),
        ("review".into(), "stopped".into())
    );
    let notifications = board.notifications();
    assert!(
        notifications.contains("|S-1 needs you: dev is Waiting for Approval; "),
        "{notifications}"
    );
}

#[test]
fn a_new_report_replaces_the_reviewer() {
    let board = under_review(AUTO);
    let first = board.review()["id"].clone();
    let output = board.report();
    assert!(
        !output.contains("starting a Reviewer"),
        "nothing new: {output}"
    );
    assert_eq!(board.review()["id"], first);

    board.commit("more");
    let output = board.report();
    assert!(output.contains("starting a Reviewer"), "{output}");
    assert_eq!(board.review()["state"], "cancelled");
    succeeded(board.run_tab());
    assert_eq!(board.review()["state"], "pending");
    assert_ne!(board.review()["id"], first);
    assert_eq!(board.notifications(), "");
}

#[test]
fn a_new_report_replaces_a_reviewer_that_is_still_booting() {
    let board = Board::new(AUTO);
    list_agent(&board.log, "dev", PANE, "done");
    let slow = std::path::PathBuf::from(format!("{}.state", board.log.display()));
    let slow = slow.join("agents_slow");
    fs::write(&slow, "").expect("slow agents down");
    board.report();
    let tab = board.tab().stdout(Stdio::piped()).spawn().expect("run");
    let deadline = Instant::now() + PATIENCE;
    while board.review().is_null() {
        assert!(Instant::now() < deadline, "no review");
        std::thread::sleep(Duration::from_millis(20));
    }
    board.ok(&["sync"]);
    assert_eq!(board.step(), "asking", "that round is not the human's");

    board.commit("more");
    let output = board.report();
    assert!(output.contains("starting a Reviewer"), "{output}");
    assert_eq!(board.review()["state"], "cancelled");
    fs::remove_file(&slow).expect("speed agents up");
    let output = tab.wait_with_output().expect("wait");
    assert!(output.status.success(), "{output:?}");
    assert!(
        board.prompts(REVIEWER).is_empty(),
        "it has nothing to judge"
    );

    succeeded(board.run_tab());
    assert_eq!(board.step(), "reviewing");
    succeeded(board.verdict("rejected", "no tests").output().unwrap());
    succeeded(board.run_tab());
    assert_eq!(status(&board), "in_progress");
    assert_eq!(board.notifications(), "");
}

#[test]
fn the_hook_waits_for_a_reviewer_that_stopped_at_once() {
    for exited in [false, true] {
        let board = under_review(AUTO);
        let review = board.review();
        let pane = review["reviewer_pane"].as_str().expect("a pane");
        let gone = [("dev", PANE, "done")];
        let idle = [("dev", PANE, "done"), (REVIEWER, pane, "idle")];
        list_agents(&board.log, if exited { &gone } else { &idle });
        // Two seconds before the board believes it, with the long grace of the test. No other
        // event will come.
        board.age("item_review", "requested_at", 28);
        board.age("auto_review", "opened_at", 28);
        let event = serde_json::json!({
            "event": "pane_agent_status_changed",
            "data": { "pane_id": pane, "agent_status": "idle" },
        });
        let mut hook = board.command(&["agent-event"]);
        hook.env("HERDR_PLUGIN_EVENT_JSON", event.to_string());
        let output = succeeded(hook.output().expect("run the hook"));
        assert!(output.contains("ended without a verdict"), "{output}");
        assert_eq!(board.notifications().lines().count(), 1);
    }
}

#[test]
fn a_reviewer_the_human_started_changes_nothing_by_itself() {
    let board = Board::new(&format!("{AUTO}{CHECKS}"));
    list_agent(&board.log, "dev", PANE, "done");
    board.report();
    board.ok(&["item", "review", "start", "S-1"]);
    let brief = board.prompts(REVIEWER).pop().expect("a brief");
    assert!(brief.contains("a human decides the next move"), "{brief}");
    succeeded(board.run_tab());
    assert_eq!(board.prompts(REVIEWER).len(), 1, "one Reviewer is enough");

    let output = succeeded(board.verdict("rejected", "no tests").output().unwrap());
    assert!(
        output.contains("a human can return it with `item rework`"),
        "{output}"
    );
    board.ok(&["sync"]);
    assert_eq!(status(&board), "review");
    assert_eq!(
        board.notifications(),
        format!("herdr-scrum · demo|S-1 needs you: rejected · reviewer {REVIEWER}: no tests\n")
    );
}

#[test]
fn two_processes_do_not_do_the_same_step() {
    let board = Board::new(AUTO);
    board.report();
    let mut tabs: Vec<_> = (0..3)
        .map(|_| {
            let mut tab = board.tab();
            tab.stdout(Stdio::null()).stderr(Stdio::null());
            tab.spawn().expect("run the tab's command")
        })
        .collect();
    let deadline = Instant::now() + PATIENCE;
    for tab in &mut tabs {
        while tab.try_wait().expect("wait").is_none() {
            assert!(Instant::now() < deadline, "a tab hangs");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    assert_eq!(board.step(), "reviewing");
    assert_eq!(board.prompts(REVIEWER).len(), 1);
}

/// The note stands on the card and in the details, where there is no `--force`.
#[test]
fn an_item_with_open_dependencies_is_not_returned() {
    let board = under_review(&format!("{AUTO}{CHECKS}"));
    board.ok(&["item", "new", "needed first"]);
    board.ok(&["item", "depend", "S-1", "--on", "S-2"]);

    let verdict = board.verdict("rejected", "no test").output();
    succeeded(verdict.expect("finish"));
    succeeded(board.run_tab());

    assert_eq!(
        (status(&board), board.step()),
        ("review".into(), "stopped".into())
    );
    let note = &board.show()["auto_review"]["note"];
    assert_eq!(note, "it depends on unfinished items: S-2");
}
