//! Follow-ups: what agents leave for later, and what the human decides about it.

use std::fs;
use std::path::PathBuf;
use std::process::Output;

use serde_json::{Value, json};

use crate::common::{
    fake_herdr, item_in_review_with_fake, review_token_from_log, scrum, scrum_json,
    scrum_json_with_fake,
};

/// A board with S-1 in Review, whose agent has not reported.
struct Demo {
    _temp: tempfile::TempDir,
    state: PathBuf,
    config: PathBuf,
    project: PathBuf,
    herdr: PathBuf,
    log: PathBuf,
}

impl Demo {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = |name: &str| temp.path().join(name);
        let (state, config, project) = (path("state"), path("config"), path("demo-project"));
        fs::create_dir_all(&project).expect("project dir");
        let (herdr, log) = fake_herdr(temp.path());
        item_in_review_with_fake(&state, &config, &project, &herdr, &log);
        Self {
            _temp: temp,
            state,
            config,
            project,
            herdr,
            log,
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        scrum(&self.state, &self.config, &self.project, args)
    }

    fn json(&self, args: &[&str]) -> Value {
        scrum_json(&self.state, &self.config, &self.project, args)
    }

    fn text(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).expect("utf8")
    }

    fn refused(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(!output.status.success(), "{output:?}");
        String::from_utf8(output.stderr).expect("utf8")
    }

    fn start_review(&self) -> String {
        let args = ["item", "review", "start", "S-1", "--json"];
        let (herdr, log) = (&self.herdr, &self.log);
        scrum_json_with_fake(
            &self.state,
            &self.config,
            &self.project,
            herdr,
            log,
            None,
            &args,
        );
        review_token_from_log(&self.log)
    }

    /// The texts and states in the list.
    fn listed(&self, args: &[&str]) -> Vec<(String, String)> {
        let list = self.json(&[&["follow-up", "list", "--json"], args].concat());
        let list = list.as_array().expect("an array").iter();
        let field = |entry: &Value, name: &str| entry[name].as_str().expect("text").to_string();
        list.map(|entry| (field(entry, "text"), field(entry, "state")))
            .collect()
    }
}

fn entry(text: &str, state: &str) -> (String, String) {
    (text.to_string(), state.to_string())
}

#[test]
fn a_reviewer_leaves_follow_ups_and_the_human_decides() {
    let demo = Demo::new();
    let token = demo.start_review();
    let finish = ["item", "review", "finish", "S-1", "--token", &token];
    let approve = [
        "--verdict",
        "approved",
        "--follow-up",
        "The retries have no limit.",
        "--follow-up",
        "--force is not in the README",
        "--follow-up",
        "Uploads above 1 GB are slow.",
    ];

    // Not with a rejection, which would leave open what has to be done now.
    let args = [&finish[..], &["--verdict", "rejected"], &approve[2..]].concat();
    let error = demo.refused(&args);
    assert!(
        error.contains("--follow-up goes with an approval"),
        "{error}"
    );
    assert_eq!(demo.listed(&["--all"]), []);

    let said = demo.text(&[&finish[..], &approve].concat());
    assert!(said.contains("S-1 has 3 open follow-up(s)"), "{said}");
    let shown = demo.json(&["item", "show", "S-1", "--json"]);
    assert_eq!(shown["review"]["state"], "approved");
    let first = &shown["follow_ups"][0];
    assert_eq!(first["text"], "The retries have no limit.");
    assert_eq!(first["source"], "reviewer");
    assert_eq!(first["agent"], "review-demo-project-s-1");
    assert_eq!(first["state"], "open");
    assert_eq!(first["filed_as"], Value::Null);
    assert_eq!(shown["follow_up_of"], Value::Null);

    let filed = demo.json(&["follow-up", "file", "1", "--json"]);
    assert_eq!(filed["key"], "S-2");
    assert_eq!(filed["status"], "backlog");
    assert_eq!(filed["title"], "The retries have no limit.");
    let error = demo.refused(&["follow-up", "file", "1"]);
    assert!(
        error.contains("follow-up #1 is already filed as S-2"),
        "{error}"
    );
    demo.refused(&["follow-up", "dismiss", "1"]);
    demo.refused(&["item", "show", "S-3"]);
    let said = demo.text(&["follow-up", "dismiss", "2"]);
    assert_eq!(said, "#2 dismissed: --force is not in the README\n");

    let open = entry("Uploads above 1 GB are slow.", "open");
    assert_eq!(demo.listed(&[]), std::slice::from_ref(&open));
    let all = [
        entry("The retries have no limit.", "filed"),
        entry("--force is not in the README", "dismissed"),
        open,
    ];
    assert_eq!(demo.listed(&["--all"]), all);
    assert_eq!(demo.listed(&["--all", "--item", "S-2"]), []);
    assert_eq!(demo.listed(&["--all", "--item", "S-1"]), all);
    let text = demo.text(&["follow-up", "list"]);
    let expected = "#3 Uploads above 1 GB are slow.\n    \
                    open · Reviewer review-demo-project-s-1\n    on S-1 ";
    assert!(text.starts_with(expected), "{text}");

    // Both items say so.
    let text = demo.text(&["item", "show", "S-1"]);
    let lines = "  follow-ups:\n    #1 The retries have no limit.\n        \
                 filed as S-2 · Reviewer review-demo-project-s-1\n";
    assert!(text.contains(lines), "{text}");
    assert!(text.contains("        dismissed · Reviewer"), "{text}");
    let text = demo.text(&["item", "show", "S-2"]);
    assert!(
        text.contains("  from:        follow-up #1 of S-1\n"),
        "{text}"
    );
    let shown = demo.json(&["item", "show", "S-2", "--json"]);
    assert_eq!(shown["follow_up_of"]["item"], "S-1");
    assert_eq!(shown["follow_ups"], json!([]));

    let error = demo.refused(&["follow-up", "dismiss", "9"]);
    assert!(error.contains("follow-up not found: #9"), "{error}");
}

#[test]
fn a_developer_agent_leaves_follow_ups_with_its_report() {
    let demo = Demo::new();
    let error = demo.refused(&["item", "move", "S-1", "review", "--follow-up", "slow"]);
    assert!(error.contains("goes with a Completion Report"), "{error}");
    // As before without any.
    let report = ["item", "move", "S-1", "review", "--summary", "done"];
    let said = demo.text(&report);
    assert_eq!(said, "S-1 is in Review; Completion Report saved\n");
    assert_eq!(demo.text(&["follow-up", "list"]), "no open follow-ups\n");

    let args = [&report[..], &["--follow-up", "slow", "--follow-up", " "]].concat();
    let said = demo.text(&args);
    assert!(said.contains("S-1 has 1 open follow-up(s)"), "{said}");
    demo.text(&args);
    assert_eq!(demo.listed(&["--all"]), [entry("slow", "open")]);

    // The Reviewer learns about it.
    demo.start_review();
    let calls = fs::read_to_string(&demo.log).expect("log");
    assert!(calls.contains("Follow-ups that are recorded on this item already"));
    assert!(calls.contains("\n- slow\n"), "{calls}");
}

#[test]
fn the_sprint_review_and_a_backup_have_the_follow_ups() {
    let demo = Demo::new();
    demo.text(&["sprint", "start", "--name", "s1", "--days", "7"]);
    demo.text(&["item", "new", "upload"]);
    demo.text(&["item", "move", "S-2", "ready"]);
    demo.text(&["item", "move", "S-2", "in-progress"]);
    let left = ["--follow-up", "slow", "--follow-up", "no limit"];
    demo.text(
        &[
            &["item", "move", "S-2", "review", "--summary", "done"],
            &left[..],
        ]
        .concat(),
    );
    demo.text(&["follow-up", "file", "2"]);

    let review = demo.json(&["sprint", "review", "--print", "--json"]);
    let states = ["open", "filed"].map(Value::from);
    let found = review["follow_ups"].as_array().expect("an array").iter();
    let found: Vec<Value> = found.map(|it| it["state"].clone()).collect();
    assert_eq!(found, states);
    let document = demo.text(&["sprint", "review", "--print"]);
    let section = "## Follow-ups\n\n1 open, 1 dealt with.\n\n- S-2 slow — Completion Report\n";
    assert!(document.contains(section), "{document}");

    let backup = demo.text(&["backup"]);
    let path = demo.project.join("backup.json");
    fs::write(&path, backup).expect("backup");
    let path = path.to_str().expect("utf8");
    let said = demo.text(&["restore", "--from", path, "--as-slug", "copy", "--dry-run"]);
    assert!(said.contains("2 follow-up(s)"), "{said}");
    demo.text(&["restore", "--from", path, "--as-slug", "copy"]);
    let list = ["--board", "copy", "follow-up", "list", "--all", "--json"];
    let copy = demo.json(&list);
    assert_eq!(copy[0]["text"], "slow");
    assert_eq!(copy[1]["filed_as"], "S-3");
}
