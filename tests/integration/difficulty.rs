//! How hard an item is: set, changed and cleared on the command line and by a plan, shown, and
//! kept wherever the item goes.

use std::fs;
use std::path::PathBuf;
use std::process::Output;

use serde_json::{Value, json};
use tempfile::TempDir;

use crate::common::{scrum, scrum_json, scrum_with_stdin};

struct Desk {
    temp: TempDir,
    project: PathBuf,
}

impl Desk {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        let project = temp.path().join("demo-project");
        fs::create_dir_all(&project).expect("project dir");
        Self { temp, project }
    }

    /// One item of each difficulty, S-1 to S-3, and S-4 without any.
    fn with_all() -> Self {
        let desk = Self::new();
        for name in ["easy", "medium", "hard"] {
            let created = desk.json(&["item", "new", name, "--difficulty", name, "--json"]);
            assert_eq!(created["difficulty"], name);
        }
        desk.json(&["item", "new", "bare", "--json"]);
        desk
    }

    fn dirs(&self) -> [PathBuf; 2] {
        ["state", "config"].map(|dir| self.temp.path().join(dir))
    }

    fn output(&self, args: &[&str]) -> Output {
        let [state, config] = self.dirs();
        scrum(&state, &config, &self.project, args)
    }

    fn json(&self, args: &[&str]) -> Value {
        let [state, config] = self.dirs();
        scrum_json(&state, &config, &self.project, args)
    }

    /// What the command prints.
    fn text(&self, args: &[&str]) -> String {
        let output = self.output(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).expect("UTF-8")
    }

    /// Why the command is refused.
    fn refusal(&self, args: &[&str]) -> String {
        let output = self.output(args);
        assert!(!output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stderr).expect("UTF-8")
    }

    /// `plan` with this plan, and the arguments after it.
    fn plan(&self, plan: &Value, args: &[&str]) -> Output {
        let [state, config] = self.dirs();
        let args = [&["plan", "--from", "-"], args].concat();
        scrum_with_stdin(&state, &config, &self.project, &args, &plan.to_string())
    }

    fn difficulty(&self, board: &str, key: &str) -> Value {
        let shown = self.json(&["--board", board, "item", "show", key, "--json"]);
        shown["item"]["difficulty"].clone()
    }

    /// Those of S-1 to S-4.
    fn difficulties(&self, board: &str) -> [Value; 4] {
        ["S-1", "S-2", "S-3", "S-4"].map(|key| self.difficulty(board, key))
    }
}

fn keys(items: &Value) -> Vec<String> {
    let items = items.as_array().expect("a list").iter();
    let keys = items.map(|item| item["key"].as_str().expect("key").to_string());
    keys.collect()
}

fn said(output: &Output) -> String {
    let text = [&output.stdout[..], &output.stderr[..]].concat();
    String::from_utf8(text).expect("UTF-8")
}

#[test]
fn the_command_line_sets_changes_clears_and_shows_it() {
    let desk = Desk::with_all();
    let shown = desk.text(&["item", "show", "S-3"]);
    assert!(shown.contains(" · P3 · - · hard\n"), "{shown}");

    let edit = |args: &[&str]| desk.json(&[&["item", "edit", "S-3"], args, &["--json"]].concat());
    assert_eq!(edit(&["--difficulty", "easy"])["difficulty"], "easy");
    // Whatever else is edited leaves it alone.
    assert_eq!(edit(&["--points", "8"])["difficulty"], "easy");
    let cleared = edit(&["--clear-difficulty"]);
    assert_eq!(cleared.get("difficulty"), None);
    assert_eq!(cleared["points"], 8, "they are not the same");
    let shown = desk.text(&["item", "show", "S-3"]);
    assert!(shown.contains(" · P3 · 8pt\n"), "{shown}");

    for args in [
        &["item", "new", "t", "--difficulty", "tricky"][..],
        &["item", "edit", "S-1", "--difficulty", "tricky"],
        &["item", "list", "--difficulty", "tricky"],
    ] {
        let why = desk.refusal(args);
        assert!(
            why.contains("[possible values: easy, medium, hard]"),
            "{why}"
        );
    }
    let both = ["--difficulty", "hard", "--clear-difficulty"];
    desk.refusal(&[&["item", "edit", "S-1"][..], &both].concat());
    assert_eq!(desk.difficulty("demo-project", "S-1"), "easy");
}

#[test]
fn the_list_shows_it_and_counts_an_item_without_one_as_medium() {
    let desk = Desk::with_all();
    for (difficulty, expected) in [
        ("easy", &["S-1"][..]),
        ("medium", &["S-2", "S-4"]),
        ("hard", &["S-3"]),
    ] {
        let listed = desk.json(&["item", "list", "--difficulty", difficulty, "--json"]);
        assert_eq!(keys(&listed), expected, "{difficulty}");
    }
    let listed = desk.text(&["item", "list"]);
    let row = |line: &str| {
        line.split_whitespace()
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    let rows: Vec<Vec<String>> = listed.lines().map(row).collect();
    let heading = [
        "KEY", "KIND", "STATUS", "PRI", "PTS", "DIFF", "START", "TITLE",
    ];
    assert_eq!(rows[0], heading);
    assert_eq!(
        rows[1],
        ["S-1", "task", "Backlog", "P3", "-", "easy", "easy"]
    );
    assert_eq!(rows[4], ["S-4", "task", "Backlog", "P3", "-", "bare"]);
}

/// Whoever says nothing about it gets the same output as before items could have one.
#[test]
fn without_any_nothing_looks_different() {
    let desk = Desk::new();
    desk.json(&["item", "new", "bare", "--points", "3", "--json"]);
    let listed = desk.text(&["item", "list"]);
    assert_eq!(
        listed,
        "KEY    KIND        STATUS       PRI  PTS    START    TITLE\n\
         S-1    task        Backlog      P3   3pt             bare\n"
    );
    let mut all = String::new();
    for args in [
        &["item", "show", "S-1"][..],
        &["item", "show", "S-1", "--json"],
        &["item", "list", "--json"],
        &["export", "--format", "json"],
        &["export", "--format", "md"],
        &["export", "--format", "csv"],
        &["export", "--format", "html"],
        &["backup"],
    ] {
        all += &desk.text(args);
    }
    let plan = json!({ "items": [{ "title": "more", "points": 2 }] });
    for args in [&["--dry-run"][..], &["--dry-run", "--json"], &[]] {
        all += &said(&desk.plan(&plan, args));
    }
    assert!(all.contains("created 1 item(s)"), "{all}");
    assert!(!all.to_lowercase().contains("diff"), "{all}");
}

#[test]
fn a_plan_sets_changes_and_clears_it() {
    let desk = Desk::with_all();
    let plan = json!({ "goal": "ship it", "items": [
        { "title": "new", "difficulty": "hard" },
        { "title": "new and bare" },
        { "title": "changed", "existing_key": "S-1", "difficulty": "medium" },
        { "title": "kept", "existing_key": "S-2" },
        { "title": "kept as well", "existing_key": "S-3", "difficulty": null },
        { "title": "set", "existing_key": "S-4", "difficulty": "easy" },
    ]});
    let preview = said(&desk.plan(&plan, &["--dry-run"]));
    for row in [
        "PTS   DIFF   TITLE\n",
        "-     hard   new\n",
        "-     -      kept  (reuse S-2)\n",
    ] {
        assert!(preview.contains(row), "{row} in {preview}");
    }
    let preview = desk.plan(&plan, &["--dry-run", "--json"]);
    let preview: Value = serde_json::from_slice(&preview.stdout).expect("json");
    assert_eq!(preview["items"][0]["difficulty"], "hard");
    assert_eq!(preview["items"][1].get("difficulty"), None);
    assert_eq!(
        desk.difficulty("demo-project", "S-1"),
        "easy",
        "nothing is written"
    );

    let planned = desk.plan(&plan, &["--json"]);
    let planned: Value = serde_json::from_slice(&planned.stdout).expect("json");
    assert_eq!(planned["items"][0]["difficulty"], "hard");
    assert_eq!(planned["items"][1].get("difficulty"), None);
    let now = desk.difficulties("demo-project");
    assert_eq!(now, ["medium", "medium", "hard", "easy"].map(Value::from));

    let clear = json!({ "items": [
        { "title": "cleared", "existing_key": "S-3", "difficulty": "none" },
    ]});
    let preview = said(&desk.plan(&clear, &["--mode", "append", "--dry-run"]));
    assert!(
        preview.contains("-     none   cleared  (reuse S-3)\n"),
        "{preview}"
    );
    let cleared = desk.plan(&clear, &["--mode", "append", "--json"]);
    assert!(cleared.status.success(), "{cleared:?}");
    assert_eq!(desk.difficulty("demo-project", "S-3"), Value::Null);
    let shown = desk.json(&["item", "show", "S-3", "--json"]);
    let events = shown["events"].as_array().expect("events").iter();
    let edits = events.filter(|event| event["kind"] == "edited").count();
    assert_eq!(edits, 1, "the plan that kept it has not edited the item");

    let wrong = json!({ "items": [{ "title": "t", "difficulty": "tricky" }] });
    let refused = desk.plan(&wrong, &["--mode", "append"]);
    assert!(!refused.status.success(), "{refused:?}");
    let why = said(&refused);
    let expected = "item 1 has unknown difficulty `tricky`; use one of easy, medium, hard";
    assert!(why.contains(expected), "{why}");
}

#[test]
fn an_export_has_it_and_is_a_plan_for_another_board() {
    let desk = Desk::with_all();
    let csv = desk.text(&["export", "--format", "csv"]);
    let rows: Vec<&str> = csv.lines().collect();
    assert!(rows[0].ends_with(",spent_minutes,difficulty"), "{csv}");
    for (key, end) in [("S-3,", ",,hard"), ("S-4,", ",,")] {
        let has = rows
            .iter()
            .any(|row| row.starts_with(key) && row.ends_with(end));
        assert!(has, "{key} {end} in {csv}");
    }
    let markdown = desk.text(&["export", "--format", "md"]);
    assert!(
        markdown.contains("- **S-3** hard — P3 · hard\n"),
        "{markdown}"
    );
    let html = desk.text(&["export", "--format", "html"]);
    assert!(
        html.contains("<th>Points</th><th>Difficulty</th>"),
        "{html}"
    );
    assert!(html.contains("<td></td><td>hard</td>"), "{html}");

    let exported = desk.json(&["export", "--format", "json"]);
    let other = Desk::new();
    let output = other.plan(&exported, &["--json"]);
    assert!(output.status.success(), "{output:?}");
    let listed = other.json(&["item", "list", "--json"]);
    let listed = listed.as_array().expect("items");
    assert_eq!(listed.len(), 4);
    for item in listed {
        let expected = Some(item["title"].clone()).filter(|title| title != "bare");
        assert_eq!(item.get("difficulty"), expected.as_ref(), "{item}");
    }
}

#[test]
fn it_stays_with_an_item_in_a_backup_and_on_another_board() {
    let desk = Desk::with_all();
    let own = desk.difficulties("demo-project");
    let file = desk.temp.path().join("backup.json");
    let restore = |slug: &str, backup: &Value| {
        fs::write(&file, backup.to_string()).expect("write");
        let file = file.to_str().expect("UTF-8");
        desk.output(&["restore", "--from", file, "--as-slug", slug, "--json"])
    };
    let mut backup = desk.json(&["backup"]);
    let restored = restore("restored", &backup);
    assert!(restored.status.success(), "{restored:?}");
    assert_eq!(desk.difficulties("restored"), own);

    backup["items"][0]["difficulty"] = json!("tricky");
    let refused = restore("wrong", &backup);
    assert!(!refused.status.success(), "{refused:?}");
    assert!(
        said(&refused).contains("`easy`, `medium`, `hard`"),
        "{refused:?}"
    );
    // One from before items could have a difficulty.
    for item in backup["items"].as_array_mut().expect("items") {
        item.as_object_mut().expect("an item").remove("difficulty");
    }
    let restored = restore("old", &backup);
    assert!(restored.status.success(), "{restored:?}");
    assert_eq!(desk.difficulties("old"), [const { Value::Null }; 4]);

    for (key, how) in [("S-1", Some("--copy")), ("S-3", None)] {
        let mut args = vec!["item", "transfer", key, "--to-board", "restored", "--json"];
        args.extend(how);
        desk.json(&args);
    }
    assert_eq!(desk.difficulty("restored", "S-5"), "easy", "copied");
    assert_eq!(desk.difficulty("restored", "S-6"), "hard", "moved");
}

#[test]
fn neither_the_points_nor_the_order_go_by_it() {
    let run = |difficulties: [Option<&str>; 3]| {
        let desk = Desk::new();
        desk.json(&[
            "sprint",
            "start",
            "--name",
            "s",
            "--capacity",
            "9",
            "--json",
        ]);
        for (points, difficulty) in ["3", "5", "1"].into_iter().zip(difficulties) {
            let mut args = vec!["item", "new", points, "--points", points, "--json"];
            args.extend(
                difficulty
                    .into_iter()
                    .flat_map(|name| ["--difficulty", name]),
            );
            desk.json(&args);
        }
        let order = keys(&desk.json(&["item", "list", "--json"]));
        let snapshot = desk.json(&["report", "snapshot", "--json"]);
        let sprint =
            desk.json(&["sprint", "current", "--json"])["sprint"]["capacity_points"].clone();
        (order, snapshot["remaining_points"].clone(), sprint)
    };
    let with = run([Some("hard"), Some("easy"), Some("medium")]);
    assert_eq!(with, run([None; 3]));
    assert_eq!(with.1, 9);
}
