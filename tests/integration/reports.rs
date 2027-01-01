//! Standup, badges, snapshots, burndown, aging and impediment reports.

use std::fs;

use crate::common::{fake_herdr, scrum, scrum_json, scrum_json_with_fake, scrum_with_fake};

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
