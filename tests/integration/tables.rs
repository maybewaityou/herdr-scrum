//! The columns of what the CLI prints as text, next to names of any width.

use std::fs;
use std::path::Path;

use crate::common::*;

/// Narrow, wide, both, and wider than the column in every table.
const NAMES: [&str; 4] = [
    "web",
    "我的新项目",
    "api 支付",
    "这个名字比所有表格的列都宽所以后面的内容只好往右让",
];

/// How many terminal columns `text` takes. In these tests, everything that is not
/// ASCII is Chinese.
fn columns(text: &str) -> usize {
    text.chars()
        .map(|it| if it.is_ascii() { 1 } else { 2 })
        .sum()
}

/// Where the last word of a line starts.
fn last_word_at(line: &str) -> usize {
    let (before, _) = line.trim_end().rsplit_once(' ').expect("several words");
    columns(before) + 1
}

/// Check where the last word in the line of each name starts: `gap` columns behind the
/// name, which starts at the column `at` and takes `width` columns, or more if it needs
/// them.
fn assert_aligned(table: &str, at: usize, width: usize, gap: usize) {
    for name in NAMES {
        let named = |line: &&str| line.contains(&format!("{name} "));
        let line = table.lines().find(named);
        let line = line.unwrap_or_else(|| panic!("no {name}:\n{table}"));
        let expected = at + width.max(columns(name)) + gap;
        assert_eq!(last_word_at(line), expected, "{name}:\n{table}");
    }
}

#[test]
fn columns_stay_aligned_next_to_chinese_names() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (state, config) = (temp.path().join("state"), temp.path().join("config"));
    let json = |cwd: &Path, args: &[&str]| scrum_json(&state, &config, cwd, args);
    let print = |cwd: &Path, args: &[&str]| {
        let output = scrum(&state, &config, cwd, args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).expect("utf-8")
    };

    for name in NAMES {
        let project = temp.path().join(name);
        fs::create_dir(&project).expect("project");
        json(&project, &["item", "new", "work", "--json"]);
    }
    let project = temp.path().join(NAMES[0]);
    let boards = print(&project, &["boards"]);
    let heading = boards.lines().next().expect("a heading");
    assert_eq!(last_word_at(heading), 55, "{boards}");
    // The last word is the path, which has a blank in it for one of the names.
    assert_aligned(&boards.replace("/api 支付", "/api"), 30, 24, 1);

    let documents = project.join("docs/requirements");
    fs::create_dir_all(&documents).expect("documents");
    for name in NAMES {
        fs::write(documents.join(format!("{name}.md")), "# Spec").expect("document");
    }
    let listed = print(&project, &["requirements", "list"]);
    assert_aligned(&listed, 0, 32, 1);

    for name in NAMES {
        json(&project, &["sprint", "start", "--name", name, "--json"]);
        json(&project, &["sprint", "close", "--json"]);
        let action = ["retro", "add-action", "--sprint", name, "improve", "--json"];
        json(&project, &action);
    }
    let velocity = print(&project, &["report", "velocity"]);
    let (_, bars) = velocity.split_once("Done:").expect("the bars");
    assert_aligned(bars, 0, 24, 6);
    let actions = print(&project, &["retro", "actions"]);
    assert_aligned(&actions, 20, 20, 1);
}

/// `improvement` is the longest of the kinds.
#[test]
fn the_items_of_a_plan_stay_aligned_next_to_an_improvement() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (state, config) = (temp.path().join("state"), temp.path().join("config"));
    let project = temp.path().join("demo");
    fs::create_dir(&project).expect("project");
    let items = [("improvement", 3), ("bug", 13)].map(|(kind, points)| {
        serde_json::json!({ "kind": kind, "points": points, "title": format!("TITLE of {kind}") })
    });
    let plan = serde_json::json!({ "items": items }).to_string();
    fs::write(project.join("plan.json"), plan).expect("plan");

    let run = ["plan", "--from", "plan.json"];
    for (args, titles) in [(&["--dry-run"][..], 3), (&[], 2)] {
        let output = scrum(&state, &config, &project, &[&run, args].concat());
        assert!(output.status.success(), "{args:?}: {output:?}");
        let printed = String::from_utf8(output.stdout).expect("utf-8");
        let at: Vec<_> = printed.lines().filter_map(|it| it.find("TITLE")).collect();
        assert_eq!(at, vec![at[0]; titles], "{printed}");
    }
}
