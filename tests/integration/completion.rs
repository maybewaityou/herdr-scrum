//! Completion Reports: `item move KEY review --summary`, and what the board
//! shows when an agent stops without one.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;

use crate::common::{
    fake_herdr, list_agent, scrum, scrum_json, scrum_json_with_fake, scrum_with_stdin, write_config,
};

/// A board with one started item, S-1, whose agent waits in a pane.
struct Started {
    _temp: tempfile::TempDir,
    state: PathBuf,
    config: PathBuf,
    project: PathBuf,
    herdr: PathBuf,
    log: PathBuf,
    /// The task brief the agent got.
    brief: String,
    pane: String,
}

impl Started {
    fn new(config_toml: &str) -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        let state = temp.path().join("state");
        let config = temp.path().join("config");
        let project = temp.path().join("demo");
        fs::create_dir_all(&project).expect("project dir");
        write_config(&config, config_toml);
        let (herdr, log) = fake_herdr(temp.path());
        for args in [
            &["item", "new", "retry uploads", "--json"][..],
            &["item", "move", "S-1", "ready", "--json"],
        ] {
            scrum_json(&state, &config, &project, args);
        }
        let mut item = Self {
            _temp: temp,
            state,
            config,
            project,
            herdr,
            log,
            brief: String::new(),
            pane: String::new(),
        };
        let started = item.json(&["item", "start", "S-1", "--json"]);
        item.brief = started["prompt"].as_str().expect("brief").to_string();
        item.pane = started["pane_id"].as_str().expect("pane").to_string();
        item
    }

    fn json(&self, args: &[&str]) -> Value {
        scrum_json_with_fake(
            &self.state,
            &self.config,
            &self.project,
            &self.herdr,
            &self.log,
            None,
            args,
        )
    }

    fn shown(&self) -> Value {
        self.json(&["item", "show", "S-1", "--json"])
    }

    fn shown_text(&self) -> String {
        let output = scrum(
            &self.state,
            &self.config,
            &self.project,
            &["item", "show", "S-1"],
        );
        String::from_utf8(output.stdout).expect("utf-8")
    }

    fn review_brief(&self) -> String {
        let preview = self.json(&["item", "review", "start", "S-1", "--dry-run", "--json"]);
        preview["prompt"].as_str().expect("brief").to_string()
    }

    /// Herdr reports a new status for the agent, and the board syncs.
    fn agent_is(&self, status: &str) {
        list_agent(&self.log, "scrum-demo-s-1", &self.pane, status);
        self.json(&["sync", "--json"]);
    }

    /// Run the command line in the brief that contains `needle`, as the
    /// agent's shell would, with the text for `"..."` filled in.
    fn run_from_brief(&self, needle: &str, text: &str) {
        let line = self
            .brief
            .lines()
            .find(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("no `{needle}` in {}", self.brief))
            .replace("\"...\"", &format!("\"{text}\""));
        let output = Command::new("sh")
            .arg("-c")
            .arg(&line)
            // A worktree is not the board's repository: only --board helps.
            .current_dir(self.state.parent().unwrap())
            .env("HERDR_PLUGIN_STATE_DIR", &self.state)
            .env("HERDR_PLUGIN_CONFIG_DIR", &self.config)
            .env("HERDR_BIN_PATH", &self.herdr)
            .env("FAKE_HERDR_LOG", &self.log)
            .env("HERDR_PANE_ID", &self.pane)
            .output()
            .expect("run sh");
        assert!(output.status.success(), "{line}: {output:?}");
    }
}

fn events(shown: &Value, kind: &str) -> Vec<Value> {
    shown["events"]
        .as_array()
        .expect("events")
        .iter()
        .filter(|event| event["kind"] == kind)
        .cloned()
        .collect()
}

#[test]
fn the_brief_has_working_commands_to_block_unblock_and_report() {
    for language in ["en", "zh"] {
        let item = Started::new(&format!("agent_language = \"{language}\"\n"));
        let this_build = fs::canonicalize(env!("CARGO_BIN_EXE_herdr-scrum")).unwrap();
        assert!(
            item.brief.contains(&format!(
                "'{}' --board demo item move",
                this_build.display()
            )),
            "{}",
            item.brief
        );

        item.run_from_brief(" item block S-1 ", "- which bucket?");
        let shown = item.shown();
        assert_eq!(shown["item"]["status"], "blocked");
        assert_eq!(events(&shown, "blocked")[0]["note"], "- which bucket?");
        // It stops to wait for the answer: that must not look like completion.
        item.agent_is("done");
        assert_eq!(item.shown()["item"]["status"], "blocked");

        item.run_from_brief(" item unblock S-1", "");
        assert_eq!(item.shown()["item"]["status"], "in_progress");

        item.run_from_brief(" item move S-1 review ", "- added a retry");
        item.agent_is("done");
        let shown = item.shown();
        assert_eq!(shown["item"]["status"], "review");
        assert_eq!(shown["completion_report"]["state"], "reported");
        assert_eq!(shown["completion_report"]["summary"], "- added a retry");
    }
}

#[test]
fn a_report_from_stdin_reaches_item_show_and_the_reviewer() {
    let item = Started::new("");
    let output = scrum_with_stdin(
        &item.state,
        &item.config,
        &item.project,
        &["item", "move", "S-1", "review", "--summary-file", "-"],
        "added a `retry`\ntests pass\n",
    );
    assert!(output.status.success(), "{output:?}");

    let text = item.shown_text();
    assert!(
        text.contains("):\n    added a `retry`\n    tests pass\n  events:"),
        "{text}"
    );
    assert_eq!(text.matches("tests pass").count(), 1, "{text}");
    assert!(
        item.review_brief()
            .contains("for you to verify):\nadded a `retry`\ntests pass\n\n"),
        "{}",
        item.review_brief()
    );
}

#[test]
fn an_agent_that_stops_without_a_report_is_marked_until_it_gives_one() {
    let item = Started::new("");
    item.agent_is("done");

    let shown = item.shown();
    assert_eq!(shown["item"]["status"], "review");
    assert_eq!(shown["completion_report"]["state"], "missing");
    assert!(item.shown_text().contains("completion report: none"));
    assert!(item.review_brief().contains("may be unfinished"));

    // It had a question. After the answer it finishes, from Review.
    item.run_from_brief(" item move S-1 review ", "done after all");
    let shown = item.shown();
    assert_eq!(shown["item"]["status"], "review");
    assert_eq!(shown["completion_report"]["summary"], "done after all");
}

/// No sync has to see the agent work after it unblocked its item: the board may
/// be closed until the agent has stopped again.
#[test]
fn an_agent_that_unblocks_its_item_and_stops_is_not_left_in_progress() {
    let item = Started::new("");
    item.run_from_brief(" item block S-1 ", "which bucket?");
    item.run_from_brief(" item unblock S-1", "");
    item.agent_is("done");
    let shown = item.shown();
    assert_eq!(shown["item"]["status"], "review");
    assert_eq!(shown["completion_report"]["state"], "missing");
}

#[test]
fn rework_retires_the_report_but_keeps_it_in_the_history() {
    let item = Started::new("");
    let report = |summary: &str| {
        item.json(&[
            "item",
            "move",
            "S-1",
            "review",
            "--summary",
            summary,
            "--json",
        ])
    };
    report("first attempt");
    item.json(&["item", "move", "S-1", "in-progress", "--json"]);
    let shown = item.shown();
    assert!(shown["completion_report"].is_null(), "{shown}");
    assert_eq!(
        events(&shown, "completion_reported")[0]["note"],
        "first attempt"
    );

    report("second attempt");
    assert_eq!(
        item.shown()["completion_report"]["summary"],
        "second attempt"
    );
    let brief = item.review_brief();
    assert!(brief.contains("second attempt") && !brief.contains("first attempt"));
    assert!(item.shown_text().contains("      first attempt\n"));
}

#[test]
fn a_report_belongs_to_one_item_in_review_and_says_something() {
    let item = Started::new("");
    for (args, problem) in [
        (
            &["item", "move", "S-1", "ready", "--summary", "x"][..],
            "KEY review",
        ),
        (
            &[
                "item",
                "move",
                "--to",
                "review",
                "--key",
                "S-1",
                "--summary-file",
                "-",
            ],
            "KEY review",
        ),
        (
            &["item", "move", "S-1", "review", "--summary", "  "],
            "needs a summary",
        ),
    ] {
        let output = scrum(&item.state, &item.config, &item.project, args);
        assert!(!output.status.success(), "{args:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(problem), "{args:?}: {stderr}");
    }
    assert_eq!(item.shown()["item"]["status"], "in_progress");
}

#[test]
fn a_report_survives_a_backup_and_restore() {
    let item = Started::new("");
    item.json(&[
        "item",
        "move",
        "S-1",
        "review",
        "--summary",
        "added a retry",
        "--json",
    ]);
    let file = item.state.join("board.json");
    let path = file.to_str().unwrap();
    let output = scrum(
        &item.state,
        &item.config,
        &item.project,
        &["backup", "--out", path],
    );
    assert!(output.status.success(), "{output:?}");
    let restored = scrum(
        &item.state,
        &item.config,
        &item.project,
        &["restore", "--from", path, "--as-slug", "copy"],
    );
    assert!(restored.status.success(), "{restored:?}");
    let shown = item.json(&["--board", "copy", "item", "show", "S-1", "--json"]);
    assert_eq!(shown["completion_report"]["summary"], "added a retry");
}
