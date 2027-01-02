//! `item steps`: an agent says how far it has come with its item, and the board shows it.

use std::fs;
use std::path::PathBuf;
use std::process::Output;

use serde_json::{Value, json};
use tempfile::TempDir;

use crate::auto_review::{Board, PANE, succeeded};
use crate::common::{
    fake_herdr, git_init, list_agent, review_token_from_log, scrum_with_fake, write_config,
};

const AGENT: &str = "scrum-demo-project-s-1";
const COMMAND: &str = "--board demo-project item steps S-1 0/N\n";

/// A board with S-1, whose agent has just started and is at work, and S-2 in the backlog.
struct Demo {
    _temp: TempDir,
    state: PathBuf,
    config: PathBuf,
    project: PathBuf,
    herdr: PathBuf,
    log: PathBuf,
}

impl Demo {
    /// Returns the brief of the agent as well.
    fn started(config_body: &str) -> (Self, String) {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = |name: &str| temp.path().join(name);
        let (state, config, project) = (path("state"), path("config"), path("demo-project"));
        fs::create_dir_all(&project).expect("project dir");
        git_init(&project);
        write_config(&config, config_body);
        let (herdr, log) = fake_herdr(temp.path());
        let demo = Self {
            _temp: temp,
            state,
            config,
            project,
            herdr,
            log,
        };
        for title in ["first", "second"] {
            demo.ok(&["item", "new", title]);
        }
        demo.ok(&["item", "move", "S-1", "ready"]);
        let started = demo.json(&["item", "start", "S-1", "--agent", "claude", "--json"]);
        let brief = started["prompt"].as_str().expect("a brief").to_string();
        let pane = started["pane_id"].as_str().expect("a pane");
        list_agent(&demo.log, AGENT, pane, "working");
        (demo, brief)
    }

    fn run(&self, args: &[&str]) -> Output {
        let Self {
            state,
            config,
            project,
            herdr,
            log,
            ..
        } = self;
        scrum_with_fake(state, config, project, herdr, log, None, args)
    }

    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).expect("UTF-8")
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.ok(args)).expect("valid json")
    }

    /// The steps of S-1, which are the same wherever they are shown.
    fn steps(&self) -> Option<Value> {
        let shown = self.json(&["item", "show", "S-1", "--json"]);
        let steps = shown.get("steps").cloned();
        for args in [
            &["item", "list", "--json"][..],
            &["sprint", "current", "--json"],
        ] {
            let listed = self.json(args);
            let items = listed.as_array().or_else(|| listed["items"].as_array());
            for item in items.into_iter().flatten() {
                let is_first = item["key"] == "S-1";
                let expected = steps.as_ref().filter(|_| is_first);
                assert_eq!(item.get("steps"), expected, "{args:?}: {item}");
            }
        }
        let text = self.ok(&["item", "show", "S-1"]);
        let line = text.lines().find(|line| line.starts_with("  steps:"));
        let expected = steps
            .as_ref()
            .map(|steps| format!("  steps:       {}/{}", steps["done"], steps["total"]));
        assert_eq!(line, expected.as_deref(), "{text}");
        steps
    }

    fn history(&self) -> Value {
        self.json(&["item", "show", "S-1", "--json"])["events"].clone()
    }

    fn told(&self) -> String {
        fs::read_to_string(&self.log).expect("the log")
    }

    fn forget_calls(&self) {
        fs::write(&self.log, "").expect("forget the calls so far");
    }
}

#[test]
fn an_agent_reports_its_steps_and_every_round_begins_without_any() {
    let (demo, brief) = Demo::started("");
    assert_eq!(brief.matches(COMMAND).count(), 1, "{brief}");
    assert_eq!(demo.steps(), None);

    let history = demo.history();
    assert_eq!(
        demo.ok(&["item", "steps", "S-1", "0/5"]),
        "S-1 steps: 0/5\n"
    );
    assert_eq!(demo.steps(), Some(json!({ "done": 0, "total": 5 })));
    let two = json!({ "done": 2, "total": 5 });
    assert_eq!(
        demo.json(&["item", "steps", "S-1", "2/5", "--json"]),
        json!({ "key": "S-1", "steps": two })
    );
    assert_eq!(demo.steps(), Some(two.clone()));
    assert_eq!(demo.history(), history);

    demo.ok(&["item", "block", "S-1", "--reason", "which key?"]);
    assert_eq!(demo.steps(), Some(two.clone()));
    demo.ok(&["item", "unblock", "S-1"]);
    assert_eq!(demo.steps(), Some(two));

    // Its agent is still there and gets the reason.
    demo.ok(&["item", "move", "S-1", "review", "--summary", "done"]);
    let shown = demo.json(&["item", "show", "S-1", "--json"]);
    let pane = shown["item"]["pane_id"].as_str().expect("a pane");
    list_agent(&demo.log, AGENT, pane, "done");
    demo.forget_calls();
    demo.ok(&["item", "rework", "S-1", "no tests"]);
    let told = demo.told();
    assert_eq!(told.matches(COMMAND).count(), 1, "{told}");
    assert!(told.contains("report them anew"), "{told}");
    assert_eq!(demo.steps(), None);

    demo.ok(&["item", "steps", "S-1", "1/3"]);
    demo.ok(&["item", "move", "S-1", "ready"]);
    assert_eq!(demo.steps(), None);
}

#[test]
fn steps_that_cannot_be_are_refused_and_change_nothing() {
    let (demo, _) = Demo::started("");
    demo.ok(&["item", "steps", "S-1", "2/5"]);
    let before = demo.steps();
    let refused = |args: &[&str], reason: &str| {
        let output = demo.run(&[&["item", "steps"], args].concat());
        assert!(!output.status.success(), "{args:?}: {output:?}");
        let says = String::from_utf8_lossy(&output.stderr);
        assert!(says.contains(reason), "{args:?}: {says}");
        assert_eq!(demo.steps(), before, "{args:?}");
    };
    for (steps, reason) in [
        ("6/5", "6 steps cannot be done if there are only 5"),
        ("0/0", "there must be 1 to 99 steps, not 0"),
        ("1/100", "there must be 1 to 99 steps, not 100"),
        ("abc", "two numbers like 2/5"),
    ] {
        refused(&["S-1", steps], reason);
        refused(&["S-1", steps, "--json"], reason);
    }
    refused(
        &["S-2", "1/5"],
        "S-2 is Backlog; steps can only be reported",
    );
    refused(&["S-9", "1/5"], "item not found: S-9");
    demo.ok(&["item", "block", "S-1"]);
    refused(
        &["S-1", "3/5"],
        "S-1 is Blocked; steps can only be reported",
    );
    demo.ok(&["item", "unblock", "S-1"]);
    demo.ok(&["item", "move", "S-1", "review"]);
    refused(&["S-1", "3/5"], "S-1 is Review; steps can only be reported");
}

/// It had to ask before it could run the command, so the board shows it as blocked.
#[test]
fn an_agent_that_got_the_approval_for_it_is_not_refused() {
    const REFUSED: &str = "S-1 is Blocked; steps can only be reported while an item is In Progress";
    let board = Board::new("");
    let report = |pane: &str, steps: &str| {
        let mut command = board.command(&["item", "steps", "S-1", steps]);
        let command = command.env("HERDR_PANE_ID", pane);
        command.output().expect("item steps")
    };
    list_agent(&board.log, "dev", PANE, "blocked");
    board.ok(&["sync"]);
    let blocked = board.show();
    assert_eq!(blocked["item"]["blocked_by"], "agent");

    let error = board.fails(&["item", "steps", "S-1", "2/5"]);
    assert!(error.contains(REFUSED), "a human: {error}");
    let output = report("w1:p9", "2/5");
    assert!(!output.status.success(), "another agent: {output:?}");
    assert_eq!(board.show(), blocked);

    fs::write(&board.log, "").expect("forget the calls so far");
    succeeded(report(PANE, "2/5"));
    let shown = board.show();
    assert_eq!(shown["item"]["status"], "in_progress");
    assert_eq!(shown["item"]["blocked_by"], Value::Null);
    assert_eq!(shown["steps"], json!({ "done": 2, "total": 5 }));
    let calls = fs::read_to_string(&board.log).expect("the log");
    let badge = format!("pane report-metadata {PANE} ");
    let is_current = |call: &str| call.contains(&badge) && call.contains("status=in_progress");
    assert!(calls.lines().any(is_current), "the badge follows: {calls}");

    // What somebody has declared is not over because the agent goes on.
    board.ok(&["item", "block", "S-1", "--reason", "which key?"]);
    let blocked = board.show();
    let output = report(PANE, "3/5");
    assert!(!output.status.success(), "{output:?}");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains(REFUSED), "declared: {error}");
    assert_eq!(board.show(), blocked);
}

#[test]
fn a_reviewer_and_a_finalizer_are_not_asked_for_steps() {
    let config = "workspace_mode = \"worktree\"\n[finalize]\nagent = \"claude\"\n";
    let (demo, _) = Demo::started(config);
    demo.ok(&["item", "move", "S-1", "review", "--summary", "done"]);
    demo.forget_calls();

    demo.ok(&["item", "review", "start", "S-1"]);
    let token = review_token_from_log(&demo.log);
    let finish = ["item", "review", "finish", "S-1", "--verdict", "approved"];
    demo.ok(&[&finish[..], &["--token", &token]].concat());
    demo.ok(&["item", "move", "S-1", "done"]);
    let told = demo.told();
    for command in ["item review finish S-1", "item finalize finish S-1"] {
        assert!(told.contains(command), "{command}: {told}");
    }
    assert!(!told.contains("item steps"), "{told}");
}
