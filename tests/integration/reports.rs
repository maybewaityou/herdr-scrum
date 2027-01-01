//! Standup, badges, snapshots, burndown, aging and impediment reports.

use std::fs;

use rusqlite::{Connection, params};

use crate::common::{
    fake_herdr, finalize_token_from_log, item_in_review_with_fake, scrum, scrum_json,
    scrum_json_with_fake, scrum_with_fake,
};
use crate::joined_boards::{Machines, json_of};
use crate::screen::Screen;

#[test]
fn m3_standup_reports_sections() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let (herdr, log) = fake_herdr(temp.path());

    // S-1 reached Review (yesterday).
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "reviewed", "--json"],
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
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "review", "--json"],
    );

    // S-2 is in progress (today).
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "working", "--json"],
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

    // S-3 is blocked.
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "blocked", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-3", "ready", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-3", "in-progress", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "block", "S-3", "--reason", "need API key", "--json"],
    );

    let report = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["standup", "--json"],
    );

    assert_eq!(report["yesterday"][0]["key"], "S-1");
    assert_eq!(report["today"][0]["key"], "S-2");
    assert_eq!(report["blockers"][0]["key"], "S-3");
    assert_eq!(
        report["blockers"][0]["note"],
        "blocked by human for 0h: need API key"
    );
    // Worked on here, so no machine is named.
    for section in ["yesterday", "today", "blockers"] {
        let item = &report[section][0];
        assert_eq!(item["machine"], serde_json::Value::Null, "{item}");
        assert!(item.get("machine").is_some(), "{item}");
    }

    let markdown_path = temp.path().join("standup.md");
    let output = scrum_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["standup", "--out", markdown_path.to_str().expect("path")],
    );
    assert!(output.status.success(), "standup failed: {output:?}");
    let markdown = fs::read_to_string(&markdown_path).expect("read standup");
    assert!(markdown.contains("# Standup"), "markdown: {markdown}");
    assert!(markdown.contains("S-1"));
    assert!(!markdown.contains("(on "), "markdown: {markdown}");
}

#[test]
fn m3_badges_and_startup_report_metadata() {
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
        &["item", "new", "badge me", "--json"],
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

    let output = scrum_with_fake(&state, &config, &project, &herdr, &log, None, &["badges"]);
    assert!(output.status.success(), "badges failed: {output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("updated badges"),
        "stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );

    let output = scrum_with_fake(&state, &config, &project, &herdr, &log, None, &["startup"]);
    assert!(output.status.success(), "startup failed: {output:?}");

    let log_text = fs::read_to_string(&log).expect("read fake herdr log");
    assert!(
        log_text.contains("workspace report-metadata"),
        "log: {log_text}"
    );
    assert!(log_text.contains("pane report-metadata"), "log: {log_text}");
}

#[test]
fn m7_report_snapshot_and_burndown() {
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
            "sprint", "start", "--name", "report", "--days", "7", "--json",
        ],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "one", "--points", "5", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "two", "--points", "3", "--json"],
    );
    for status in ["ready", "in-progress", "review", "done"] {
        scrum_json(
            &state,
            &config,
            &project,
            &["item", "move", "S-1", status, "--json"],
        );
    }

    let snapshot = scrum_json(&state, &config, &project, &["report", "snapshot", "--json"]);
    assert_eq!(snapshot["remaining_points"], 3);
    assert_eq!(snapshot["done_points"], 5);
    assert!(snapshot["day"].as_str().is_some());

    let burndown = scrum_json(
        &state,
        &config,
        &project,
        &["report", "burndown", "--format", "json"],
    );
    assert_eq!(burndown["sprint"]["name"], "report");
    assert_eq!(burndown["snapshots"][0]["remaining_points"], 3);
    assert_eq!(burndown["snapshots"][0]["done_points"], 5);

    let markdown = scrum(
        &state,
        &config,
        &project,
        &["report", "burndown", "--sprint", "report"],
    );
    assert!(markdown.status.success(), "burndown failed: {markdown:?}");
    let stdout = String::from_utf8_lossy(&markdown.stdout);
    assert!(stdout.contains("# Burndown · report"), "stdout: {stdout}");
    assert!(stdout.contains("| Day | Remaining | Done |"));
    assert!(stdout.contains("Remaining:"));

    scrum_json(&state, &config, &project, &["sprint", "close", "--json"]);

    let velocity = scrum_json(
        &state,
        &config,
        &project,
        &["report", "velocity", "--format", "json"],
    );
    assert_eq!(velocity["sprints"][0]["name"], "report");
    assert_eq!(velocity["sprints"][0]["committed_points"], 8);
    assert_eq!(velocity["sprints"][0]["velocity_points"], 5);

    let velocity_md = scrum(&state, &config, &project, &["report", "velocity"]);
    let stdout = String::from_utf8_lossy(&velocity_md.stdout);
    assert!(stdout.contains("# Velocity"), "stdout: {stdout}");
    assert!(stdout.contains("| 8 | 5 | 62% |"), "stdout: {stdout}");

    let cycle = scrum_json(
        &state,
        &config,
        &project,
        &["report", "cycle", "--format", "json"],
    );
    assert_eq!(cycle["items"][0]["key"], "S-1");
    assert!(cycle["items"][0]["lead_minutes"].as_i64().is_some());
    assert!(cycle["items"][0]["cycle_minutes"].as_i64().is_some());
    assert_eq!(cycle["summary"]["count"], 1);
}

#[test]
fn aging_and_impediment_reports_read_the_event_log() {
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
        &["item", "new", "slow", "--json"],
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
    scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "block",
            "S-1",
            "--reason",
            "waiting for credentials",
            "--json",
        ],
    );

    let aging = scrum_json(
        &state,
        &config,
        &project,
        &["report", "aging", "--format", "json"],
    );
    assert_eq!(aging["items"][0]["key"], "S-1");
    assert_eq!(aging["items"][0]["status"], "blocked");
    assert_eq!(aging["items"][0]["stale"], false);

    let impediments = scrum_json(
        &state,
        &config,
        &project,
        &[
            "report",
            "impediments",
            "--sprint",
            "s1",
            "--format",
            "json",
        ],
    );
    assert_eq!(impediments["impediments"][0]["key"], "S-1");
    assert_eq!(
        impediments["impediments"][0]["reason"],
        "waiting for credentials"
    );
    assert!(impediments["impediments"][0]["to"].is_null());

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "unblock", "S-1", "--note", "got them", "--json"],
    );
    let markdown = scrum(&state, &config, &project, &["report", "impediments"]);
    let markdown = String::from_utf8_lossy(&markdown.stdout);
    assert!(markdown.contains("got them"), "{markdown}");
    assert!(markdown.contains("0 still open"), "{markdown}");

    scrum(&state, &config, &project, &["report", "snapshot"]);
    let burndown = scrum(&state, &config, &project, &["report", "burndown"]);
    let burndown = String::from_utf8_lossy(&burndown.stdout);
    assert!(burndown.contains("| Scope |"), "{burndown}");
    assert!(burndown.contains("Burnup"), "{burndown}");
}

#[test]
fn report_aging_accepts_only_hours_of_at_least_one() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    for hours in ["0", "-5"] {
        let output = scrum(
            &state,
            &config,
            &project,
            &["report", "aging", "--hours", hours],
        );
        assert!(
            !output.status.success(),
            "--hours {hours} should be refused: {output:?}"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("--hours"), "{hours}: {stderr}");
        assert!(stderr.contains("at least 1"), "{hours}: {stderr}");
        assert!(stderr.contains(hours), "{hours}: {stderr}");
        assert!(!stderr.contains("panicked"), "{hours}: {stderr}");
    }

    let aging = scrum_json(
        &state,
        &config,
        &project,
        &["report", "aging", "--hours", "1", "--format", "json"],
    );
    assert_eq!(aging["threshold_hours"], 1);
}

fn flow_item_id(db: &Connection, key: &str) -> i64 {
    db.query_row("SELECT id FROM item WHERE key = ?1", [key], |row| {
        row.get(0)
    })
    .expect("item id")
}

type FlowEvent<'a> = (
    &'a str,
    &'a str,
    Option<&'a str>,
    Option<&'a str>,
    Option<&'a str>,
);

fn replace_flow_history(db: &Connection, key: &str, events: &[FlowEvent<'_>]) {
    let id = flow_item_id(db, key);
    db.execute("DELETE FROM item_event WHERE item_id = ?1", [id])
        .expect("clear events");
    for (at, kind, from, to, note) in events {
        db.execute(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status, note)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, at, kind, from, to, note],
        )
        .expect("insert event");
    }
}

fn set_flow_item(
    db: &Connection,
    key: &str,
    status: &str,
    completed: Option<&str>,
    machine: Option<&str>,
) {
    let id = flow_item_id(db, key);
    db.execute(
        "UPDATE item SET status = ?2, completed_at = ?3, machine = ?4 WHERE id = ?1",
        params![id, status, completed, machine],
    )
    .expect("update item");
}

#[test]
fn report_flow_lists_stages_machines_and_merge_capacity() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "[machines.mini]\nalias = \"M6 主机\"\n",
    )
    .expect("write config");

    scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "start", "--name", "s1", "--days", "7", "--json"],
    );
    for (title, points) in [
        ("reworked", 3),
        ("queued first", 2),
        ("queued second", 3),
        ("no merge", 1),
        ("cancelled", 5),
        ("working on", 2),
        ("working a while", 2),
    ] {
        scrum_json(
            &state,
            &config,
            &project,
            &[
                "item",
                "new",
                title,
                "--points",
                &points.to_string(),
                "--json",
            ],
        );
    }

    let db = Connection::open(state.join("scrum.db")).expect("database");

    set_flow_item(
        &db,
        "S-1",
        "done",
        Some("2026-12-01T10:00:00Z"),
        Some("mini"),
    );
    replace_flow_history(
        &db,
        "S-1",
        &[
            (
                "2026-12-01T08:00:00Z",
                "moved",
                Some("ready"),
                Some("in_progress"),
                None,
            ),
            (
                "2026-12-01T08:30:00Z",
                "moved",
                Some("in_progress"),
                Some("review"),
                None,
            ),
            (
                "2026-12-01T08:30:00Z",
                "completion_reported",
                None,
                None,
                Some("first"),
            ),
            (
                "2026-12-01T08:31:00Z",
                "agent_waiting",
                None,
                None,
                Some("the Reviewer r is Waiting for Approval"),
            ),
            (
                "2026-12-01T08:34:00Z",
                "agent_wait_over",
                None,
                None,
                Some("the Reviewer r is not waiting any more"),
            ),
            (
                "2026-12-01T08:35:00Z",
                "rework_requested",
                Some("review"),
                Some("in_progress"),
                Some("fix"),
            ),
            (
                "2026-12-01T09:00:00Z",
                "moved",
                Some("in_progress"),
                Some("review"),
                None,
            ),
            (
                "2026-12-01T09:00:00Z",
                "completion_reported",
                None,
                None,
                Some("second"),
            ),
            ("2026-12-01T09:30:00Z", "review_approved", None, None, None),
            (
                "2026-12-01T09:40:00Z",
                "finalize_requested",
                None,
                None,
                None,
            ),
            (
                "2026-12-01T10:00:00Z",
                "finalized",
                Some("review"),
                Some("done"),
                None,
            ),
        ],
    );
    set_flow_item(
        &db,
        "S-2",
        "done",
        Some("2026-12-01T10:20:00Z"),
        Some("air"),
    );
    replace_flow_history(
        &db,
        "S-2",
        &[
            (
                "2026-12-01T08:15:00Z",
                "moved",
                Some("ready"),
                Some("in_progress"),
                None,
            ),
            (
                "2026-12-01T08:45:00Z",
                "moved",
                Some("in_progress"),
                Some("review"),
                None,
            ),
            (
                "2026-12-01T08:45:00Z",
                "completion_reported",
                None,
                None,
                None,
            ),
            ("2026-12-01T09:45:00Z", "review_approved", None, None, None),
            (
                "2026-12-01T09:50:00Z",
                "finalize_queued",
                Some("review"),
                Some("review"),
                Some("1 ahead"),
            ),
            (
                "2026-12-01T10:05:00Z",
                "finalize_requested",
                None,
                None,
                None,
            ),
            (
                "2026-12-01T10:20:00Z",
                "finalized",
                Some("review"),
                Some("done"),
                None,
            ),
        ],
    );
    set_flow_item(
        &db,
        "S-3",
        "done",
        Some("2026-12-01T11:00:00Z"),
        Some("air"),
    );
    replace_flow_history(
        &db,
        "S-3",
        &[
            (
                "2026-12-01T08:20:00Z",
                "moved",
                Some("ready"),
                Some("in_progress"),
                None,
            ),
            (
                "2026-12-01T08:50:00Z",
                "moved",
                Some("in_progress"),
                Some("review"),
                None,
            ),
            (
                "2026-12-01T08:50:00Z",
                "completion_reported",
                None,
                None,
                None,
            ),
            ("2026-12-01T10:05:00Z", "review_approved", None, None, None),
            (
                "2026-12-01T10:10:00Z",
                "finalize_queued",
                Some("review"),
                Some("review"),
                Some("1 ahead"),
            ),
            (
                "2026-12-01T10:25:00Z",
                "finalize_requested",
                None,
                None,
                None,
            ),
            (
                "2026-12-01T11:00:00Z",
                "finalized",
                Some("review"),
                Some("done"),
                None,
            ),
        ],
    );
    set_flow_item(&db, "S-4", "done", Some("2026-12-01T09:50:00Z"), None);
    replace_flow_history(
        &db,
        "S-4",
        &[
            (
                "2026-12-01T08:30:00Z",
                "moved",
                Some("ready"),
                Some("in_progress"),
                None,
            ),
            (
                "2026-12-01T09:10:00Z",
                "moved",
                Some("in_progress"),
                Some("review"),
                None,
            ),
            (
                "2026-12-01T09:10:00Z",
                "completion_reported",
                None,
                None,
                None,
            ),
            ("2026-12-01T09:40:00Z", "review_approved", None, None, None),
            (
                "2026-12-01T09:50:00Z",
                "moved",
                Some("review"),
                Some("done"),
                None,
            ),
        ],
    );
    set_flow_item(&db, "S-5", "cancelled", None, None);
    replace_flow_history(
        &db,
        "S-5",
        &[(
            "2026-12-01T09:00:00Z",
            "moved",
            Some("ready"),
            Some("cancelled"),
            None,
        )],
    );
    set_flow_item(&db, "S-6", "in_progress", None, None);
    replace_flow_history(
        &db,
        "S-6",
        &[(
            "2026-12-01T09:50:00Z",
            "moved",
            Some("ready"),
            Some("in_progress"),
            None,
        )],
    );
    set_flow_item(&db, "S-7", "review", None, None);
    replace_flow_history(
        &db,
        "S-7",
        &[
            (
                "2026-12-01T10:00:00Z",
                "moved",
                Some("ready"),
                Some("in_progress"),
                None,
            ),
            (
                "2026-12-01T10:30:00Z",
                "moved",
                Some("in_progress"),
                Some("review"),
                None,
            ),
        ],
    );
    db.execute(
        "UPDATE item SET base_branch = 'main' WHERE key IN ('S-1', 'S-2', 'S-3')",
        [],
    )
    .expect("merged items have a branch");
    drop(db);

    let flow = scrum_json(
        &state,
        &config,
        &project,
        &["report", "flow", "--sprint", "s1", "--format", "json"],
    );
    assert_eq!(flow["sprint"]["name"], "s1");
    let items = flow["items"].as_array().expect("items");
    assert_eq!(items.len(), 4);
    let item = |key: &str| {
        items
            .iter()
            .find(|item| item["key"] == key)
            .unwrap_or_else(|| panic!("{key}"))
    };
    assert_eq!(items[0]["key"], "S-3");
    let reworked = item("S-1");
    assert_eq!(reworked["development_minutes"], 30);
    assert_eq!(reworked["review_minutes"], 60);
    assert_eq!(reworked["merge_minutes"], 30);
    assert_eq!(reworked["total_minutes"], 120);
    assert_eq!(reworked["reworks"], 1);
    assert_eq!(reworked["machine"], "mini");
    assert_eq!(reworked["machine_alias"], "M6 主机");
    assert_eq!(reworked["points"], 3);
    let no_merge = item("S-4");
    assert_eq!(no_merge["development_minutes"], 40);
    assert_eq!(no_merge["review_minutes"], 30);
    assert!(no_merge["merge_minutes"].is_null());
    assert_eq!(no_merge["total_minutes"], 80);
    assert!(no_merge["machine"].is_null());
    assert!(no_merge["machine_alias"].is_null());
    assert!(items.iter().all(|item| item["key"] != "S-5"));

    let summary = &flow["summary"];
    assert_eq!(summary["completed"], 4);
    assert_eq!(summary["development"]["median_minutes"], 30);
    assert_eq!(summary["development"]["average_minutes"], 32);
    assert_eq!(summary["development"]["longest_minutes"], 40);
    assert_eq!(summary["development"]["longest_key"], "S-4");
    assert_eq!(summary["review"]["median_minutes"], 60);
    assert_eq!(summary["review"]["average_minutes"], 56);
    assert_eq!(summary["review"]["longest_minutes"], 75);
    assert_eq!(summary["review"]["longest_key"], "S-3");
    assert_eq!(summary["merge"]["count"], 3);
    assert_eq!(summary["merge"]["median_minutes"], 35);
    assert_eq!(summary["merge"]["average_minutes"], 40);
    assert_eq!(summary["merge"]["longest_minutes"], 55);
    assert_eq!(summary["merge"]["longest_key"], "S-3");
    assert_eq!(summary["total"]["median_minutes"], 122);
    assert_eq!(summary["total"]["average_minutes"], 121);
    assert_eq!(summary["total"]["longest_minutes"], 160);
    assert_eq!(summary["total"]["longest_key"], "S-3");

    let machines = flow["machines"].as_array().expect("machines");
    assert_eq!(machines.len(), 3);
    let machine = |name: &str| {
        machines
            .iter()
            .find(|machine| machine["machine"] == name)
            .unwrap_or_else(|| panic!("{name}"))
    };
    let mini = machine("mini");
    assert_eq!(mini["machine_alias"], "M6 主机");
    assert_eq!(mini["completed"], 1);
    assert_eq!(mini["development"]["median_minutes"], 30);
    assert_eq!(mini["development"]["average_minutes"], 30);
    assert_eq!(mini["development"]["longest_minutes"], 30);
    assert_eq!(mini["development"]["longest_key"], "S-1");
    assert_eq!(mini["review"]["median_minutes"], 60);
    assert_eq!(mini["review"]["average_minutes"], 60);
    assert_eq!(mini["review"]["longest_minutes"], 60);
    assert_eq!(mini["review"]["longest_key"], "S-1");
    assert_eq!(mini["merge"]["median_minutes"], 30);
    assert_eq!(mini["merge"]["average_minutes"], 30);
    assert_eq!(mini["merge"]["longest_minutes"], 30);
    assert_eq!(mini["merge"]["longest_key"], "S-1");
    assert_eq!(mini["total"]["median_minutes"], 120);
    assert_eq!(mini["total"]["average_minutes"], 120);
    assert_eq!(mini["total"]["longest_minutes"], 120);
    assert_eq!(mini["total"]["longest_key"], "S-1");
    let air = machine("air");
    assert!(air["machine_alias"].is_null());
    assert_eq!(air["completed"], 2);
    assert_eq!(air["development"]["median_minutes"], 30);
    assert_eq!(air["development"]["average_minutes"], 30);
    assert_eq!(air["development"]["longest_minutes"], 30);
    assert_eq!(air["development"]["longest_key"], "S-3");
    assert_eq!(air["review"]["median_minutes"], 67);
    assert_eq!(air["review"]["average_minutes"], 67);
    assert_eq!(air["review"]["longest_minutes"], 75);
    assert_eq!(air["review"]["longest_key"], "S-3");
    assert_eq!(air["merge"]["median_minutes"], 45);
    assert_eq!(air["merge"]["average_minutes"], 45);
    assert_eq!(air["merge"]["longest_minutes"], 55);
    assert_eq!(air["merge"]["longest_key"], "S-3");
    assert_eq!(air["total"]["median_minutes"], 142);
    assert_eq!(air["total"]["average_minutes"], 142);
    assert_eq!(air["total"]["longest_minutes"], 160);
    assert_eq!(air["total"]["longest_key"], "S-3");
    let none = machines
        .iter()
        .find(|machine| machine["machine"].is_null())
        .expect("items without a machine");
    assert_eq!(none["completed"], 1);
    assert_eq!(none["development"]["median_minutes"], 40);
    assert_eq!(none["development"]["longest_minutes"], 40);
    assert_eq!(none["development"]["longest_key"], "S-4");
    assert_eq!(none["review"]["median_minutes"], 30);
    assert_eq!(none["review"]["longest_minutes"], 30);
    assert_eq!(none["merge"]["count"], 0);
    assert!(none["merge"]["median_minutes"].is_null());
    assert!(none["merge"]["longest_minutes"].is_null());

    let capacity = &flow["merge_capacity"];
    assert_eq!(capacity["merges"], 3);
    assert_eq!(capacity["gaps"], 2);
    assert_eq!(capacity["average_gap_minutes"], 30.0);
    assert_eq!(capacity["merges_per_hour"], 2.0);
    assert_eq!(capacity["average_in_progress"], 1.5);

    let markdown = scrum(
        &state,
        &config,
        &project,
        &["report", "flow", "--sprint", "s1"],
    );
    assert!(markdown.status.success(), "flow failed: {markdown:?}");
    let stdout = String::from_utf8_lossy(&markdown.stdout);
    assert!(stdout.contains("# Flow · s1"), "{stdout}");
    assert!(stdout.contains("| Item | Development | Review & rework | Merge & queue | Total | Reworks | Machine | Points |"), "{stdout}");
    assert!(
        stdout.contains("| S-1 | 30m | 1h 0m | 30m | 2h 0m | 1 | M6 主机 | 3 |"),
        "{stdout}"
    );
    assert!(
        stdout.contains("| S-4 | 40m | 30m | - | 1h 20m | 0 | - | 1 |"),
        "{stdout}"
    );
    assert!(!stdout.contains("S-5"), "{stdout}");
    assert!(
        stdout.contains("| Development | 30m | 32m | 40m (S-4) |"),
        "{stdout}"
    );
    assert!(
        stdout.contains("| Review & rework | 1h 0m | 56m | 1h 15m (S-3) |"),
        "{stdout}"
    );
    assert!(
        stdout.contains("| Merge & queue | 35m | 40m | 55m (S-3) |"),
        "{stdout}"
    );
    assert!(
        stdout.contains("| Total | 2h 2m | 2h 1m | 2h 40m (S-3) |"),
        "{stdout}"
    );
    assert!(
        stdout.contains(
            "| M6 主机 | 1 | 30m / 30m / 30m (S-1) | 1h 0m / 1h 0m / 1h 0m (S-1) | \
             30m / 30m / 30m (S-1) | 2h 0m / 2h 0m / 2h 0m (S-1) |"
        ),
        "{stdout}"
    );
    assert!(
        stdout.contains(
            "| air | 2 | 30m / 30m / 30m (S-3) | 1h 7m / 1h 7m / 1h 15m (S-3) | \
             45m / 45m / 55m (S-3) | 2h 22m / 2h 22m / 2h 40m (S-3) |"
        ),
        "{stdout}"
    );
    assert!(
        stdout.contains(
            "| - | 1 | 40m / 40m / 40m (S-4) | 30m / 30m / 30m (S-4) | - / - / - | \
             1h 20m / 1h 20m / 1h 20m (S-4) |"
        ),
        "{stdout}"
    );
    assert!(
        stdout.contains("Each stage cell is median / average / longest with the longest item"),
        "{stdout}"
    );
    assert!(
        stdout.contains("- Average gap between merges: 30m"),
        "{stdout}"
    );
    assert!(stdout.contains("- Merges per hour: 2.0"), "{stdout}");
    assert!(
        stdout.contains("- Average items in progress during that time: 1.5"),
        "{stdout}"
    );

    // Without --sprint it uses the active sprint, which is the same one.
    let default = scrum_json(
        &state,
        &config,
        &project,
        &["report", "flow", "--format", "json"],
    );
    assert_eq!(default["summary"], flow["summary"]);

    // The output options match the other reports: `--format md|json` and `--out`.
    let json_out = temp.path().join("flow.json");
    let output = scrum(
        &state,
        &config,
        &project,
        &[
            "report",
            "flow",
            "--sprint",
            "s1",
            "--format",
            "json",
            "--out",
            json_out.to_str().expect("path"),
        ],
    );
    assert!(output.status.success(), "flow failed: {output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("wrote {}\n", json_out.display())
    );
    let from_file: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&json_out).expect("read flow.json"))
            .expect("json");
    assert_eq!(from_file, flow);

    let md_out = temp.path().join("flow.md");
    let output = scrum(
        &state,
        &config,
        &project,
        &[
            "report",
            "flow",
            "--sprint",
            "s1",
            "--format",
            "md",
            "--out",
            md_out.to_str().expect("path"),
        ],
    );
    assert!(output.status.success(), "flow failed: {output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("wrote {}\n", md_out.display())
    );
    assert_eq!(
        fs::read_to_string(&md_out).expect("read flow.md"),
        stdout.as_ref(),
        "explicit Markdown matches the default"
    );
}

#[test]
fn report_flow_handles_a_sprint_without_completed_items() {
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
            "sprint", "start", "--name", "empty", "--days", "7", "--json",
        ],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "cancelled", "--points", "3", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "cancelled", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "working", "--points", "2", "--json"],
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

    let flow = scrum_json(
        &state,
        &config,
        &project,
        &["report", "flow", "--format", "json"],
    );
    assert_eq!(flow["sprint"]["name"], "empty");
    assert_eq!(flow["items"], serde_json::json!([]));
    assert_eq!(flow["summary"]["completed"], 0);
    for stage in ["development", "review", "merge", "total"] {
        assert_eq!(flow["summary"][stage]["count"], 0, "{stage}");
        assert!(
            flow["summary"][stage]["median_minutes"].is_null(),
            "{stage}"
        );
        assert!(
            flow["summary"][stage]["average_minutes"].is_null(),
            "{stage}"
        );
        assert!(
            flow["summary"][stage]["longest_minutes"].is_null(),
            "{stage}"
        );
    }
    assert_eq!(flow["machines"], serde_json::json!([]));
    assert_eq!(flow["merge_capacity"]["merges"], 0);
    assert_eq!(flow["merge_capacity"]["gaps"], 0);
    assert!(flow["merge_capacity"]["average_gap_minutes"].is_null());
    assert!(flow["merge_capacity"]["merges_per_hour"].is_null());
    assert!(flow["merge_capacity"]["average_in_progress"].is_null());

    let markdown = scrum(&state, &config, &project, &["report", "flow"]);
    assert!(markdown.status.success(), "flow failed: {markdown:?}");
    let stdout = String::from_utf8_lossy(&markdown.stdout);
    assert!(stdout.contains("# Flow · empty"), "{stdout}");
    assert!(
        stdout.contains("_No completed items in this sprint._"),
        "{stdout}"
    );
    assert!(stdout.contains("| Development | - | - | - |"), "{stdout}");
    assert!(stdout.contains("_No completed items._"), "{stdout}");
    assert!(stdout.contains("- Merges: 0"), "{stdout}");
    assert!(
        stdout.contains("- Average gap between merges: -"),
        "{stdout}"
    );
    assert!(stdout.contains("- Merges per hour: -"), "{stdout}");
    assert!(
        stdout.contains("- Average items in progress during that time: -"),
        "{stdout}"
    );
}

#[test]
fn report_flow_excludes_cancelled_and_branchless_finalizes() {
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
    for (title, points) in [("merged", 3), ("cancelled queue", 3), ("branchless", 2)] {
        scrum_json(
            &state,
            &config,
            &project,
            &[
                "item",
                "new",
                title,
                "--points",
                &points.to_string(),
                "--json",
            ],
        );
    }

    let db = Connection::open(state.join("scrum.db")).expect("database");
    set_flow_item(&db, "S-1", "done", Some("2026-12-01T10:00:00Z"), None);
    replace_flow_history(
        &db,
        "S-1",
        &[
            (
                "2026-12-01T09:00:00Z",
                "moved",
                Some("ready"),
                Some("in_progress"),
                None,
            ),
            (
                "2026-12-01T09:30:00Z",
                "moved",
                Some("in_progress"),
                Some("review"),
                None,
            ),
            (
                "2026-12-01T09:30:00Z",
                "completion_reported",
                None,
                None,
                None,
            ),
            ("2026-12-01T09:40:00Z", "review_approved", None, None, None),
            (
                "2026-12-01T09:50:00Z",
                "finalize_requested",
                None,
                None,
                None,
            ),
            (
                "2026-12-01T10:00:00Z",
                "finalized",
                Some("review"),
                Some("done"),
                None,
            ),
        ],
    );
    set_flow_item(&db, "S-2", "done", Some("2026-12-01T10:20:00Z"), None);
    replace_flow_history(
        &db,
        "S-2",
        &[
            (
                "2026-12-01T09:00:00Z",
                "moved",
                Some("ready"),
                Some("in_progress"),
                None,
            ),
            (
                "2026-12-01T09:30:00Z",
                "moved",
                Some("in_progress"),
                Some("review"),
                None,
            ),
            (
                "2026-12-01T09:30:00Z",
                "completion_reported",
                None,
                None,
                None,
            ),
            ("2026-12-01T09:45:00Z", "review_approved", None, None, None),
            (
                "2026-12-01T09:50:00Z",
                "finalize_queued",
                Some("review"),
                Some("review"),
                Some("1 ahead"),
            ),
            (
                "2026-12-01T09:55:00Z",
                "finalize_cancelled",
                Some("review"),
                Some("review"),
                Some("reported again"),
            ),
            (
                "2026-12-01T10:20:00Z",
                "moved",
                Some("review"),
                Some("done"),
                None,
            ),
        ],
    );
    set_flow_item(&db, "S-3", "done", Some("2026-12-01T10:10:00Z"), None);
    replace_flow_history(
        &db,
        "S-3",
        &[
            (
                "2026-12-01T09:00:00Z",
                "moved",
                Some("ready"),
                Some("in_progress"),
                None,
            ),
            (
                "2026-12-01T09:30:00Z",
                "moved",
                Some("in_progress"),
                Some("review"),
                None,
            ),
            (
                "2026-12-01T09:30:00Z",
                "completion_reported",
                None,
                None,
                None,
            ),
            ("2026-12-01T09:45:00Z", "review_approved", None, None, None),
            (
                "2026-12-01T09:55:00Z",
                "finalize_requested",
                None,
                None,
                None,
            ),
            (
                "2026-12-01T10:10:00Z",
                "finalized",
                Some("review"),
                Some("done"),
                None,
            ),
        ],
    );
    db.execute(
        "UPDATE item SET base_branch = 'main' WHERE key IN ('S-1', 'S-2')",
        [],
    )
    .expect("branches of the merged and cancelled items");
    drop(db);

    let flow = scrum_json(
        &state,
        &config,
        &project,
        &["report", "flow", "--sprint", "s1", "--format", "json"],
    );
    let items = flow["items"].as_array().expect("items");
    assert_eq!(items.len(), 3);
    let item = |key: &str| {
        items
            .iter()
            .find(|item| item["key"] == key)
            .unwrap_or_else(|| panic!("{key}"))
    };
    assert_eq!(item("S-1")["merge_minutes"], 20);
    assert!(item("S-2")["merge_minutes"].is_null());
    assert!(item("S-3")["merge_minutes"].is_null());
    assert_eq!(flow["summary"]["merge"]["count"], 1);
    assert_eq!(flow["summary"]["merge"]["median_minutes"], 20);
    assert_eq!(flow["summary"]["merge"]["average_minutes"], 20);
    assert_eq!(flow["summary"]["merge"]["longest_minutes"], 20);
    assert_eq!(flow["summary"]["merge"]["longest_key"], "S-1");
    let capacity = &flow["merge_capacity"];
    assert_eq!(capacity["merges"], 1);
    assert_eq!(capacity["gaps"], 0);
    assert!(capacity["average_gap_minutes"].is_null());
    assert!(capacity["merges_per_hour"].is_null());
    assert!(capacity["average_in_progress"].is_null());

    let markdown = scrum(&state, &config, &project, &["report", "flow"]);
    assert!(markdown.status.success(), "flow failed: {markdown:?}");
    let stdout = String::from_utf8_lossy(&markdown.stdout);
    assert!(
        stdout.contains("| S-1 | 30m | 10m | 20m | 1h 0m | 0 | - | 3 |"),
        "{stdout}"
    );
    assert!(
        stdout.contains("| S-2 | 30m | 15m | - | 1h 20m | 0 | - | 3 |"),
        "{stdout}"
    );
    assert!(
        stdout.contains("| S-3 | 30m | 15m | - | 1h 10m | 0 | - | 2 |"),
        "{stdout}"
    );
    assert!(
        stdout.contains(
            "| - | 3 | 30m / 30m / 30m (S-2) | 15m / 13m / 15m (S-2) | \
             20m / 20m / 20m (S-1) | 1h 10m / 1h 10m / 1h 20m (S-2) |"
        ),
        "{stdout}"
    );
    assert!(stdout.contains("- Merges: 1"), "{stdout}");
    assert!(
        stdout.contains("- Average gap between merges: -"),
        "{stdout}"
    );
    assert!(stdout.contains("- Merges per hour: -"), "{stdout}");
}

#[test]
fn a_finalizer_without_a_branch_is_not_a_merge() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "workspace_mode = \"per-item\"\n[finalize]\nagent = \"claude\"\n",
    )
    .expect("write config");
    let (herdr, log) = fake_herdr(temp.path());
    scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "start", "--name", "s1", "--days", "7", "--json"],
    );
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);
    let moved = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "move", &key, "done", "--json"],
    );
    assert_eq!(moved["status"], "review");
    let token = finalize_token_from_log(&log);
    let finished = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item", "finalize", "finish", &key, "--note", "merged", "--token", &token, "--json",
        ],
    );
    assert_eq!(finished["item"]["status"], "done");

    let flow = scrum_json(
        &state,
        &config,
        &project,
        &["report", "flow", "--format", "json"],
    );
    let items = flow["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    assert!(items[0]["merge_minutes"].is_null());
    assert_eq!(flow["summary"]["merge"]["count"], 0);
    assert_eq!(flow["merge_capacity"]["merges"], 0);
    assert_eq!(flow["merge_capacity"]["gaps"], 0);
    assert!(flow["merge_capacity"]["average_gap_minutes"].is_null());
    assert!(flow["merge_capacity"]["merges_per_hour"].is_null());
}

#[test]
fn the_board_flow_window_shows_the_same_summary_as_the_report() {
    let mut board = Screen::open("[machines.mini]\nalias = \"M6 host\"\n");
    board.wait_to_see("first");
    board.scrum(&["sprint", "start", "--name", "s1", "--days", "7", "--json"]);
    board.scrum(&["item", "new", "second", "--points", "2", "--json"]);
    board.scrum(&["item", "new", "working", "--points", "2", "--json"]);

    let event = |key: &str, at: &str, kind: &str, from: Option<&str>, to: Option<&str>| {
        let from = from.map_or("NULL".to_string(), |value| format!("'{value}'"));
        let to = to.map_or("NULL".to_string(), |value| format!("'{value}'"));
        board.sql(&format!(
            "INSERT INTO item_event (item_id, at, kind, from_status, to_status)
             SELECT id, '{at}', '{kind}', {from}, {to} FROM item WHERE key = '{key}'"
        ));
    };
    let set_item = |key: &str, status: &str, completed: Option<&str>| {
        let completed = completed.map_or("NULL".to_string(), |value| format!("'{value}'"));
        board.sql(&format!(
            "UPDATE item SET sprint_id = (SELECT id FROM sprint WHERE state = 'active'),
                             status = '{status}', completed_at = {completed}, machine = 'mini',
                             base_branch = 'main'
             WHERE key = '{key}'"
        ));
    };

    for key in ["S-1", "S-2", "S-3"] {
        board.sql(&format!(
            "DELETE FROM item_event WHERE item_id = (SELECT id FROM item WHERE key = '{key}')"
        ));
    }
    // S-1 and S-2 are merged one after the other; S-2 waited while S-1 merged.
    set_item("S-1", "done", Some("2026-12-01T10:00:00Z"));
    event(
        "S-1",
        "2026-12-01T09:00:00Z",
        "moved",
        Some("ready"),
        Some("in_progress"),
    );
    event(
        "S-1",
        "2026-12-01T09:30:00Z",
        "moved",
        Some("in_progress"),
        Some("review"),
    );
    event(
        "S-1",
        "2026-12-01T09:30:00Z",
        "completion_reported",
        None,
        None,
    );
    event("S-1", "2026-12-01T09:45:00Z", "review_approved", None, None);
    event(
        "S-1",
        "2026-12-01T09:50:00Z",
        "finalize_requested",
        None,
        None,
    );
    event(
        "S-1",
        "2026-12-01T10:00:00Z",
        "finalized",
        Some("review"),
        Some("done"),
    );

    set_item("S-2", "done", Some("2026-12-01T10:20:00Z"));
    event(
        "S-2",
        "2026-12-01T09:00:00Z",
        "moved",
        Some("ready"),
        Some("in_progress"),
    );
    event(
        "S-2",
        "2026-12-01T09:20:00Z",
        "moved",
        Some("in_progress"),
        Some("review"),
    );
    event(
        "S-2",
        "2026-12-01T09:20:00Z",
        "completion_reported",
        None,
        None,
    );
    event("S-2", "2026-12-01T09:40:00Z", "review_approved", None, None);
    event(
        "S-2",
        "2026-12-01T09:50:00Z",
        "finalize_queued",
        Some("review"),
        Some("review"),
    );
    event(
        "S-2",
        "2026-12-01T10:05:00Z",
        "finalize_requested",
        None,
        None,
    );
    event(
        "S-2",
        "2026-12-01T10:20:00Z",
        "finalized",
        Some("review"),
        Some("done"),
    );

    set_item("S-3", "in_progress", None);
    event(
        "S-3",
        "2026-12-01T09:50:00Z",
        "moved",
        Some("ready"),
        Some("in_progress"),
    );

    let flow = board.scrum(&["report", "flow", "--format", "json"]);
    assert_eq!(flow["summary"]["completed"], 2);
    assert_eq!(flow["summary"]["development"]["median_minutes"], 25);
    assert_eq!(flow["summary"]["development"]["average_minutes"], 25);
    assert_eq!(flow["summary"]["development"]["longest_minutes"], 30);
    assert_eq!(flow["summary"]["development"]["longest_key"], "S-1");
    assert_eq!(flow["summary"]["total"]["median_minutes"], 70);
    assert_eq!(flow["summary"]["total"]["average_minutes"], 70);
    assert_eq!(flow["summary"]["total"]["longest_minutes"], 80);
    assert_eq!(flow["summary"]["total"]["longest_key"], "S-2");
    assert_eq!(flow["merge_capacity"]["average_gap_minutes"], 20.0);
    assert_eq!(flow["merge_capacity"]["merges_per_hour"], 3.0);
    assert_eq!(flow["merge_capacity"]["average_in_progress"], 1.0);
    let machine = &flow["machines"][0];
    assert_eq!(machine["machine_alias"], "M6 host");
    assert_eq!(machine["completed"], 2);
    assert_eq!(machine["development"]["median_minutes"], 25);
    assert_eq!(machine["development"]["longest_minutes"], 30);
    assert_eq!(machine["total"]["median_minutes"], 70);
    assert_eq!(machine["total"]["longest_minutes"], 80);

    board.send("Q");
    board.wait_to_see("Flow · s1");
    for text in [
        "Machine: M6 host · Done: 2",
        "Development",
        "25m",
        "30m (S-1)",
        "17m",
        "20m (S-2)",
        "27m",
        "40m (S-2)",
        "1h 10m",
        "1h 20m (S-2)",
        "Average gap (1 gap(s)): 20m",
        "Merges per hour: 3.0",
        "Average items in progress: 1.0",
    ] {
        board.wait_to_see(text);
    }
    board.send("\x03");
    board.wait_for_the_end();
}

#[test]
fn report_flow_on_a_joined_board_shows_the_aliases_of_the_copy() {
    let machines = Machines::new();
    let Machines { mac, mini, .. } = &machines;
    mac.configure("[machines.mini]\nalias = \"M6 主机\"\n");
    // Its own settings do not count for a joined board.
    mini.configure("[machines.mini]\nalias = \"Local Only\"\n");
    let db = Connection::open(mac.path("state/scrum.db")).expect("mac database");
    set_flow_item(
        &db,
        "S-1",
        "done",
        Some("2026-12-01T10:00:00Z"),
        Some("mini"),
    );
    replace_flow_history(
        &db,
        "S-1",
        &[
            (
                "2026-12-01T09:00:00Z",
                "moved",
                Some("ready"),
                Some("in_progress"),
                None,
            ),
            (
                "2026-12-01T09:30:00Z",
                "moved",
                Some("in_progress"),
                Some("review"),
                None,
            ),
            (
                "2026-12-01T09:30:00Z",
                "completion_reported",
                None,
                None,
                None,
            ),
            ("2026-12-01T09:40:00Z", "review_approved", None, None, None),
            (
                "2026-12-01T09:50:00Z",
                "finalize_requested",
                None,
                None,
                None,
            ),
            (
                "2026-12-01T10:00:00Z",
                "finalized",
                Some("review"),
                Some("done"),
                None,
            ),
        ],
    );
    db.execute(
        "UPDATE item SET points = 3, base_branch = 'main' WHERE key = 'S-1'",
        [],
    )
    .expect("points and branch");
    drop(db);
    let _live = machines.join_in(&mini.path("demo"));

    // The JSON keeps the real machine name and carries the alias of the copy.
    let flow = json_of(mini, &["report", "flow", "--format", "json"]);
    assert_eq!(flow["items"][0]["key"], "S-1");
    assert_eq!(flow["items"][0]["machine"], "mini");
    assert_eq!(flow["items"][0]["machine_alias"], "M6 主机");
    assert_eq!(flow["machines"][0]["machine"], "mini");
    assert_eq!(flow["machines"][0]["machine_alias"], "M6 主机");

    // The Markdown uses the alias like the board, not the settings of this computer.
    let markdown = mini.ok(&["report", "flow"]);
    assert!(
        markdown.contains("| S-1 | 30m | 10m | 20m | 1h 0m | 0 | M6 主机 | 3 |"),
        "{markdown}"
    );
    assert!(
        markdown.contains(
            "| M6 主机 | 1 | 30m / 30m / 30m (S-1) | 10m / 10m / 10m (S-1) | \
             20m / 20m / 20m (S-1) | 1h 0m / 1h 0m / 1h 0m (S-1) |"
        ),
        "{markdown}"
    );
    assert!(!markdown.contains("Local Only"), "{markdown}");

    // The Flow window on the board shows the same alias.
    let mut board = crate::joined_boards::open_board(mini);
    board.wait_to_see("read-only · main machine mac · ");
    board.wait_to_see("second on");
    board.send("Q");
    board.wait_to_see("Flow · s1");
    board.wait_until("the machine of the copy in the Flow window", |shown| {
        shown.contains("Machine: M6") && shown.contains("Done: 1")
    });
    assert!(!board.shown().contains("Local Only"), "{}", board.shown());
    board.send("\x03");
    board.wait_for_the_end();
}

#[test]
fn a_malformed_since_window_is_an_error_not_a_panic() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    for since in ["1天", "中", "1w"] {
        let output = scrum(&state, &config, &project, &["standup", "--since", since]);
        assert!(!output.status.success(), "{since}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("invalid --since") && stderr.contains(since),
            "{since}: {stderr}"
        );
        assert!(!stderr.contains("panicked"), "{since}: {stderr}");
    }
}

#[test]
fn a_negative_or_future_since_window_is_refused_with_examples() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    for since in ["-5h", "-30m", "-2d"] {
        let arg = format!("--since={since}");
        let output = scrum(&state, &config, &project, &["standup", &arg]);
        assert!(!output.status.success(), "{since} accepted: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("invalid --since"), "{since}: {stderr}");
        assert!(stderr.contains(since), "{since}: {stderr}");
        for example in ["24h", "7d", "90m"] {
            assert!(stderr.contains(example), "{since}: {stderr}");
        }
        assert!(!stderr.contains("panicked"), "{since}: {stderr}");
    }

    let future = "2999-01-01T00:00:00Z";
    let arg = format!("--since={future}");
    let output = scrum(&state, &config, &project, &["standup", &arg]);
    assert!(!output.status.success(), "future time accepted: {output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("invalid --since"), "{stderr}");
    assert!(stderr.contains(future), "{stderr}");
    assert!(stderr.contains("24h"), "{stderr}");
    assert!(!stderr.contains("panicked"), "{stderr}");

    let ok = scrum(&state, &config, &project, &["standup", "--since", "24h"]);
    assert!(ok.status.success(), "{ok:?}");
}

#[test]
fn the_standup_heading_names_the_local_date() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    // Pick an offset that puts the local date on another day than UTC now.
    let now = jiff::Timestamp::now();
    let utc_hour = now
        .to_zoned_datetime(jiff::tz::TimeZone::UTC)
        .hour()
        .unsigned_abs();
    let (tz, offset) = if utc_hour >= 10 {
        ("Etc/GMT-14", 14)
    } else {
        ("Etc/GMT+12", -12)
    };
    let expected = now
        .to_zoned_datetime(jiff::tz::TimeZone::fixed(jiff::tz::offset(offset)))
        .date()
        .strftime("%Y-%m-%d")
        .to_string();
    let output = crate::common::herdr_scrum()
        .args(["standup"])
        .current_dir(&project)
        .env("HERDR_PLUGIN_STATE_DIR", &state)
        .env("HERDR_PLUGIN_CONFIG_DIR", &config)
        .env("HERDR_BIN_PATH", "/nonexistent/herdr")
        .env("TZ", tz)
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
        .env_remove("HERDR_PANE_ID")
        .output()
        .expect("run herdr-scrum");
    assert!(output.status.success(), "{output:?}");
    let markdown = String::from_utf8_lossy(&output.stdout);
    assert!(
        markdown.contains(&format!("# Standup — {expected}")),
        "{markdown}"
    );
}
