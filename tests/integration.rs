use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/herdr")
        .join(name)
}

#[test]
fn doctor_reads_herdr_state_through_a_fake_binary() {
    let temp = tempfile::tempdir().expect("tempdir");
    let script = temp.path().join("herdr");
    let workspace_fixture = fixture("workspace_list.json");
    let agent_fixture = fixture("agent_list.json");

    let script_body = format!(
        "#!/bin/sh\n\
         case \"$1\" in\n\
           --version) echo 'herdr 0.9.5' ;;\n\
           workspace) cat '{}' ;;\n\
           agent) cat '{}' ;;\n\
           *) echo \"unexpected args: $*\" >&2; exit 2 ;;\n\
         esac\n",
        workspace_fixture.display(),
        agent_fixture.display()
    );

    fs::write(&script, script_body).expect("write fake herdr");
    let mut permissions = fs::metadata(&script).expect("stat").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&script, permissions).expect("chmod");

    let config_dir = temp.path().join("config");
    let state_dir = temp.path().join("state");

    let output = Command::new(env!("CARGO_BIN_EXE_herdr-scrum"))
        .arg("doctor")
        .env("HERDR_BIN_PATH", &script)
        .env("HERDR_PLUGIN_CONFIG_DIR", &config_dir)
        .env("HERDR_PLUGIN_STATE_DIR", &state_dir)
        .output()
        .expect("run doctor");

    assert!(output.status.success(), "doctor failed: {output:?}");

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("herdr version: herdr 0.9.5"),
        "stdout: {stdout}"
    );
    assert!(stdout.contains("workspaces: 1"), "stdout: {stdout}");
    assert!(stdout.contains("agents: 1"), "stdout: {stdout}");
}

fn scrum(state: &Path, config: &Path, cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_herdr-scrum"))
        .args(args)
        .current_dir(cwd)
        .env("HERDR_PLUGIN_STATE_DIR", state)
        .env("HERDR_PLUGIN_CONFIG_DIR", config)
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
        .output()
        .expect("run herdr-scrum")
}

fn scrum_json(state: &Path, config: &Path, cwd: &Path, args: &[&str]) -> Value {
    let output = scrum(state, config, cwd, args);
    assert!(
        output.status.success(),
        "command failed: {output:?}\nstderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("valid json")
}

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
