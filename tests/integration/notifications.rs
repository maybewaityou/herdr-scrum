//! What the human is notified of: only that it is their turn, and only once,
//! whoever finds out.

use std::fs;
use std::process::{Command, Output, Stdio};

use rusqlite::Connection;
use serde_json::Value;

use crate::auto_review::{AUTO, Board, PANE, succeeded};
use crate::common::list_agents;

const FINALIZE: &str = "[finalize]\nagent = \"claude\"\n";
const REVIEWER: &str = "review-demo-s-1";

/// Run a command in the pane of an agent, as that agent does.
fn by_agent(board: &Board, pane: &str, args: &[&str]) -> String {
    let mut command = board.command(args);
    command.env("HERDR_PANE_ID", pane);
    succeeded(command.output().expect("run herdr-scrum"))
}

fn report(board: &Board) -> String {
    let args = ["item", "move", "S-1", "review", "--summary", "it works"];
    by_agent(board, PANE, &args)
}

/// What the notifications about S-1 say so far. Those of the Facilitator about
/// the Sprint are left out.
pub fn sent(board: &Board) -> Vec<String> {
    let title = "herdr-scrum · demo|";
    let all = board.notifications();
    all.lines()
        .map(|line| line.strip_prefix(title).expect(title).to_string())
        .filter(|body| body.starts_with("S-1 "))
        .collect()
}

/// Every process that may find out about something does so at the same time.
pub fn everybody_syncs(board: &Board) {
    let sync = |args: &[&str]| {
        let mut command = board.command(args);
        command.stdout(Stdio::null()).spawn().expect("start a sync")
    };
    let watch = ["sync", "--watch", "--all-boards", "--polls", "1"];
    let hook = || {
        let event = serde_json::json!({
            "event": "pane_agent_status_changed",
            "data": { "pane_id": PANE, "agent_status": "done" },
        });
        let mut command = board.command(&["agent-event"]);
        command.env("HERDR_PLUGIN_EVENT_JSON", event.to_string());
        command.stdout(Stdio::null()).spawn().expect("run the hook")
    };
    let mut all = vec![sync(&["sync"]), sync(&["sync"]), sync(&watch), sync(&watch)];
    all.extend([hook(), hook()]);
    for mut process in all {
        assert!(process.wait().expect("wait").success());
    }
}

/// The Finalizer of S-1, which was just accepted.
pub fn finalizer(board: &Board) -> Value {
    let shown = board.ok(&["item", "finalize", "show", "S-1", "--json"]);
    let shown: Value = serde_json::from_str(&shown).expect("valid json");
    shown["current"].clone()
}

/// The report command that the Finalizer was told to use, with a `note`.
pub fn finalize(board: &Board, outcome: &str, note: &str) -> Output {
    let output = finalize_command(board, outcome, note).output();
    output.expect("run herdr-scrum")
}

/// The same before it runs.
pub fn finalize_command(board: &Board, outcome: &str, note: &str) -> Command {
    let brief = board.prompts("finalize-demo-s-1").pop().expect("a brief");
    let (_, token) = brief.rsplit_once(" --token ").expect("token");
    let token = token.split_whitespace().next().expect("token");
    let args = [
        "item", "finalize", outcome, "S-1", "--note", note, "--token", token,
    ];
    board.command(&args)
}

/// With Automatic Review, everything up to the approval goes on by itself.
#[test]
fn the_human_only_hears_that_an_item_waits_to_be_accepted() {
    let board = Board::new(AUTO);
    list_agents(&board.log, &[("dev", PANE, "done")]);
    board.commit("work");
    report(&board);
    succeeded(board.run_tab());
    succeeded(board.verdict("rejected", "no tests").output().unwrap());
    succeeded(board.run_tab());
    assert_eq!(board.show()["item"]["status"], "in_progress");
    board.commit("tests");
    report(&board);
    succeeded(board.run_tab());
    everybody_syncs(&board);
    assert_eq!(sent(&board), [""; 0]);

    succeeded(board.verdict("approved", "fine").output().unwrap());
    everybody_syncs(&board);
    let approved =
        format!("S-1 needs you: approved and waiting to be accepted · reviewer {REVIEWER}: fine");
    assert_eq!(sent(&board), [approved]);
}

#[test]
fn an_agent_that_is_blocked_or_only_stops_is_announced_once() {
    for config in ["", AUTO] {
        let board = Board::new(config);
        let block = ["item", "block", "S-1", "--reason", "which bucket?"];
        by_agent(&board, PANE, &block);
        everybody_syncs(&board);
        let blocked = "S-1 needs you: blocked · which bucket?";
        assert_eq!(sent(&board), [blocked], "{config}");

        by_agent(&board, PANE, &["item", "unblock", "S-1"]);
        list_agents(&board.log, &[("dev", PANE, "working")]);
        board.ok(&["sync"]);
        list_agents(&board.log, &[("dev", PANE, "done")]);
        board.age("item", "updated_at", 60);
        everybody_syncs(&board);
        assert_eq!(board.show()["item"]["status"], "review");
        let stopped = "S-1 needs you: agent stopped without a Completion Report";
        assert_eq!(sent(&board), [blocked, stopped], "{config}");
    }
}

#[test]
fn a_failed_merge_is_announced_however_it_fails() {
    let board = Board::new(FINALIZE);
    board.report();
    board.ok(&["item", "move", "S-1", "done"]);
    succeeded(finalize(&board, "fail", "2 tests failed"));
    everybody_syncs(&board);
    let failed = "S-1 needs you: the merge failed · 2 tests failed";
    assert_eq!(sent(&board), [failed]);

    // Its agent disappears.
    board.ok(&["item", "move", "S-1", "done"]);
    let agent = finalizer(&board)["agent"].clone();
    board.age("item_finalize", "requested_at", 600);
    everybody_syncs(&board);
    let gone = format!(
        "S-1 needs you: the merge failed · finalizer {} exited without finishing",
        agent.as_str().expect("an agent")
    );
    assert_eq!(sent(&board), [failed, &gone]);

    // The human who gives up knows that.
    board.ok(&["item", "move", "S-1", "done"]);
    board.ok(&["item", "finalize", "cancel", "S-1"]);
    everybody_syncs(&board);
    assert_eq!(sent(&board).len(), 2);
}

/// Without Automatic Review, nobody else takes notice of that.
#[test]
fn a_reviewer_that_ends_without_a_verdict_is_announced_once() {
    let board = Board::new("");
    board.report();
    let start = ["item", "review", "start", "S-1"];
    let cancel = [
        "item",
        "review",
        "cancel",
        "S-1",
        "--note",
        "it does not build",
    ];
    board.ok(&start);
    let pane = board.review()["reviewer_pane"].clone();
    by_agent(&board, pane.as_str().expect("a pane"), &cancel);
    everybody_syncs(&board);
    let gave_up = "S-1 needs you: its Reviewer gave up · it does not build";
    assert_eq!(sent(&board), [gave_up]);

    board.ok(&start);
    board.age("item_review", "requested_at", 600);
    everybody_syncs(&board);
    let exited = format!("S-1 needs you: reviewer {REVIEWER} exited without a verdict");
    assert_eq!(sent(&board), [gave_up, &exited]);

    // The human who cancels it knows that.
    board.ok(&start);
    board.ok(&cancel);
    everybody_syncs(&board);
    assert_eq!(sent(&board).len(), 2);
}

/// `review.auto_done` accepts what is approved, if the Definition of Done agrees.
#[test]
fn an_approval_that_accepts_the_item_is_only_announced_if_that_fails() {
    let config = |check: &str| {
        format!(
            "[review]\nauto_done = true\n[dod]\nenforce = \"block\"\n\
             items = [{{ text = \"tests pass\", check = \"{check}\" }}]\n"
        )
    };
    for (check, status) in [("true", "done"), ("false", "review")] {
        let board = Board::new(&config(check));
        board.report();
        board.ok(&["item", "review", "start", "S-1"]);
        let mut verdict = board.verdict("approved", "fine");
        verdict.args(["--dod-json", r#"[{"text": "tests pass", "met": true}]"#]);
        succeeded(verdict.output().unwrap());
        everybody_syncs(&board);
        assert_eq!(sent(&board), [""; 0], "it is not up to the human");
        succeeded(board.run_tab());
        assert_eq!(board.show()["item"]["status"], status);
        everybody_syncs(&board);
        let sent = sent(&board);
        if status == "done" {
            assert_eq!(sent, [""; 0]);
        } else {
            let why = "S-1 needs you: approved, but it could not be accepted · ";
            assert_eq!(sent.len(), 1, "{sent:?}");
            assert!(sent[0].starts_with(why), "{sent:?}");
        }
    }
}

/// Nobody would judge what is reported, and the human has to know.
#[test]
fn an_automatic_review_without_a_checkout_stops_once() {
    let board = Board::new(AUTO);
    fs::rename(&board.project, board.temp.path().join("moved")).expect("move the repository");
    let run = |args: &[&str]| {
        let mut command: Command = board.command(&[&["--board", "demo"], args].concat());
        command.current_dir(board.temp.path());
        command.env("HERDR_PANE_ID", PANE);
        succeeded(command.output().expect("run herdr-scrum"))
    };
    let report = ["item", "move", "S-1", "review", "--summary", "it works"];
    let why = "S-1 needs you: the board has no repository checkout";
    assert!(run(&report).contains(why));
    assert!(!run(&report).contains(why), "nothing has changed");
    run(&["sync"]);
    assert_eq!(sent(&board), [why]);
}

/// The item is in Blocked while they wait, but its status is still Review.
#[test]
fn an_agent_that_waits_for_approval_in_review_is_escalated_once_per_wait() {
    let facilitator = "[facilitator]\nenabled = true\n";
    let begin = |role: &str| {
        let board = Board::new(&format!("{FINALIZE}{facilitator}"));
        board.report();
        let (table, name, pane) = if role == "agent" {
            ("item", "dev".into(), PANE.into())
        } else if role == "reviewer" {
            board.ok(&["item", "review", "start", "S-1"]);
            let review = board.review();
            let [name, pane] = ["reviewer_agent", "reviewer_pane"].map(|it| review[it].clone());
            ("item_review", name, pane)
        } else {
            board.ok(&["item", "move", "S-1", "done"]);
            let round = finalizer(&board);
            (
                "item_finalize",
                round["agent"].clone(),
                round["pane_id"].clone(),
            )
        };
        let [name, pane] = [name, pane].map(|it| it.as_str().expect("an agent").to_string());
        (board, table, name, pane)
    };
    for role in ["agent", "reviewer", "finalizer"] {
        let (board, table, name, pane) = begin(role);
        let since = match role {
            "agent" => "agent_waiting_since",
            _ => "waiting_since",
        };
        let agent_is = |status: &str| {
            let agents = [("dev", PANE, "done"), (&*name, &*pane, status)];
            let agents = &agents[usize::from(role == "agent")..];
            list_agents(&board.log, agents);
            everybody_syncs(&board);
        };
        agent_is("blocked");
        assert_eq!(sent(&board), [""; 0], "it may take only a moment");
        board.age(table, since, 11 * 60);
        everybody_syncs(&board);
        let escalation = format!(
            "S-1 retry uploads: {role} {name} has been waiting for approval for 11m; \
             answer its prompt in Herdr"
        );
        assert_eq!(sent(&board), [&*escalation]);
        assert_eq!(board.events("escalated"), 1);
        board.age(table, since, 60 * 60);
        agent_is("blocked");
        assert_eq!(sent(&board).len(), 1, "the same wait");

        agent_is("working");
        board.age("item_event", "at", 60 * 60);
        agent_is("blocked");
        board.age(table, since, 11 * 60);
        agent_is("blocked");
        assert_eq!(sent(&board), [&*escalation, &*escalation], "the next one");
        assert_eq!(board.show()["item"]["status"], "blocked");
        agent_is("working");
        assert_eq!(board.show()["item"]["status"], "review");
        assert_eq!(sent(&board).len(), 2);
    }
}

/// The Facilitator tells the human of a Waiting for Approval once it has lasted.
/// Without it, nobody else would.
#[test]
fn a_developer_agent_that_waits_for_approval_is_announced_once() {
    for (config, said) in [
        ("", "S-1 needs you: its agent is Waiting for Approval"),
        (
            "[facilitator]\nenabled = true\n",
            "S-1 retry uploads has been waiting for approval for 11m (agent dev); \
             answer its prompt in Herdr",
        ),
    ] {
        let board = Board::new(config);
        list_agents(&board.log, &[("dev", PANE, "blocked")]);
        board.ok(&["sync"]);
        assert_eq!(sent(&board).len(), usize::from(config.is_empty()));
        board.age("item_event", "at", 11 * 60);
        everybody_syncs(&board);
        assert_eq!(sent(&board), [said]);
    }
}

/// Upgrading must not repeat everything that has ever happened.
#[test]
fn an_upgraded_board_has_no_old_news() {
    let board = Board::new("");
    let database = Connection::open(board.temp.path().join("state/scrum.db")).expect("open");
    let block = ["item", "block", "S-1"];
    let config = board.temp.path().join("config/config.toml");
    let enabled = fs::read_to_string(&config).expect("config");
    fs::write(&config, enabled.replace("true", "false")).expect("turn them off");
    by_agent(&board, PANE, &block);
    database
        .execute_batch(
            "ALTER TABLE item_event DROP COLUMN announced_at;
             ALTER TABLE item_review DROP COLUMN waiting_since;
             ALTER TABLE item_finalize DROP COLUMN waiting_since;
             PRAGMA writable_schema = ON;
             UPDATE sqlite_schema SET sql = replace(sql, '''checking_quota'',', '')
             WHERE name = 'auto_review';
             PRAGMA writable_schema = RESET;
             PRAGMA user_version = 24;",
        )
        .expect("go back to the version before");
    fs::write(&config, enabled).expect("turn them on");
    board.ok(&["sync"]);
    assert_eq!(sent(&board), [""; 0]);

    by_agent(&board, PANE, &["item", "unblock", "S-1"]);
    by_agent(&board, PANE, &block);
    assert_eq!(sent(&board), ["S-1 needs you: blocked"]);
}
