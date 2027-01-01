//! Boards and backlog items: moves, edits, blocks, dependencies, hierarchy,
//! archiving, ranking, due dates and transfers.

use std::fs;

use serde_json::Value;

use crate::common::{herdr_scrum, scrum, scrum_json, write_script};

#[test]
fn boards_rename_updates_only_the_display_name() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    // The first board-scoped command creates the board from the project dir.
    scrum_json(&state, &config, &project, &["item", "list", "--json"]);

    let renamed = scrum_json(
        &state,
        &config,
        &project,
        &["boards", "rename", "我的新项目", "--json"],
    );
    assert_eq!(renamed["name"], "我的新项目");
    assert_eq!(renamed["slug"], "demo-project");

    let boards = scrum_json(&state, &config, &project, &["boards", "--json"]);
    assert!(
        boards
            .as_array()
            .expect("boards array")
            .iter()
            .any(|board| board["name"] == "我的新项目")
    );
}

#[test]
fn rejects_skipping_ready() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "story", "--json"],
    );

    let output = scrum(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "in-progress"],
    );
    assert!(!output.status.success(), "move should fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cannot move"), "stderr: {stderr}");
}

#[test]
fn m3_block_and_unblock_cli() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "block me", "--json"],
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
        &["item", "move", "S-1", "in-progress", "--json"],
    );

    let blocked = scrum_json(
        &state,
        &config,
        &project,
        &["item", "block", "S-1", "--reason", "need API key", "--json"],
    );
    assert_eq!(blocked["status"], "blocked");
    assert_eq!(blocked["blocked_by"], "human");

    let unblocked = scrum_json(
        &state,
        &config,
        &project,
        &["item", "unblock", "S-1", "--json"],
    );
    assert_eq!(unblocked["status"], "in_progress");
    assert!(unblocked["blocked_by"].is_null());
}

#[test]
fn m4_item_edit_flags_and_editor() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "original", "--json"],
    );

    let edited = scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "edit",
            "S-1",
            "--title",
            "new title",
            "--kind",
            "bug",
            "--points",
            "5",
            "--priority",
            "1",
            "--desc",
            "new desc",
            "--accept",
            "new accept",
            "--label",
            "a",
            "--label",
            "b",
            "--json",
        ],
    );
    assert_eq!(edited["title"], "new title");
    assert_eq!(edited["kind"], "bug");
    assert_eq!(edited["priority"], 1);
    assert_eq!(edited["points"], 5);
    assert_eq!(edited["description"], "new desc");
    assert_eq!(edited["acceptance"], "new accept");
    assert_eq!(edited["labels"][0], "a");
    assert_eq!(edited["labels"][1], "b");

    let editor = temp.path().join("editor.sh");
    write_script(
        &editor,
        r#"#!/bin/sh
cat > "$1" <<'EOF'
title: Edited by editor
kind: spike
priority: 1
points: 8
labels: edited

# Description
Edited description.

# Acceptance
Edited acceptance.
EOF
"#,
    );

    let output = herdr_scrum()
        .args(["item", "edit", "S-1", "--json"])
        .current_dir(&project)
        .env("HERDR_PLUGIN_STATE_DIR", &state)
        .env("HERDR_PLUGIN_CONFIG_DIR", &config)
        .env("EDITOR", &editor)
        .env_remove("VISUAL")
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
        .output()
        .expect("run edit");

    assert!(output.status.success(), "edit failed: {output:?}");
    let edited: Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(edited["title"], "Edited by editor");
    assert_eq!(edited["kind"], "spike");
    assert_eq!(edited["priority"], 1);
    assert_eq!(edited["points"], 8);
    assert_eq!(edited["labels"][0], "edited");
    assert_eq!(edited["description"], "Edited description.");
    assert_eq!(edited["acceptance"], "Edited acceptance.");
}

/// The database and JSON keep the names of the kinds that scripts know, whatever the board
/// calls them.
#[test]
fn a_kind_is_stored_under_its_own_name() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (state, config) = (temp.path().join("state"), temp.path().join("config"));
    let project = temp.path().join("demo");
    fs::create_dir(&project).expect("project");
    let run = |args: &[&str]| scrum_json(&state, &config, &project, &[args, &["--json"]].concat());

    let kinds = [
        ("story", "story"),
        ("task", "task"),
        ("bug", "bug"),
        ("infra", "infra"),
        ("spike", "spike"),
        ("improvement", "improvement"),
        ("feature", "story"),
        ("fix", "bug"),
    ];
    for (given, stored) in kinds {
        let created = run(&["item", "new", given, "--kind", given]);
        assert_eq!(created["kind"], stored, "{given}");
        let edited = run(&["item", "edit", "S-1", "--kind", given]);
        assert_eq!(edited["kind"], stored, "{given}");
    }
    let items = serde_json::json!(kinds.map(|(kind, _)| serde_json::json!({
        "title": format!("planned {kind}"), "kind": kind,
    })));
    let plan = serde_json::json!({ "items": items }).to_string();
    fs::write(project.join("plan.json"), plan).expect("plan");
    run(&["plan", "--from", "plan.json"]);

    // The last edit has made S-1 a bug.
    let mut expected: Vec<_> = kinds
        .map(|(given, stored)| (given.to_string(), stored))
        .into();
    expected[0].1 = "bug";
    expected.extend(kinds.map(|(given, stored)| (format!("planned {given}"), stored)));
    let listed = run(&["item", "list"]);
    let listed = listed.as_array().expect("items");
    let mut stored: Vec<_> = listed
        .iter()
        .map(|item| {
            let text = |field: &str| item[field].as_str().expect("text");
            (text("title").to_string(), text("kind"))
        })
        .collect();
    expected.sort();
    stored.sort();
    assert_eq!(stored, expected);

    let count = |kind: &str| {
        let listed = run(&["item", "list", "--kind", kind]);
        listed.as_array().expect("items").len()
    };
    assert_eq!(count("infra"), 2);
    assert_eq!((count("fix"), count("bug")), (5, 5));
    assert_eq!((count("feature"), count("story")), (3, 3));
}

#[test]
fn the_help_names_the_other_words_for_a_kind() {
    for command in ["new", "edit", "list"] {
        let output = herdr_scrum().args(["item", command, "--help"]).output();
        let help = String::from_utf8(output.expect("run").stdout).expect("utf-8");
        let has = |text: &str| assert!(help.contains(text), "{text}: {help}");
        has("`feature` is the same as `story`, and `fix` as `bug`");
        has("[possible values: story, task, bug, infra, spike, improvement]");
    }
}

/// The help of `--ready` says what makes a Ready item claimable here: archived blockers do
/// not hold it up, and only another machine's assignment does.
#[test]
fn the_help_of_item_list_names_archived_blockers_and_another_machine() {
    let output = herdr_scrum()
        .args(["item", "list", "--help"])
        .output()
        .expect("run");
    let help = String::from_utf8(output.stdout).expect("utf-8");
    assert!(help.contains("Done, Cancelled or archived"), "{help}");
    assert!(help.contains("assigned to another machine"), "{help}");
}

#[test]
fn the_help_of_item_list_says_text_matches_labels_too() {
    let output = herdr_scrum()
        .args(["item", "list", "--help"])
        .output()
        .expect("run");
    let help = String::from_utf8(output.stdout).expect("utf-8");
    assert!(
        help.contains("acceptance, external ref or labels"),
        "{help}"
    );
}

#[test]
fn external_ref_round_trips_through_new_and_edit() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");

    let created = scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "new",
            "linked",
            "--external-ref",
            "github:o/r#7",
            "--json",
        ],
    );
    assert_eq!(created["external_ref"], "github:o/r#7");

    let edited = scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "edit",
            "S-1",
            "--external-ref",
            "linear:ABC-1",
            "--json",
        ],
    );
    assert_eq!(edited["external_ref"], "linear:ABC-1");

    let cleared = scrum_json(
        &state,
        &config,
        &project,
        &["item", "edit", "S-1", "--clear-external-ref", "--json"],
    );
    assert!(cleared["external_ref"].is_null());
}

#[test]
fn m7_item_dependencies_guard_in_progress() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "first", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "second", "--json"],
    );
    for key in ["S-1", "S-2"] {
        scrum_json(
            &state,
            &config,
            &project,
            &["item", "move", key, "ready", "--json"],
        );
    }

    let added = scrum_json(
        &state,
        &config,
        &project,
        &["item", "depend", "S-2", "--on", "S-1", "--json"],
    );
    assert_eq!(added["key"], "S-2");
    assert_eq!(added["depends_on"], "S-1");
    assert_eq!(added["added"], true);

    let blocked = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-2", "--json"],
    );
    assert_eq!(blocked["dependencies"]["blocked_by"][0], "S-1");
    let blocker = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(blocker["dependencies"]["blocks"][0], "S-2");

    let ready = scrum_json(
        &state,
        &config,
        &project,
        &["item", "list", "--ready", "--json"],
    );
    let keys: Vec<&str> = ready
        .as_array()
        .expect("ready items")
        .iter()
        .map(|item| item["key"].as_str().expect("key"))
        .collect();
    assert_eq!(keys, vec!["S-1"], "S-2 waits on S-1");

    let refused = scrum(
        &state,
        &config,
        &project,
        &["item", "move", "S-2", "in-progress"],
    );
    assert!(!refused.status.success(), "open blockers must refuse");
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("blocked by S-1"), "stderr: {stderr}");

    let forced = scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-2", "in-progress", "--force", "--json"],
    );
    assert_eq!(forced["status"], "in_progress");

    let removed = scrum_json(
        &state,
        &config,
        &project,
        &["item", "undepend", "S-2", "--on", "S-1", "--json"],
    );
    assert_eq!(removed["added"], false);
    let blocked = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-2", "--json"],
    );
    assert!(
        blocked["dependencies"]["blocked_by"]
            .as_array()
            .expect("array")
            .is_empty()
    );
}

#[test]
fn m7_archive_hides_items_until_unarchived() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "old work", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );

    let archived = scrum_json(
        &state,
        &config,
        &project,
        &["item", "archive", "S-1", "--json"],
    );
    assert!(archived["archived_at"].as_str().is_some());

    let visible = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    assert!(visible.as_array().expect("items").is_empty());
    let ready = scrum_json(
        &state,
        &config,
        &project,
        &["item", "list", "--ready", "--json"],
    );
    assert!(ready.as_array().expect("ready").is_empty());

    let all = scrum_json(
        &state,
        &config,
        &project,
        &["item", "list", "--include-archived", "--json"],
    );
    assert_eq!(all.as_array().expect("items").len(), 1);

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert!(shown["item"]["archived_at"].as_str().is_some());

    let backup = scrum_json(
        &state,
        &config,
        &project,
        &["backup", "--out", "backup.json", "--json"],
    );
    assert!(
        backup["items"][0]["archived_at"].as_str().is_some(),
        "backups keep archived items"
    );

    let unarchived = scrum_json(
        &state,
        &config,
        &project,
        &["item", "unarchive", "S-1", "--json"],
    );
    assert!(unarchived["archived_at"].is_null());
    let visible = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    assert_eq!(visible.as_array().expect("items").len(), 1);
}

#[test]
fn m7_archived_board_is_excluded_from_repo_resolution() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "on a board", "--json"],
    );

    let archived = scrum_json(
        &state,
        &config,
        &project,
        &["boards", "archive", "demo-project", "--json"],
    );
    assert!(archived["archived_at"].as_str().is_some());

    let active = scrum_json(&state, &config, &project, &["boards", "--json"]);
    assert!(active.as_array().expect("boards").is_empty());

    let archived_list = scrum_json(
        &state,
        &config,
        &project,
        &["boards", "--archived", "--json"],
    );
    assert_eq!(
        archived_list.as_array().expect("boards")[0]["slug"],
        "demo-project"
    );

    let denied = scrum(&state, &config, &project, &["item", "list"]);
    assert!(
        !denied.status.success(),
        "repo lookup must skip archived boards"
    );
    let stderr = String::from_utf8_lossy(&denied.stderr);
    assert!(stderr.contains("archived"), "stderr: {stderr}");

    // An explicit --board still reaches the archived board.
    let explicit = scrum_json(
        &state,
        &config,
        &project,
        &["--board", "demo-project", "item", "list", "--json"],
    );
    assert_eq!(explicit.as_array().expect("items").len(), 1);

    scrum_json(
        &state,
        &config,
        &project,
        &["boards", "unarchive", "demo-project", "--json"],
    );
    let visible = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    assert_eq!(visible.as_array().expect("items").len(), 1);
}

#[test]
fn m7_bulk_move_filters_and_rank() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "new",
            "bug one",
            "--kind",
            "bug",
            "--priority",
            "1",
            "--label",
            "ui",
            "--json",
        ],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "new",
            "task two",
            "--priority",
            "2",
            "--label",
            "api",
            "--json",
        ],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "new",
            "story three",
            "--priority",
            "2",
            "--desc",
            "needs pagination",
            "--json",
        ],
    );

    let moved = scrum_json(
        &state,
        &config,
        &project,
        &[
            "item", "move", "--to", "ready", "--key", "S-1", "--key", "S-2", "--key", "S-3",
            "--json",
        ],
    );
    let moved_items = moved.as_array().expect("moved");
    assert_eq!(moved_items.len(), 3);
    assert!(moved_items.iter().all(|item| item["status"] == "ready"));

    let by_kind = scrum_json(
        &state,
        &config,
        &project,
        &["item", "list", "--kind", "bug", "--json"],
    );
    assert_eq!(by_kind.as_array().expect("items")[0]["key"], "S-1");

    let by_label = scrum_json(
        &state,
        &config,
        &project,
        &["item", "list", "--label", "api", "--json"],
    );
    let keys: Vec<&str> = by_label
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["key"].as_str().expect("key"))
        .collect();
    assert_eq!(keys, vec!["S-2"]);

    let by_priority = scrum_json(
        &state,
        &config,
        &project,
        &["item", "list", "--priority", "2", "--json"],
    );
    assert_eq!(by_priority.as_array().expect("items").len(), 2);

    let by_text = scrum_json(
        &state,
        &config,
        &project,
        &["item", "list", "--text", "pagination", "--json"],
    );
    assert_eq!(by_text.as_array().expect("items")[0]["key"], "S-3");

    let limited = scrum_json(
        &state,
        &config,
        &project,
        &["item", "list", "--priority", "2", "--limit", "1", "--json"],
    );
    assert_eq!(limited.as_array().expect("items").len(), 1);

    let ranked = scrum_json(
        &state,
        &config,
        &project,
        &["item", "rank", "S-3", "--top", "--json"],
    );
    assert_eq!(ranked["rank"], 0);
    let ordered = scrum_json(
        &state,
        &config,
        &project,
        &["item", "list", "--priority", "2", "--json"],
    );
    let keys: Vec<&str> = ordered
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["key"].as_str().expect("key"))
        .collect();
    assert_eq!(keys, vec!["S-3", "S-2"]);
}

#[test]
fn m7_item_parent_hierarchy() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "epic", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "child", "--parent", "S-1", "--json"],
    );

    let child = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-2", "--json"],
    );
    assert_eq!(child["hierarchy"]["parent"], "S-1");
    let parent = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(parent["hierarchy"]["children"][0], "S-2");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "edit", "S-2", "--clear-parent", "--json"],
    );
    let child = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-2", "--json"],
    );
    assert!(child["hierarchy"]["parent"].is_null());

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "edit", "S-2", "--parent", "S-1", "--json"],
    );
    let cycle = scrum(
        &state,
        &config,
        &project,
        &["item", "edit", "S-1", "--parent", "S-2"],
    );
    assert!(!cycle.status.success(), "cycle must be rejected");
    let stderr = String::from_utf8_lossy(&cycle.stderr);
    assert!(stderr.contains("cycle"), "stderr: {stderr}");

    let self_parent = scrum(
        &state,
        &config,
        &project,
        &["item", "edit", "S-1", "--parent", "S-1"],
    );
    assert!(!self_parent.status.success());

    let before = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    let before_count = before.as_array().expect("items").len();
    let unknown = scrum(
        &state,
        &config,
        &project,
        &["item", "new", "orphan", "--parent", "S-99"],
    );
    assert!(!unknown.status.success(), "unknown parent must fail");
    let after = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    assert_eq!(
        after.as_array().expect("items").len(),
        before_count,
        "a bad parent must not create the item"
    );
}

#[test]
fn m7_due_dates_and_time_tracking() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    let created = scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "new",
            "timed",
            "--due",
            "2020-01-01",
            "--estimate",
            "90",
            "--spent",
            "30",
            "--json",
        ],
    );
    assert_eq!(created["due_on"], "2020-01-01");
    assert_eq!(created["estimate_minutes"], 90);
    assert_eq!(created["spent_minutes"], 30);

    let overdue = scrum_json(
        &state,
        &config,
        &project,
        &["item", "list", "--overdue", "--json"],
    );
    assert_eq!(overdue.as_array().expect("items")[0]["key"], "S-1");

    let edited = scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "edit",
            "S-1",
            "--due",
            "2099-01-01",
            "--estimate",
            "120",
            "--spent",
            "60",
            "--json",
        ],
    );
    assert_eq!(edited["due_on"], "2099-01-01");
    assert_eq!(edited["estimate_minutes"], 120);
    assert_eq!(edited["spent_minutes"], 60);

    let overdue = scrum_json(
        &state,
        &config,
        &project,
        &["item", "list", "--overdue", "--json"],
    );
    assert!(overdue.as_array().expect("items").is_empty());

    let cleared = scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "edit",
            "S-1",
            "--clear-due",
            "--clear-estimate",
            "--clear-spent",
            "--json",
        ],
    );
    assert!(cleared["due_on"].is_null());
    assert!(cleared["estimate_minutes"].is_null());
    assert!(cleared["spent_minutes"].is_null());

    let invalid = scrum(
        &state,
        &config,
        &project,
        &["item", "new", "bad", "--due", "tomorrow"],
    );
    assert!(!invalid.status.success(), "invalid due date must fail");
    let invalid_edit = scrum(
        &state,
        &config,
        &project,
        &["item", "edit", "S-1", "--due", "not-a-date"],
    );
    assert!(
        !invalid_edit.status.success(),
        "invalid due date must fail on edit"
    );

    let backup = scrum_json(
        &state,
        &config,
        &project,
        &["backup", "--out", "backup.json", "--json"],
    );
    assert!(backup["items"][0].get("due_on").is_some());
}

#[test]
fn m7_transfer_and_copy_items_between_boards() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project_a = temp.path().join("project-a");
    let project_b = temp.path().join("project-b");
    fs::create_dir_all(&project_a).expect("project a");
    fs::create_dir_all(&project_b).expect("project b");

    // Create the target board first.
    scrum_json(
        &state,
        &config,
        &project_b,
        &["item", "new", "seed", "--json"],
    );

    let created = scrum_json(
        &state,
        &config,
        &project_a,
        &[
            "item",
            "new",
            "moved work",
            "--desc",
            "details",
            "--points",
            "3",
            "--label",
            "api",
            "--due",
            "2099-01-01",
            "--estimate",
            "90",
            "--json",
        ],
    );
    assert_eq!(created["key"], "S-1");

    let moved = scrum_json(
        &state,
        &config,
        &project_a,
        &[
            "item",
            "transfer",
            "S-1",
            "--to-board",
            "project-b",
            "--json",
        ],
    );
    assert_eq!(moved["copy"], false);
    assert_eq!(moved["target_board"], "project-b");
    assert_eq!(moved["item"]["title"], "moved work");

    let source = scrum_json(
        &state,
        &config,
        &project_a,
        &["item", "show", "S-1", "--json"],
    );
    assert!(
        source["item"]["archived_at"].as_str().is_some(),
        "moving archives the source item"
    );

    let target_items = scrum_json(&state, &config, &project_b, &["item", "list", "--json"]);
    let transferred = target_items
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["title"] == "moved work")
        .expect("transferred item");
    assert_eq!(transferred["points"], 3);
    assert_eq!(transferred["labels"][0], "api");
    assert_eq!(transferred["due_on"], "2099-01-01");
    assert_eq!(transferred["estimate_minutes"], 90);
    assert!(transferred["sprint_id"].is_null());

    scrum_json(
        &state,
        &config,
        &project_a,
        &["item", "new", "keep me", "--json"],
    );
    let copied = scrum_json(
        &state,
        &config,
        &project_a,
        &[
            "item",
            "transfer",
            "S-2",
            "--to-board",
            "project-b",
            "--copy",
            "--json",
        ],
    );
    assert_eq!(copied["copy"], true);
    let source = scrum_json(
        &state,
        &config,
        &project_a,
        &["item", "show", "S-2", "--json"],
    );
    assert!(
        source["item"]["archived_at"].is_null(),
        "a copy leaves the source visible"
    );

    let same = scrum(
        &state,
        &config,
        &project_a,
        &["item", "transfer", "S-2", "--to-board", "project-a"],
    );
    assert!(!same.status.success(), "same-board transfer must fail");
    let stderr = String::from_utf8_lossy(&same.stderr);
    assert!(stderr.contains("same"), "stderr: {stderr}");

    scrum_json(
        &state,
        &config,
        &project_a,
        &["boards", "archive", "project-b", "--json"],
    );
    let archived_target = scrum(
        &state,
        &config,
        &project_a,
        &["item", "transfer", "S-2", "--to-board", "project-b"],
    );
    assert!(
        !archived_target.status.success(),
        "archived target must fail"
    );
    let stderr = String::from_utf8_lossy(&archived_target.stderr);
    assert!(stderr.contains("archived"), "stderr: {stderr}");
}

#[test]
fn a_description_and_acceptance_criteria_can_start_with_a_dash() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let run = |args: &[&str]| scrum_json(&state, &config, &project, args);

    let created = run(&[
        "item",
        "new",
        "lists",
        "--desc",
        "- why\n- how",
        "--accept",
        "- fast\n- safe",
        "--json",
    ]);
    assert_eq!(created["description"], "- why\n- how");
    assert_eq!(created["acceptance"], "- fast\n- safe");

    let edited = run(&[
        "item",
        "edit",
        "S-1",
        "--acceptance",
        "-- faster",
        "--description",
        "--why",
        "--json",
    ]);
    assert_eq!(edited["description"], "--why");
    assert_eq!(edited["acceptance"], "-- faster");
}

#[test]
fn overdue_hides_done_and_cancelled_items() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let run = |args: &[&str]| scrum_json(&state, &config, &project, args);

    for title in ["open", "finished", "dropped"] {
        run(&["item", "new", title, "--due", "2020-01-01", "--json"]);
    }
    for status in ["ready", "in-progress", "review", "done"] {
        run(&["item", "move", "S-2", status, "--json"]);
    }
    run(&["item", "move", "S-3", "cancelled", "--json"]);

    let overdue = run(&["item", "list", "--overdue", "--json"]);
    let keys: Vec<&str> = overdue
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["key"].as_str().expect("key"))
        .collect();
    assert_eq!(keys, ["S-1"], "{overdue}");
}

#[test]
fn not_ready_lists_only_backlog_and_ready_items() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "[dor]\nrequire_acceptance = true\n",
    )
    .expect("config");
    let json = |args: &[&str]| scrum_json(&state, &config, &project, args);
    let run = |args: &[&str]| scrum(&state, &config, &project, args);

    for title in ["backlog", "ready", "working", "finished", "dropped"] {
        json(&["item", "new", title, "--json"]);
    }
    assert!(
        run(&["item", "move", "S-2", "ready"]).status.success(),
        "warn keeps the move allowed"
    );
    for status in ["ready", "in-progress"] {
        json(&["item", "move", "S-3", status, "--json"]);
    }
    for status in ["ready", "in-progress", "review", "done"] {
        json(&["item", "move", "S-4", status, "--json"]);
    }
    json(&["item", "move", "S-5", "cancelled", "--json"]);

    let not_ready = json(&["item", "list", "--not-ready", "--json"]);
    let keys: Vec<&str> = not_ready
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["key"].as_str().expect("key"))
        .collect();
    assert_eq!(keys, ["S-1", "S-2"], "{not_ready}");
}

#[test]
fn a_refused_parent_leaves_the_other_edits_unwritten() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let json = |args: &[&str]| scrum_json(&state, &config, &project, args);
    let run = |args: &[&str]| scrum(&state, &config, &project, args);
    json(&["item", "new", "one", "--json"]);
    json(&["item", "new", "two", "--json"]);

    let itself = run(&[
        "item", "edit", "S-1", "--title", "changed", "--parent", "S-1",
    ]);
    assert!(!itself.status.success(), "{itself:?}");
    let stderr = String::from_utf8_lossy(&itself.stderr);
    assert!(stderr.contains("cannot be its own parent"), "{stderr}");
    let shown = json(&["item", "show", "S-1", "--json"]);
    assert_eq!(shown["item"]["title"], "one", "{shown}");
    assert!(shown["hierarchy"]["parent"].is_null(), "{shown}");

    json(&["item", "edit", "S-1", "--parent", "S-2", "--json"]);
    let cycle = run(&[
        "item", "edit", "S-2", "--title", "changed", "--parent", "S-1",
    ]);
    assert!(!cycle.status.success(), "{cycle:?}");
    let stderr = String::from_utf8_lossy(&cycle.stderr);
    assert!(stderr.contains("cycle"), "{stderr}");
    let shown = json(&["item", "show", "S-2", "--json"]);
    assert_eq!(shown["item"]["title"], "two", "{shown}");
    assert!(shown["hierarchy"]["parent"].is_null(), "{shown}");

    json(&["item", "edit", "S-1", "--clear-parent", "--json"]);
    let both = json(&[
        "item", "edit", "S-2", "--title", "child", "--parent", "S-1", "--json",
    ]);
    assert_eq!(both["title"], "child", "{both}");
    let shown = json(&["item", "show", "S-2", "--json"]);
    assert_eq!(shown["hierarchy"]["parent"], "S-1", "{shown}");
    let cleared = json(&[
        "item",
        "edit",
        "S-2",
        "--title",
        "free",
        "--clear-parent",
        "--json",
    ]);
    assert_eq!(cleared["title"], "free", "{cleared}");
    let shown = json(&["item", "show", "S-2", "--json"]);
    assert!(shown["hierarchy"]["parent"].is_null(), "{shown}");
}

#[test]
fn editing_a_field_and_clearing_it_at_once_is_refused() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let json = |args: &[&str]| scrum_json(&state, &config, &project, args);
    let run = |args: &[&str]| scrum(&state, &config, &project, args);

    json(&[
        "item",
        "new",
        "one",
        "--points",
        "3",
        "--desc",
        "about",
        "--accept",
        "done when",
        "--label",
        "backend",
        "--external-ref",
        "github:o/r#1",
        "--json",
    ]);

    let pairs: [(&[&str], &[&str]); 5] = [
        (&["--points", "5"], &["--clear-points"]),
        (&["--desc", "changed"], &["--clear-desc"]),
        (&["--accept", "changed"], &["--clear-accept"]),
        (&["--label", "frontend"], &["--clear-labels"]),
        (
            &["--external-ref", "linear:ABC-1"],
            &["--clear-external-ref"],
        ),
    ];
    for (field, clear) in pairs {
        for (first, second) in [(field, clear), (clear, field)] {
            let args = [&["item", "edit", "S-1"][..], first, second].concat();
            let output = run(&args);
            assert!(!output.status.success(), "{args:?}: {output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains("cannot be used with"), "{args:?}: {stderr}");
        }
    }

    let shown = json(&["item", "show", "S-1", "--json"])["item"].clone();
    assert_eq!(shown["points"], 3);
    assert_eq!(shown["description"], "about");
    assert_eq!(shown["acceptance"], "done when");
    assert_eq!(shown["labels"], serde_json::json!(["backend"]));
    assert_eq!(shown["external_ref"], "github:o/r#1");
}
