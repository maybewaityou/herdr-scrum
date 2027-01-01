//! Importing items and exporting the board.

use std::fs;

use serde_json::Value;

use crate::common::{scrum, scrum_json, scrum_with_path, write_script};

#[test]
fn m4_export_markdown_and_json() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "ready item", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "working item", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-2", "ready", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-2", "in-progress", "--json"],
    );

    let json = scrum_json(&state, &config, &project, &["export", "--format", "json"]);
    assert_eq!(json["board"]["slug"], "demo-project");
    assert_eq!(json["items"].as_array().expect("items").len(), 2);

    let path = temp.path().join("board.md");
    let output = scrum(
        &state,
        &config,
        &project,
        &[
            "export",
            "--format",
            "md",
            "--out",
            path.to_str().expect("path"),
        ],
    );
    assert!(output.status.success(), "export failed: {output:?}");

    let markdown = fs::read_to_string(&path).expect("read export");
    assert!(markdown.contains("# Board: demo-project"), "{markdown}");
    assert!(markdown.contains("## Ready (1)"), "{markdown}");
    assert!(markdown.contains("## In Progress (1)"), "{markdown}");
    assert!(!markdown.contains("## Cancelled"), "{markdown}");
}

#[test]
fn markdown_export_lists_cancelled_items_in_a_last_section() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "done work", "--json"],
    );
    for status in ["ready", "in-progress", "review", "done"] {
        scrum_json(
            &state,
            &config,
            &project,
            &["item", "move", "S-1", status, "--json"],
        );
    }
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "dropped work", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-2", "cancelled", "--json"],
    );

    let markdown = scrum(&state, &config, &project, &["export", "--format", "md"]);
    assert!(markdown.status.success(), "{markdown:?}");
    let text = String::from_utf8_lossy(&markdown.stdout);
    let done = text.find("## Done (1)").expect("Done section");
    let cancelled = text
        .find("## Cancelled (1)")
        .unwrap_or_else(|| panic!("Cancelled section missing:\n{text}"));
    assert!(cancelled > done, "Cancelled must come last:\n{text}");
    let section = &text[cancelled..];
    assert!(section.contains("- **S-2** dropped work"), "{text}");
    assert!(!section.contains("S-1"), "{text}");
}

#[test]
fn m7_import_markdown_checklist() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::write(
        project.join("checklist.md"),
        "- [ ] first task\n- [x] already done\n* [ ] second task\n- not a task\n",
    )
    .expect("checklist");

    let dry = scrum_json(
        &state,
        &config,
        &project,
        &[
            "import",
            "markdown",
            "--from",
            "checklist.md",
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["titles"].as_array().expect("titles").len(), 2);
    assert!(dry["imported"].as_array().expect("imported").is_empty());

    let applied = scrum_json(
        &state,
        &config,
        &project,
        &["import", "markdown", "--from", "checklist.md", "--json"],
    );
    assert_eq!(applied["imported"].as_array().expect("imported").len(), 2);

    let items = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    let titles: Vec<&str> = items
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["title"].as_str().expect("title"))
        .collect();
    assert_eq!(titles, vec!["first task", "second task"]);
}

#[test]
fn m7_import_github_issues_with_a_fake_gh() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    let bin_dir = temp.path().join("bin");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&bin_dir).expect("bin dir");

    let gh = bin_dir.join("gh");
    write_script(
        &gh,
        r#"#!/bin/sh
case "$1 $2" in
  "issue list")
    cat <<'JSON'
[
  {"number":7,"title":"Bug report","body":"Line1\nLine2","labels":[{"name":"bug"},{"name":"ui"}],"url":"https://github.com/demo/repo/issues/7","state":"OPEN"},
  {"number":8,"title":"Feature request","body":"","labels":[],"url":"https://github.com/demo/repo/issues/8","state":"OPEN"}
]
JSON
    ;;
  *) echo "unexpected: $*" >&2; exit 2 ;;
esac
"#,
    );

    let output = scrum_with_path(
        &state,
        &config,
        &project,
        &bin_dir,
        &["import", "github", "--repo", "demo/repo", "--json"],
    );
    assert!(
        output.status.success(),
        "import failed: {output:?}\nstderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let imported: Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(imported["imported"].as_array().expect("imported").len(), 2);

    let items = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    let bug = items
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["title"] == "Bug report")
        .expect("bug item");
    assert_eq!(bug["kind"], "bug");
    assert_eq!(bug["external_ref"], "github:demo/repo#7");
    assert_eq!(bug["labels"][0], "bug");
    let description = bug["description"].as_str().expect("description");
    assert!(description.contains("untrusted external text"));
    assert!(description.contains("Line1"));

    let output = scrum_with_path(
        &state,
        &config,
        &project,
        &bin_dir,
        &["import", "github", "--repo", "demo/repo", "--json"],
    );
    let second: Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(second["imported"].as_array().expect("imported").len(), 0);
    assert_eq!(second["skipped"].as_array().expect("skipped").len(), 2);
}

#[test]
fn m7_export_csv_html_and_events() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "<tag> & \"quoted\", now", "--json"],
    );

    let csv = scrum(&state, &config, &project, &["export", "--format", "csv"]);
    assert!(csv.status.success());
    let stdout = String::from_utf8_lossy(&csv.stdout);
    assert!(stdout.contains("key,kind,title,status"), "stdout: {stdout}");
    assert!(
        stdout.contains("\"<tag> & \"\"quoted\"\", now\""),
        "stdout: {stdout}"
    );

    let html = scrum(&state, &config, &project, &["export", "--format", "html"]);
    assert!(html.status.success());
    let stdout = String::from_utf8_lossy(&html.stdout);
    assert!(stdout.contains("<!doctype html>"));
    assert!(stdout.contains("&lt;tag&gt; &amp; &quot;quoted&quot;"));

    let json = scrum_json(
        &state,
        &config,
        &project,
        &["export", "--format", "json", "--include-events"],
    );
    assert!(json["events"]["S-1"].as_array().is_some());
}
