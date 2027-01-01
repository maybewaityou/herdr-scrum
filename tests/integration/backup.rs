//! Backups and restore.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::common::{
    fake_herdr, git_init, item_in_review_with_fake, scrum, scrum_json, write_config,
};

#[test]
fn backup_includes_sprint_history_items_and_events() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "start", "--name", "s1", "--days", "14", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "done task", "--points", "3", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "carried task", "--points", "5", "--json"],
    );

    for status in ["ready", "in-progress", "review", "done"] {
        scrum_json(
            &state,
            &config,
            &project,
            &["item", "move", "S-1", status, "--json"],
        );
    }

    let closed = scrum_json(&state, &config, &project, &["sprint", "close", "--json"]);
    assert_eq!(closed["sprint"]["state"], "closed");

    let backup = scrum_json(&state, &config, &project, &["backup", "--json"]);
    assert_eq!(backup["backup_version"], 1);
    assert_eq!(backup["board"]["slug"], "demo-project");

    let sprints = backup["sprints"].as_array().expect("sprints");
    let sprint = sprints
        .iter()
        .find(|sprint| sprint["name"] == "s1")
        .expect("closed sprint in backup");
    assert_eq!(sprint["state"], "closed");
    assert_eq!(sprint["velocity_points"], 3);

    let items = backup["items"].as_array().expect("items");
    let events = backup["events"].as_object().expect("events map");
    for item in items {
        let key = item["key"].as_str().expect("item key");
        let item_events = events
            .get(key)
            .unwrap_or_else(|| panic!("missing events for {key}"))
            .as_array()
            .expect("events array");
        assert!(!item_events.is_empty(), "no events for {key}");
    }

    let done_events = events["S-1"].as_array().expect("S-1 events");
    assert!(
        done_events
            .iter()
            .any(|event| event["kind"] == "moved" && event["to_status"] == "done"),
        "moves were not recorded: {done_events:?}"
    );

    let carried_events = events["S-2"].as_array().expect("S-2 events");
    assert!(
        carried_events
            .iter()
            .any(|event| event["kind"] == "sprint_closed"),
        "sprint close was not recorded: {carried_events:?}"
    );
}

#[test]
fn backup_round_trips_through_restore() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state_a = temp.path().join("state-a");
    let config_a = temp.path().join("config-a");
    let state_b = temp.path().join("state-b");
    let config_b = temp.path().join("config-b");
    let state_c = temp.path().join("state-c");
    let config_c = temp.path().join("config-c");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let project_path = project.to_str().expect("utf8 project path");
    let backup_path = temp.path().join("a.json");
    let backup_str = backup_path.to_str().expect("utf8 backup path");

    // DB A: a closed sprint with a done item (linked + external_ref) and a
    // carried item, plus the events generated along the way.
    scrum_json(
        &state_a,
        &config_a,
        &project,
        &["sprint", "start", "--name", "s1", "--days", "14", "--json"],
    );
    scrum_json(
        &state_a,
        &config_a,
        &project,
        &[
            "item",
            "new",
            "done task",
            "--points",
            "3",
            "--external-ref",
            "linear:ABC-1",
            "--json",
        ],
    );

    scrum_json(
        &state_a,
        &config_a,
        &project,
        &["item", "new", "carried task", "--points", "5", "--json"],
    );
    for status in ["ready", "in-progress", "review", "done"] {
        scrum_json(
            &state_a,
            &config_a,
            &project,
            &["item", "move", "S-1", status, "--json"],
        );
    }
    // Link the done item after the moves, since moving into Ready clears links.
    scrum_json(
        &state_a,
        &config_a,
        &project,
        &[
            "item",
            "link",
            "S-1",
            "--workspace",
            "w1",
            "--pane",
            "p1",
            "--agent",
            "claude",
            "--json",
        ],
    );
    scrum_json(
        &state_a,
        &config_a,
        &project,
        &["sprint", "close", "--json"],
    );

    let before_items = scrum_json(&state_a, &config_a, &project, &["item", "list", "--json"]);
    let before_show = scrum_json(
        &state_a,
        &config_a,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(before_show["item"]["workspace_id"], "w1");
    assert_eq!(before_show["item"]["pane_id"], "p1");
    assert_eq!(before_show["item"]["agent_name"], "claude");

    let output = scrum(
        &state_a,
        &config_a,
        &project,
        &["backup", "--out", backup_str],
    );
    assert!(output.status.success(), "backup failed: {output:?}");

    // DB B: restore into a fresh board under a new slug and a new repo root.
    let restored = scrum_json(
        &state_b,
        &config_b,
        &project,
        &[
            "restore",
            "--from",
            backup_str,
            "--as-slug",
            "restored",
            "--repo-root",
            project_path,
            "--json",
        ],
    );
    assert_eq!(restored["board"]["slug"], "restored");
    assert_eq!(restored["board"]["repo_root"], project_path);
    assert_eq!(restored["sprints"].as_array().expect("sprints").len(), 1);
    let restored_sprint_id = restored["sprints"][0]["id"].clone();

    let after_items = scrum_json(
        &state_b,
        &config_b,
        &project,
        &["--board", "restored", "item", "list", "--json"],
    );
    let item_by_key = |items: &Value, key: &str| -> Value {
        items
            .as_array()
            .expect("items array")
            .iter()
            .find(|item| item["key"] == key)
            .cloned()
            .unwrap_or_else(|| panic!("missing item {key}"))
    };
    let before_array = before_items.as_array().expect("items");
    let after_array = after_items.as_array().expect("items");
    assert_eq!(after_array.len(), before_array.len());

    let after_done = item_by_key(&after_items, "S-1");
    assert_eq!(after_done["status"], "done");
    assert_eq!(after_done["points"], 3);
    assert_eq!(after_done["external_ref"], "linear:ABC-1");
    assert_eq!(after_done["sprint_id"], restored_sprint_id);
    for field in ["workspace_id", "pane_id", "tab_id", "agent_name"] {
        assert!(
            after_done[field].is_null(),
            "{field} should not be restored: {after_done:?}"
        );
    }

    let after_carried = item_by_key(&after_items, "S-2");
    assert_eq!(after_carried["status"], "backlog");
    assert_eq!(after_carried["points"], 5);
    assert!(after_carried["sprint_id"].is_null());

    let current = scrum_json(
        &state_b,
        &config_b,
        &project,
        &["--board", "restored", "sprint", "current", "--json"],
    );
    assert!(current["sprint"].is_null());

    let after_show = scrum_json(
        &state_b,
        &config_b,
        &project,
        &["--board", "restored", "item", "show", "S-1", "--json"],
    );
    let event_signature = |events: &Value| -> Vec<(String, String, Value, Value, Value)> {
        events
            .as_array()
            .expect("events array")
            .iter()
            .map(|event| {
                (
                    event["kind"].as_str().expect("kind").to_string(),
                    event["at"].as_str().expect("at").to_string(),
                    event["from_status"].clone(),
                    event["to_status"].clone(),
                    event["note"].clone(),
                )
            })
            .collect()
    };
    let before_events = event_signature(&before_show["events"]);
    let after_events = event_signature(&after_show["events"]);
    assert_eq!(after_events, before_events);
    assert!(
        after_events
            .iter()
            .any(|(kind, _, _, to_status, _)| kind == "moved" && to_status == "done")
    );

    // A dry run against a fresh DB validates and writes no board.
    let dry = scrum_json(
        &state_c,
        &config_c,
        &project,
        &[
            "restore",
            "--from",
            backup_str,
            "--as-slug",
            "dry",
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["board_slug"], "dry");
    assert_eq!(dry["sprints"], 1);
    assert_eq!(dry["items"], 2);
    assert!(dry["events"].as_u64().expect("event count") > 0);
    let boards = scrum_json(&state_c, &config_c, &project, &["boards", "--json"]);
    assert!(
        boards.as_array().expect("boards").is_empty(),
        "dry run wrote a board: {boards}"
    );

    // Restoring onto an existing slug is rejected.
    let output = scrum(
        &state_b,
        &config_b,
        &project,
        &["restore", "--from", backup_str, "--as-slug", "restored"],
    );
    assert!(!output.status.success(), "duplicate slug was accepted");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("already exists"),
        "unexpected error: {stderr}"
    );

    // An item that points at a sprint missing from the backup is rejected.
    let broken_path = temp.path().join("broken.json");
    let fixture = serde_json::json!({
        "backup_version": 1,
        "board": { "slug": "source", "name": "Source", "repo_root": null },
        "sprints": [],
        "items": [{
            "id": 1,
            "board_id": 1,
            "key": "S-1",
            "kind": "task",
            "title": "broken",
            "description": null,
            "acceptance": null,
            "status": "backlog",
            "priority": 3,
            "points": null,
            "sprint_id": 99,
            "workspace_id": null,
            "pane_id": null,
            "tab_id": null,
            "agent_name": null,
            "blocked_by": null,
            "labels": [],
            "external_ref": null,
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z",
            "completed_at": null
        }],
        "events": {}
    });
    fs::write(
        &broken_path,
        serde_json::to_string_pretty(&fixture).expect("serialize fixture"),
    )
    .expect("write fixture");
    let output = scrum(
        &state_c,
        &config_c,
        &project,
        &[
            "restore",
            "--from",
            broken_path.to_str().expect("utf8 broken path"),
            "--as-slug",
            "broken",
        ],
    );
    assert!(!output.status.success(), "missing sprint was accepted");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("sprint id 99"),
        "unexpected error: {stderr}"
    );

    // Two sprints sharing an id must be rejected instead of silently remapping.
    let duplicate_path = temp.path().join("duplicate-sprint.json");
    let sprint = serde_json::json!({
        "id": 7,
        "board_id": 1,
        "name": "dup",
        "goal": null,
        "starts_on": "2026-01-01",
        "ends_on": "2026-01-07",
        "state": "closed",
        "velocity_points": null,
        "created_at": "2026-01-01T00:00:00Z",
        "closed_at": "2026-01-07T00:00:00Z"
    });
    let fixture = serde_json::json!({
        "backup_version": 1,
        "board": { "slug": "source", "name": "Source", "repo_root": null },
        "sprints": [sprint.clone(), sprint],
        "items": [{
            "id": 1,
            "board_id": 1,
            "key": "S-1",
            "kind": "task",
            "title": "duplicate sprint",
            "description": null,
            "acceptance": null,
            "status": "backlog",
            "priority": 3,
            "points": null,
            "sprint_id": 7,
            "workspace_id": null,
            "pane_id": null,
            "tab_id": null,
            "agent_name": null,
            "blocked_by": null,
            "labels": [],
            "external_ref": null,
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z",
            "completed_at": null
        }],
        "events": {}
    });
    fs::write(
        &duplicate_path,
        serde_json::to_string_pretty(&fixture).expect("serialize fixture"),
    )
    .expect("write fixture");
    let output = scrum(
        &state_c,
        &config_c,
        &project,
        &[
            "restore",
            "--from",
            duplicate_path.to_str().expect("utf8 duplicate path"),
            "--as-slug",
            "duplicate-sprint",
        ],
    );
    assert!(!output.status.success(), "duplicate sprint id was accepted");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("duplicate sprint id: 7"),
        "unexpected error: {stderr}"
    );
}

#[test]
fn restore_refuses_a_slug_or_item_key_of_another_shape() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (state, config) = (temp.path().join("state"), temp.path().join("config"));
    let project = temp.path().join("demo");
    fs::create_dir(&project).expect("project");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "first", "--json"],
    );
    let backup = scrum_json(&state, &config, &project, &["backup", "--json"]);
    let backup_path = temp.path().join("backup.json");
    fs::write(&backup_path, backup.to_string()).expect("write");
    let backup_path = backup_path.to_str().expect("path");
    let restore_state = temp.path().join("restore-state");
    let restore_config = temp.path().join("restore-config");
    let boards = || {
        scrum_json(
            &restore_state,
            &restore_config,
            &project,
            &["boards", "--json"],
        )
    };
    let restore = |slug: &str, file: &str, dry: bool| {
        let mut args = vec!["restore", "--from", file, "--as-slug", slug];
        if dry {
            args.push("--dry-run");
        }
        scrum(&restore_state, &restore_config, &project, &args)
    };

    for dry in [false, true] {
        let output = restore("Bad_Slug", backup_path, dry);
        assert!(!output.status.success(), "slug accepted: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("Bad_Slug") && stderr.contains("slug"),
            "{stderr}"
        );
        assert!(
            boards().as_array().expect("boards").is_empty(),
            "dry={dry}: the slug was written"
        );
    }

    let mut broken = backup;
    broken["items"][0]["key"] = "bad key".into();
    let broken_path = temp.path().join("broken-key.json");
    fs::write(&broken_path, broken.to_string()).expect("write");
    let broken_path = broken_path.to_str().expect("path");
    for dry in [false, true] {
        let output = restore("restored", broken_path, dry);
        assert!(!output.status.success(), "key accepted: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("bad key") && stderr.contains("item key"),
            "{stderr}"
        );
        assert!(
            boards().as_array().expect("boards").is_empty(),
            "dry={dry}: the item was written"
        );
    }
}

#[test]
fn m7_backup_round_trips_dependencies() {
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
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "depend", "S-2", "--on", "S-1", "--json"],
    );

    let backup = scrum_json(
        &state,
        &config,
        &project,
        &["backup", "--out", "backup.json", "--json"],
    );
    assert_eq!(backup["dependencies"][0]["blocker_key"], "S-1");
    assert_eq!(backup["dependencies"][0]["blocked_key"], "S-2");

    scrum_json(
        &state,
        &config,
        &project,
        &[
            "restore",
            "--from",
            "backup.json",
            "--as-slug",
            "restored",
            "--repo-root",
            project.to_str().expect("path"),
            "--json",
        ],
    );

    let restored = scrum_json(
        &state,
        &config,
        &project,
        &["--board", "restored", "item", "show", "S-2", "--json"],
    );
    assert_eq!(restored["dependencies"]["blocked_by"][0], "S-1");
}

#[test]
fn m7_backup_round_trips_parents() {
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

    let backup = scrum_json(
        &state,
        &config,
        &project,
        &["backup", "--out", "backup.json", "--json"],
    );
    let child = backup["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["key"] == "S-2")
        .expect("child");
    assert!(child["parent_id"].as_i64().is_some());

    scrum_json(
        &state,
        &config,
        &project,
        &[
            "restore",
            "--from",
            "backup.json",
            "--as-slug",
            "restored",
            "--repo-root",
            project.to_str().expect("path"),
            "--json",
        ],
    );

    let restored = scrum_json(
        &state,
        &config,
        &project,
        &["--board", "restored", "item", "show", "S-2", "--json"],
    );
    assert_eq!(restored["hierarchy"]["parent"], "S-1");
    let parent = scrum_json(
        &state,
        &config,
        &project,
        &["--board", "restored", "item", "show", "S-1", "--json"],
    );
    assert_eq!(parent["hierarchy"]["children"][0], "S-2");
}

#[test]
fn backup_round_trips_the_base_branch() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    git_init(&project);
    write_config(&config, "workspace_mode = \"worktree\"\n");
    let (herdr, log) = fake_herdr(temp.path());
    item_in_review_with_fake(&state, &config, &project, &herdr, &log);
    let file = temp.path().join("backup.json");
    let file = file.to_str().expect("path");
    let run = |args: &[&str]| scrum_json(&state, &config, &project, args);

    let backup = run(&["backup", "--out", file, "--json"]);
    run(&["restore", "--from", file, "--as-slug", "restored", "--json"]);

    assert_eq!(backup["items"][0]["base_branch"], "main");
    let restored = run(&["--board", "restored", "item", "show", "S-1", "--json"]);
    assert_eq!(restored["item"]["base_branch"], "main");
}

#[test]
fn backup_round_trips_every_kind() {
    const KINDS: [&str; 6] = ["story", "task", "bug", "infra", "spike", "improvement"];
    let temp = tempfile::tempdir().expect("tempdir");
    let (state, config) = (temp.path().join("state"), temp.path().join("config"));
    let project = temp.path().join("demo");
    fs::create_dir(&project).expect("project");
    let run = |args: &[&str]| scrum_json(&state, &config, &project, &[args, &["--json"]].concat());
    for kind in KINDS {
        run(&["item", "new", kind, "--kind", kind]);
    }

    run(&["backup", "--out", "backup.json"]);
    let restore = ["restore", "--from", "backup.json", "--as-slug", "restored"];
    run(&[&restore[..], &["--repo-root", "elsewhere"]].concat());

    let restored = run(&["--board", "restored", "item", "list"]);
    let restored = restored.as_array().expect("items");
    assert_eq!(restored.len(), KINDS.len());
    for item in restored {
        assert_eq!(item["kind"], item["title"]);
    }
}

/// Put a database of the first version into the state directory.
fn old_database(state: &Path) -> PathBuf {
    fs::create_dir_all(state).expect("state dir");
    let path = state.join("scrum.db");
    rusqlite::Connection::open(&path)
        .and_then(|conn| conn.execute_batch(include_str!("../fixtures/scrum-v1.sql")))
        .expect("old database");
    path
}

fn upgrade_backups(state: &Path) -> Vec<PathBuf> {
    fs::read_dir(state)
        .expect("state dir")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| {
            let name = path.file_name().and_then(|name| name.to_str());
            name.is_some_and(|name| name.starts_with("scrum-v1-") && name.ends_with(".db"))
        })
        .collect()
}

#[test]
fn commands_that_find_an_old_database_back_it_up_once() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    old_database(&state);

    std::thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| {
                let boards = scrum_json(&state, &config, temp.path(), &["boards", "--json"]);
                assert_eq!(boards[0]["slug"], "demo");
            });
        }
    });

    let backups = upgrade_backups(&state);
    assert_eq!(backups.len(), 1, "{backups:?}");
}

#[test]
fn a_command_explains_why_it_did_not_upgrade_the_database() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let database = old_database(&state);
    let before = fs::read(&database).expect("read");
    // A directory in its place keeps the backup from being written.
    fs::create_dir(state.join("scrum.backup.tmp")).expect("obstacle");

    let output = scrum(&state, &config, temp.path(), &["boards", "--json"]);

    assert!(!output.status.success(), "must fail: {output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("the database was not upgraded from schema v1")
            && stderr.contains("could not be backed up"),
        "stderr: {stderr}"
    );
    assert_eq!(fs::read(&database).expect("read"), before);
    assert!(upgrade_backups(&state).is_empty());
}
