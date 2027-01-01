//! Sprint lifecycle: start, schedule, edit, capacity, close and cancel.

use std::fs;

use crate::common::{fake_herdr, scrum, scrum_json, scrum_json_with_fake, walk_to_review};

#[test]
fn m1_item_and_sprint_lifecycle() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    let sprint = scrum_json(
        &state,
        &config,
        &project,
        &[
            "sprint", "start", "--name", "sprint-1", "--days", "14", "--goal", "ship M1", "--json",
        ],
    );
    assert_eq!(sprint["name"], "sprint-1");
    assert_eq!(sprint["state"], "active");

    let first = scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "first task", "--points", "3", "--json"],
    );
    assert_eq!(first["key"], "S-1");
    assert_eq!(first["sprint_id"], sprint["id"]);

    let second = scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "second task", "--points", "5", "--json"],
    );
    assert_eq!(second["key"], "S-2");
    assert_eq!(second["sprint_id"], sprint["id"]);

    let third = scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "new",
            "backlog task",
            "--sprint",
            "backlog",
            "--json",
        ],
    );
    assert_eq!(third["key"], "S-3");
    assert!(third["sprint_id"].is_null());

    for (arg, expected) in [
        ("ready", "ready"),
        ("in-progress", "in_progress"),
        ("review", "review"),
        ("done", "done"),
    ] {
        let moved = scrum_json(
            &state,
            &config,
            &project,
            &["item", "move", "S-1", arg, "--json"],
        );
        assert_eq!(moved["status"], expected);
    }

    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert_eq!(current["sprint"]["id"], sprint["id"]);
    assert_eq!(current["items"].as_array().expect("items").len(), 2);

    let closed = scrum_json(&state, &config, &project, &["sprint", "close", "--json"]);
    assert_eq!(closed["done_points"], 3);
    assert_eq!(closed["done_count"], 1);
    assert_eq!(closed["carryover_count"], 1);
    assert_eq!(closed["carryover_keys"][0], "S-2");
    assert_eq!(closed["sprint"]["state"], "closed");

    let after = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert!(after["sprint"].is_null());
    assert_eq!(after["last_sprint"]["id"], sprint["id"]);
    assert_eq!(after["last_sprint"]["velocity_points"], 3);

    let items = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    let items = items.as_array().expect("items");
    assert_eq!(items.len(), 3);
    let carried = items
        .iter()
        .find(|item| item["key"] == "S-2")
        .expect("carried item");
    assert_eq!(carried["status"], "backlog");
    assert!(carried["sprint_id"].is_null());
    let untouched = items
        .iter()
        .find(|item| item["key"] == "S-3")
        .expect("backlog item");
    assert_eq!(untouched["status"], "backlog");

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-2", "--json"],
    );
    let events = shown["events"].as_array().expect("events");
    assert!(events.iter().any(|event| event["kind"] == "sprint_closed"));
}

#[test]
fn closing_a_sprint_closes_the_managed_tab_and_clears_badges() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    let (herdr, log) = fake_herdr(temp.path());

    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["sprint", "start", "--name", "s1", "--days", "7", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "tab me", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );
    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "start", "S-1", "--agent", "claude", "--json"],
    );

    let closed = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["sprint", "close", "--json"],
    );
    assert_eq!(closed["carryover_keys"][0], "S-1");

    let log_text = fs::read_to_string(&log).expect("herdr log");
    assert!(
        log_text.contains("tab close w9:t1"),
        "managed tab was not closed:\n{log_text}"
    );
    assert!(
        log_text.contains("--clear-token scrum_status"),
        "pane badges were not cleared:\n{log_text}"
    );
    assert!(
        log_text.contains("scrum_items=0"),
        "workspace summary was not refreshed:\n{log_text}"
    );

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert!(shown["item"]["tab_id"].is_null());
}

#[test]
fn m7_schedule_and_activate_a_planned_sprint() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    let planned = scrum_json(
        &state,
        &config,
        &project,
        &[
            "sprint", "schedule", "--name", "next", "--days", "7", "--goal", "later", "--json",
        ],
    );
    assert_eq!(planned["state"], "planned");
    assert_eq!(planned["name"], "next");
    assert_eq!(planned["goal"], "later");

    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert!(current["sprint"].is_null());
    assert_eq!(current["next_sprint"]["name"], "next");

    let active = scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "start", "--from-planned", "next", "--json"],
    );
    assert_eq!(active["state"], "active");
    assert_eq!(active["name"], "next");
    assert_eq!(active["goal"], "later");

    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert_eq!(current["sprint"]["name"], "next");

    let duplicate = scrum(
        &state,
        &config,
        &project,
        &["sprint", "schedule", "--name", "next"],
    );
    assert!(!duplicate.status.success(), "duplicate names must fail");
    let stderr = String::from_utf8_lossy(&duplicate.stderr);
    assert!(stderr.contains("already exists"), "stderr: {stderr}");

    let mixed = scrum(
        &state,
        &config,
        &project,
        &["sprint", "start", "--from-planned", "next", "--days", "3"],
    );
    assert!(!mixed.status.success(), "mixed start flags must fail");
}

#[test]
fn m7_edit_active_and_planned_sprints() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    let original = scrum_json(
        &state,
        &config,
        &project,
        &[
            "sprint", "start", "--name", "base", "--days", "10", "--goal", "old", "--json",
        ],
    );

    let edited = scrum_json(
        &state,
        &config,
        &project,
        &[
            "sprint", "edit", "--name", "renamed", "--days", "4", "--goal", "new", "--json",
        ],
    );
    assert_eq!(edited["name"], "renamed");
    assert_eq!(edited["goal"], "new");
    assert_eq!(edited["starts_on"], original["starts_on"]);

    let cleared = scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "edit", "--clear-goal", "--json"],
    );
    assert!(cleared["goal"].is_null());

    // Edit a planned sprint by name.
    scrum_json(
        &state,
        &config,
        &project,
        &[
            "sprint", "schedule", "--name", "next", "--days", "5", "--json",
        ],
    );
    let planned = scrum_json(
        &state,
        &config,
        &project,
        &[
            "sprint", "edit", "--sprint", "next", "--name", "next-2", "--days", "3", "--json",
        ],
    );
    assert_eq!(planned["name"], "next-2");
    assert_eq!(planned["state"], "planned");

    let missing = scrum(&state, &config, &project, &["sprint", "edit"]);
    assert!(!missing.status.success(), "no edit flags must fail");
}

#[test]
fn m7_sprint_capacity_and_wip_warnings() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&config).expect("config dir");
    fs::create_dir_all(&project).expect("project dir");
    fs::write(
        config.join("config.toml"),
        "[wip_limits]\nin_progress = 1\n",
    )
    .expect("config");

    let started = scrum_json(
        &state,
        &config,
        &project,
        &[
            "sprint",
            "start",
            "--name",
            "cap",
            "--days",
            "7",
            "--capacity",
            "20",
            "--json",
        ],
    );
    assert_eq!(started["capacity_points"], 20);

    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert_eq!(current["sprint"]["capacity_points"], 20);

    let edited = scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "edit", "--capacity", "12", "--json"],
    );
    assert_eq!(edited["capacity_points"], 12);
    let cleared = scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "edit", "--clear-capacity", "--json"],
    );
    assert!(cleared["capacity_points"].is_null());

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
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "in-progress", "--json"],
    );
    let output = scrum(
        &state,
        &config,
        &project,
        &["item", "move", "S-2", "in-progress", "--json"],
    );
    assert!(
        output.status.success(),
        "move must still succeed: {output:?}"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("WIP limit") && stderr.contains("2 item(s)"),
        "stderr: {stderr}"
    );
}

#[test]
fn cancelled_sprints_return_work_and_stay_out_of_velocity() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "start", "--name", "s1", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "shipped", "--points", "5", "--json"],
    );
    walk_to_review(&state, &config, &project, "S-1");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "done", "--json"],
    );
    scrum_json(&state, &config, &project, &["sprint", "close", "--json"]);

    let started = scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "start", "--name", "s2", "--json"],
    );
    assert_eq!(started["forecast"]["average_points"], 5);
    let text = scrum(&state, &config, &project, &["sprint", "current"]);
    assert!(text.status.success());

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "half done", "--points", "3", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-2", "ready", "--json"],
    );
    let missing = scrum(&state, &config, &project, &["sprint", "cancel"]);
    assert!(!missing.status.success(), "--reason is required");
    let cancelled = scrum_json(
        &state,
        &config,
        &project,
        &[
            "sprint",
            "cancel",
            "--reason",
            "priorities changed",
            "--json",
        ],
    );
    assert_eq!(cancelled["sprint"]["state"], "cancelled");
    assert_eq!(cancelled["sprint"]["cancel_reason"], "priorities changed");
    assert!(cancelled["sprint"]["velocity_points"].is_null());
    assert_eq!(cancelled["carryover_keys"][0], "S-2");

    let velocity = scrum(&state, &config, &project, &["report", "velocity"]);
    let velocity = String::from_utf8_lossy(&velocity.stdout);
    assert!(velocity.contains("| s1 |"), "{velocity}");
    assert!(!velocity.contains("| s2 |"), "{velocity}");
}

#[test]
fn a_sprint_cannot_start_with_an_existing_or_blank_name() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "start", "--name", "s1", "--days", "7", "--json"],
    );
    scrum_json(&state, &config, &project, &["sprint", "close", "--json"]);

    for name in ["s1", " s1 "] {
        let duplicate = scrum(
            &state,
            &config,
            &project,
            &["sprint", "start", "--name", name, "--days", "7"],
        );
        assert!(!duplicate.status.success(), "name {name:?} was accepted");
        let stderr = String::from_utf8_lossy(&duplicate.stderr);
        assert!(stderr.contains("already exists"), "{name:?}: {stderr}");
    }
    let blank = scrum(
        &state,
        &config,
        &project,
        &["sprint", "start", "--name", "   ", "--days", "7"],
    );
    assert!(!blank.status.success(), "a blank name was accepted");
    let stderr = String::from_utf8_lossy(&blank.stderr);
    assert!(stderr.contains("must not be empty"), "{stderr}");

    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert!(current["sprint"].is_null(), "{current}");

    // A plan that starts a new sprint follows the same rule and writes nothing.
    fs::write(
        project.join("plan.json"),
        r#"{"items":[{"title":"work"}]}"#,
    )
    .expect("plan");
    let planned = scrum(
        &state,
        &config,
        &project,
        &["plan", "--from", "plan.json", "--name", "s1"],
    );
    assert!(!planned.status.success(), "the plan reused the name s1");
    let stderr = String::from_utf8_lossy(&planned.stderr);
    assert!(stderr.contains("already exists"), "{stderr}");
    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert!(current["sprint"].is_null(), "{current}");
    let items = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    assert!(items.as_array().expect("items").is_empty(), "{items}");
}
