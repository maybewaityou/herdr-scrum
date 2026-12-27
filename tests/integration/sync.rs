//! `sync`: applying agent status, notifications and automatic backups.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use serde_json::Value;

use crate::common::{fake_herdr, list_agent, scrum_json, scrum_json_with_fake};

#[test]
fn m2_sync_applies_agent_status() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "workspace_mode = \"per-item\"\n",
    )
    .expect("write config");
    let (herdr, log) = fake_herdr(temp.path());

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "sync me", "--json"],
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
        &[
            "item",
            "link",
            "S-1",
            "--workspace",
            "w1",
            "--pane",
            "w1:p1",
            "--agent",
            "reviewer",
            "--json",
        ],
    );

    let changes = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        Some("working"),
        &["sync", "--json"],
    );
    assert_eq!(changes[0]["key"], "S-1");
    assert_eq!(changes[0]["from"], "ready");
    assert_eq!(changes[0]["to"], "in_progress");

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["item"]["status"], "in_progress");

    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        Some("blocked"),
        &["sync", "--json"],
    );
    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["item"]["status"], "blocked");
    assert_eq!(shown["item"]["blocked_by"], "agent");

    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        Some("done"),
        &["sync", "--json"],
    );
    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["item"]["status"], "review");
    assert!(shown["item"]["blocked_by"].is_null());

    let log_text = fs::read_to_string(&log).expect("read fake herdr log");
    assert!(
        log_text.contains("workspace report-metadata"),
        "log: {log_text}"
    );
    assert!(log_text.contains("pane report-metadata"), "log: {log_text}");
}

/// Every board has an S-1, and all boards share one Herdr server.
#[test]
fn an_item_does_not_follow_the_agent_of_another_board() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let (herdr, log) = fake_herdr(temp.path());
    let [web, api] = ["web", "api"].map(|name| {
        let project = temp.path().join(name);
        fs::create_dir_all(&project).expect("project dir");
        for args in [
            &["item", "new", "same number", "--json"][..],
            &["item", "move", "S-1", "ready", "--json"],
        ] {
            scrum_json(&state, &config, &project, args);
        }
        let started = scrum_json_with_fake(
            &state,
            &config,
            &project,
            &herdr,
            &log,
            None,
            &["item", "start", "S-1", "--json"],
        );
        let agent = started["agent_name"].as_str().expect("agent").to_string();
        (project, agent)
    });
    assert_ne!(web.1, api.1);

    // The agent of `web` is gone; the one of `api` has finished its turn.
    list_agent(&log, &api.1, "w5:p1", "done");
    let changes = scrum_json_with_fake(
        &state,
        &config,
        &web.0,
        &herdr,
        &log,
        None,
        &["sync", "--json"],
    );
    assert_eq!(changes, serde_json::json!([]));
}

#[test]
fn rework_is_not_undone_by_the_next_sync() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "workspace_mode = \"per-item\"\n",
    )
    .expect("write config");
    let (herdr, log) = fake_herdr(temp.path());

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "rework", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );

    // Start the item through the normal path: InProgress plus a link, with
    // awaiting_agent_work = 0. (A manual link + move would set the flag and
    // is exactly the rework state this test is trying to reach later.)
    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "start", "S-1", "--agent", "claude", "--json"],
    );

    // The shared fake agent list reports pane w1:p1; point the item there so
    // sync can match it. `item link` does not change the status or the flag.
    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item", "link", "S-1", "--pane", "w1:p1", "--agent", "reviewer", "--json",
        ],
    );

    // Agent finishes once.
    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        Some("done"),
        &["sync", "--json"],
    );
    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["item"]["status"], "review");

    // Human asks for changes.
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "in-progress", "--json"],
    );

    // The next sync must not bounce it back.
    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        Some("done"),
        &["sync", "--json"],
    );
    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["item"]["status"], "in_progress");
}

#[test]
fn m7_sync_runs_the_configured_notification_command() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&config).expect("config dir");
    fs::create_dir_all(&project).expect("project dir");

    let notification_log = temp.path().join("notifications");
    let notifier = temp.path().join("notify.sh");
    fs::write(
        &notifier,
        format!(
            "#!/bin/sh\nprintf '%s|%s\\n' \"$1\" \"$2\" >> '{}'\n",
            notification_log.display()
        ),
    )
    .expect("write notifier");
    let mut permissions = fs::metadata(&notifier).expect("stat").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&notifier, permissions).expect("chmod");
    fs::write(
        config.join("config.toml"),
        format!(
            "[notifications]\nenabled = true\ncommand = \"{}\"\n",
            notifier.display()
        ),
    )
    .expect("write config");

    let (herdr, log) = fake_herdr(temp.path());
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "notify me", "--json"],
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
    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item",
            "link",
            "S-1",
            "--workspace",
            "w1",
            "--pane",
            "w1:p1",
            "--agent",
            "reviewer",
            "--json",
        ],
    );

    let changes = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        Some("done"),
        &["sync", "--json", "--capture"],
    );
    assert_eq!(changes[0]["to"], "review");

    let calls = fs::read_to_string(&notification_log).expect("read notification log");
    assert_eq!(
        calls,
        "herdr-scrum · demo-project|S-1 needs you: agent stopped without a Completion Report\n"
    );

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    let events = shown["events"].as_array().expect("events array");
    assert!(
        events.iter().any(|event| {
            event["kind"] == "agent_output" && event["note"] == "recent output for reviewer"
        }),
        "events: {events:?}"
    );
}

#[test]
fn m7_sync_writes_an_automatic_backup() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&config).expect("config dir");
    fs::create_dir_all(&project).expect("project dir");
    fs::write(
        config.join("config.toml"),
        "[backup]\ndir = \"backups\"\ninterval_hours = 1\nkeep = 2\n",
    )
    .expect("config");
    let (herdr, log) = fake_herdr(temp.path());

    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["sync", "--json"],
    );

    let backup_dir = project.join("backups");
    let files: Vec<PathBuf> = fs::read_dir(&backup_dir)
        .expect("backup dir")
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
        .collect();
    assert_eq!(files.len(), 1, "one backup should be written");
    let text = fs::read_to_string(&files[0]).expect("read backup");
    let value: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(value["backup_version"], 1);

    // The interval has not elapsed, so a second sync must not add a file.
    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["sync", "--json"],
    );
    let count = fs::read_dir(&backup_dir).expect("backup dir").count();
    assert_eq!(count, 1);
}
