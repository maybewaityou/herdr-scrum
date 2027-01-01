//! An agent that has a question of its own before it takes any work, such as
//! whether it may trust the repository. Herdr notices that while the agent starts,
//! or only once it has taken it for ready.

use std::fs;
use std::path::PathBuf;

use serde_json::Value;

use crate::auto_review::{AUTO, Board, PANE, succeeded};
use crate::common::list_agent;
use crate::notifications::finalizer;

const FINALIZE: &str = "[finalize]\nagent = \"claude\"\nbase_branch = \"main\"\n";
const TIMINGS: [&str; 2] = ["early", "late"];

fn herdr_state(board: &Board, file: &str) -> PathBuf {
    PathBuf::from(format!("{}.state", board.log.display())).join(file)
}

/// From now on every new agent has a question.
fn agents_wait(board: &Board, timing: &str) {
    let file = herdr_state(board, "agents_waiting");
    fs::create_dir_all(file.parent().unwrap()).expect("fake herdr state dir");
    fs::write(file, timing).expect("let agents wait");
}

/// The human answers, and no other agent asks that again.
fn answer(board: &Board) {
    fs::remove_file(herdr_state(board, "agents_waiting")).expect("answer");
}

/// The one sentence that has it all: which agent, in which repository, and what to do.
/// On the command line and where there are no keys, it names the commands.
fn assert_says(text: &str, agent: &str, then: &str) {
    let (_, rest) = text
        .split_once(&format!("{agent} claude is Waiting for Approval in "))
        .unwrap_or_else(|| panic!("{agent} in {text}"));
    let what = format!("demo; answer it (`item focus S-1`), then {then}");
    let sentence = rest.lines().next().expect("a sentence");
    assert!(sentence.contains(&what), "{what} in {text}");
    assert!(!text.contains("agent start"), "no command: {text}");
}

/// The note that the history keeps, with the default keys. The board and the command
/// line replace them when they show it.
fn assert_stored(text: &str, agent: &str, then: &str) {
    let (_, rest) = text
        .split_once(&format!("{agent} claude is Waiting for Approval in "))
        .unwrap_or_else(|| panic!("{agent} in {text}"));
    let what = format!("demo; answer it (`f` on the board), then {then}");
    let sentence = rest.lines().next().expect("a sentence");
    assert!(sentence.contains(&what), "{what} in {text}");
}

fn calls(board: &Board, start: &str) -> Vec<String> {
    let log = fs::read_to_string(&board.log).expect("log");
    let lines = log.lines().filter(|line| line.starts_with(start));
    lines.map(str::to_string).collect()
}

fn events(board: &Board, kind: &str) -> Vec<String> {
    let shown = board.show();
    let events = shown["events"].as_array().expect("events").clone();
    let notes = events.iter().filter(|event| event["kind"] == kind);
    notes
        .map(|event| event["note"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// Let the fake herdr list the agent `name` in `pane`, with the tokens of the pane.
fn list_in(board: &Board, name: &str, pane: &str, status: &str) {
    let tokens = fs::read_to_string(herdr_state(board, "panes").join(pane)).expect("the pane");
    let tokens = format!("{{{}}}", tokens.trim_start_matches(','));
    let tokens: Value = serde_json::from_str(&tokens).expect("tokens");
    let agent = |name: &str, pane: &str, status: &str, tokens: Value| {
        serde_json::json!({
            "agent": "claude", "name": name, "pane_id": pane,
            "agent_status": status, "tokens": tokens,
        })
    };
    let agents = [
        agent("dev", PANE, "done", serde_json::json!({})),
        agent(name, pane, status, tokens),
    ];
    let list = serde_json::json!({ "result": { "agents": agents }});
    fs::write(herdr_state(board, "agents.json"), list.to_string()).expect("agents");
}

#[test]
fn automatic_review_says_who_waits_and_goes_on_after_one_step() {
    for timing in TIMINGS {
        let board = Board::new(AUTO);
        list_agent(&board.log, "dev", PANE, "done");
        agents_wait(&board, timing);
        board.report();
        let transcript = succeeded(board.run_tab());

        let then = "start the review again (`item review start S-1`)";
        assert_says(&transcript, "the Reviewer", then);
        assert_eq!(board.step(), "stopped", "{timing}");
        assert_eq!(board.review()["state"], "cancelled", "{timing}");
        let sent = board.notifications();
        assert_eq!(sent.lines().count(), 1, "{sent}");
        assert!(
            sent.contains("|S-1 needs you: the Reviewer claude"),
            "{sent}"
        );
        assert_says(&sent, "the Reviewer", then);
        assert_says(&board.ok(&["item", "show", "S-1"]), "the Reviewer", then);
        assert!(calls(&board, "agent prompt").is_empty(), "{timing}");

        // Its tab is where the human answers, so no sync closes it.
        board.age("item_review", "finished_at", 10);
        board.ok(&["sync"]);
        assert!(!board.closed().contains("w9:t2"), "{}", board.closed());
        list_in(&board, "review-demo-s-1", "w9:p2", "blocked");
        let output = board.ok(&["item", "focus", "S-1"]);
        assert!(output.contains("agent review-demo-s-1"), "{output}");

        // Once that has an answer, the item's own agent is the one to look at.
        answer(&board);
        list_in(&board, "review-demo-s-1", "w9:p2", "idle");
        let output = board.ok(&["item", "focus", "S-1"]);
        assert!(output.contains("agent dev"), "{output}");

        board.ok(&["item", "review", "start", "S-1"]);
        assert_eq!(calls(&board, "pane close"), ["pane close w9:p2"]);
        assert_eq!(calls(&board, "agent prompt").len(), 1);
        assert_eq!(board.review()["state"], "pending");
        assert_eq!(board.step(), "", "it does not need the human any more");
        assert_eq!(board.notifications(), sent);
    }
}

#[test]
fn a_review_the_human_starts_ends_the_same_way() {
    for timing in TIMINGS {
        let board = Board::new("");
        board.report();
        let sent = board.notifications();
        agents_wait(&board, timing);
        let error = board.fails(&["item", "review", "start", "S-1"]);

        let then = "start the review again (`item review start S-1`)";
        assert_says(&error, "the Reviewer", then);
        assert_stored(
            &events(&board, "review_cancelled")[0],
            "the Reviewer",
            "start the review again (`v`)",
        );
        assert!(calls(&board, "agent prompt").is_empty(), "{timing}");
        assert!(calls(&board, "tab close").is_empty(), "{timing}");
        assert_eq!(board.notifications(), sent, "they have seen the error");

        // Without an answer it is the same again, and there is still one tab.
        assert_eq!(board.fails(&["item", "review", "start", "S-1"]), error);
        assert_eq!(calls(&board, "pane close").len(), 1);

        answer(&board);
        board.ok(&["item", "review", "start", "S-1"]);
        assert_eq!(calls(&board, "pane close").len(), 2);
        assert_eq!(board.review()["state"], "pending");
    }
}

#[test]
fn a_developer_agent_that_waits_leaves_the_item_in_ready() {
    for mode in ["shared", "per-item", "worktree"] {
        for timing in TIMINGS {
            let board = Board::with_an_item(&format!("workspace_mode = \"{mode}\"\n"));
            agents_wait(&board, timing);
            let error = board.fails(&["item", "start", "S-1"]);

            let then = "start the item again (`item start S-1`)";
            assert_says(&error, "the Developer Agent", then);
            let noted = events(&board, "start_failed");
            assert_stored(
                &noted[0],
                "the Developer Agent",
                "start the item again (`s`)",
            );
            let item = &board.show()["item"];
            assert_eq!(item["status"], "ready", "{mode} {timing}");
            assert!(item["agent_name"].is_null(), "{mode} {timing}");
            assert!(calls(&board, "agent prompt").is_empty(), "{mode} {timing}");
            assert_eq!(board.closed(), "", "{mode} {timing}");

            answer(&board);
            board.ok(&["item", "start", "S-1"]);
            assert_eq!(calls(&board, "pane close").len(), 1, "{mode} {timing}");
            assert_eq!(calls(&board, "agent prompt").len(), 1, "{mode} {timing}");
            assert_eq!(board.show()["item"]["status"], "in_progress");
        }
    }
}

#[test]
fn a_new_agent_for_a_rework_that_waits_leaves_the_item_in_review() {
    for timing in TIMINGS {
        let board = Board::new("");
        board.ok(&["item", "unlink", "S-1"]);
        board.ok(&["item", "move", "S-1", "review"]);
        agents_wait(&board, timing);
        let rework = ["item", "rework", "S-1", "no tests"];
        let error = board.fails(&rework);

        assert_says(
            &error,
            "the Developer Agent",
            "return the item again (`item rework S-1 \"reason\"`)",
        );
        assert_eq!(board.show()["item"]["status"], "review", "{timing}");
        assert!(calls(&board, "agent prompt").is_empty(), "{timing}");

        answer(&board);
        board.ok(&rework);
        assert_eq!(board.show()["item"]["status"], "in_progress");
        assert_eq!(events(&board, "rework_requested"), ["no tests"]);
    }
}

#[test]
fn a_finalizer_that_waits_leaves_the_item_in_review() {
    for timing in TIMINGS {
        // The human accepts the item.
        let board = Board::new(FINALIZE);
        board.report();
        agents_wait(&board, timing);
        let done = ["item", "move", "S-1", "done"];
        let then = "accept the item again (`item move S-1 done`)";
        assert_says(&board.fails(&done), "the Finalizer", then);
        let noted = events(&board, "finalize_cancelled");
        assert_stored(&noted[0], "the Finalizer", "accept the item again (`d`)");
        assert!(calls(&board, "agent prompt").is_empty(), "{timing}");
        board.age("item_finalize", "finished_at", 10);
        board.ok(&["sync"]);
        assert_eq!(board.closed(), "", "{timing}");

        answer(&board);
        board.ok(&done);
        assert_eq!(calls(&board, "pane close").len(), 1, "{timing}");
        assert_eq!(finalizer(&board)["state"], "pending");

        // Nobody does.
        let board = Board::new(&format!("{AUTO}auto_done = true\n{FINALIZE}"));
        list_agent(&board.log, "dev", PANE, "done");
        board.commit("work");
        board.report();
        succeeded(board.run_tab());
        succeeded(board.verdict("approved", "fine").output().expect("finish"));
        agents_wait(&board, timing);
        succeeded(board.run_tab());
        let sent = board.notifications();
        assert_eq!(sent.lines().count(), 1, "{sent}");
        assert!(sent.contains("could not be accepted"), "{sent}");
        assert_says(&sent, "the Finalizer", then);
        assert!(calls(&board, "agent prompt finalize").is_empty());
    }
}

/// Herdr can also notice it at the last moment, when it is given the brief.
#[test]
fn a_brief_that_herdr_refuses_to_type_is_no_different() {
    let board = Board::with_an_item("");
    let blocked = herdr_state(&board, "prompt_blocked");
    fs::create_dir_all(blocked.parent().unwrap()).expect("fake herdr state dir");
    fs::write(blocked, "").expect("block prompts");
    let error = board.fails(&["item", "start", "S-1"]);
    assert_says(
        &error,
        "the Developer Agent",
        "start the item again (`item start S-1`)",
    );
    assert_eq!(board.show()["item"]["status"], "ready");
}

#[test]
fn what_the_human_uses_the_agent_for_is_not_closed() {
    let board = Board::with_an_item("");
    agents_wait(&board, "early");
    board.fails(&["item", "start", "S-1"]);
    answer(&board);
    fs::write(herdr_state(&board, "pane_status"), "working").expect("status");
    board.ok(&["item", "start", "S-1"]);
    assert!(calls(&board, "pane close").is_empty());
}

#[test]
fn the_command_line_names_the_commands_that_answer_a_waiting_agent() {
    let board = Board::new("");
    board.configure("[keys]\nfocus = \"g\"\nreview = \"x\"\n");
    board.report();
    agents_wait(&board, "early");
    let error = board.fails(&["item", "review", "start", "S-1"]);
    assert!(error.contains("`item focus S-1`"), "{error}");
    assert!(error.contains("`item review start S-1`"), "{error}");
    assert!(!error.contains("(`f`"), "{error}");
    assert!(!error.contains("(`v`"), "{error}");
    let shown = board.ok(&["item", "show", "S-1"]);
    assert!(shown.contains("`item focus S-1`"), "{shown}");
    assert!(shown.contains("`item review start S-1`"), "{shown}");
    assert!(!shown.contains("(`f`"), "{shown}");
    assert!(!shown.contains("(`v`"), "{shown}");
}

#[test]
fn other_failures_say_why_without_the_brief() {
    for (failure, why) in [
        (
            "agents_broken",
            "did not start: agent_failed: agent did not boot",
        ),
        (
            "prompt_broken",
            "did not get its brief: agent_prompt_failed: the pane is gone",
        ),
    ] {
        let board = Board::new(AUTO);
        list_agent(&board.log, "dev", PANE, "done");
        fs::write(herdr_state(&board, failure), "").expect("break agents");
        board.report();
        succeeded(board.run_tab());
        let sent = board.notifications();
        let expected = format!(
            "|S-1 needs you: cannot start a Reviewer: claude agent review-demo-s-1 {why}\n"
        );
        assert!(sent.ends_with(&expected), "{sent}");
        // The brief has the token that a verdict needs.
        let shown = board.ok(&["item", "show", "S-1", "--json"]);
        assert!(!shown.contains("--token"), "{shown}");
        assert!(board.closed().contains("w9:t2"), "{}", board.closed());

        let error = board.fails(&["item", "review", "start", "S-1"]);
        assert!(error.contains(why), "{error}");
        assert!(!error.contains("--token"), "{error}");
    }
}
