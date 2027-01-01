//! `item prompt`: sending messages to a linked agent.

use std::fs;
use std::io::Write;
use std::process::Stdio;

use serde_json::{Value, json};

use crate::common::{
    fake_herdr, herdr_scrum, list_agent, list_agents_as, scrum, scrum_json, scrum_json_with_fake,
    scrum_with_fake,
};

fn agent(name: &str, pane: &str, session: &str) -> Value {
    json!({
        "agent": "claude", "name": name, "pane_id": pane, "agent_status": "idle",
        "agent_session": { "value": session },
    })
}

#[test]
fn m7_prompt_requires_a_linked_agent() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "prompt me", "--json"],
    );
    let output = scrum(
        &state,
        &config,
        &project,
        &["item", "prompt", "S-1", "hello"],
    );
    assert!(
        !output.status.success(),
        "prompt must fail without an agent"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no linked agent"), "stderr: {stderr}");
}

#[test]
fn m7_prompt_reaches_the_linked_agent_and_records_an_event() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let (herdr, log) = fake_herdr(temp.path());

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "prompt me", "--json"],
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
    let shown = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "show", "S-1", "--json"],
    );
    let pane = shown["item"]["pane_id"].as_str().expect("pane");
    list_agent(&log, "scrum-demo-project-s-1", pane, "idle");

    let sent = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item",
            "prompt",
            "S-1",
            "please add tests",
            "--capture",
            "--json",
        ],
    );
    assert_eq!(sent["key"], "S-1");
    assert_eq!(sent["agent"], "scrum-demo-project-s-1");
    assert_eq!(sent["event"], "prompted");
    assert_eq!(sent["preview"], "please add tests");
    assert_eq!(sent["chars"], 16);
    assert_eq!(sent["captured"], "recent output for scrum-demo-project-s-1");

    let log_text = fs::read_to_string(&log).expect("read herdr log");
    assert!(
        log_text.contains("agent prompt scrum-demo-project-s-1 please add tests"),
        "log: {log_text}"
    );

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    let events = shown["events"].as_array().expect("events array");
    assert!(
        events
            .iter()
            .any(|event| { event["kind"] == "prompted" && event["note"] == "please add tests" }),
        "events: {events:?}"
    );
    assert!(
        events.iter().any(|event| {
            event["kind"] == "agent_output"
                && event["note"] == "recent output for scrum-demo-project-s-1"
        }),
        "events: {events:?}"
    );
}

/// The message can be long, and what went wrong must not get lost behind it.
#[test]
fn a_message_that_did_not_arrive_is_not_repeated_in_the_error() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let (herdr, log) = fake_herdr(temp.path());
    let run = |args: &[&str]| scrum_with_fake(&state, &config, &project, &herdr, &log, None, args);
    for args in [
        &["item", "new", "prompt me"][..],
        &["item", "link", "S-1", "--pane", "w1:p1", "--agent", "dev"],
    ] {
        assert!(run(args).status.success(), "{args:?}");
    }
    list_agent(&log, "dev", "w1:p1", "idle");
    let herdr_state = format!("{}.state", log.display());
    fs::write(format!("{herdr_state}/prompt_blocked"), "").expect("block the agent");

    let output = run(&["item", "prompt", "S-1", "please add tests"]);

    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let reason = "cannot send the prompt to dev: agent_blocked: agent is waiting for input";
    assert!(stderr.contains(reason), "stderr: {stderr}");
    assert!(!stderr.contains("please add tests"), "stderr: {stderr}");
}

#[test]
fn m7_prompt_reads_stdin_and_rejects_two_message_sources() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let (herdr, log) = fake_herdr(temp.path());

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "stdin prompt", "--json"],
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
    let shown = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "show", "S-1", "--json"],
    );
    let pane = shown["item"]["pane_id"].as_str().expect("pane");
    list_agent(&log, "scrum-demo-project-s-1", pane, "idle");

    let mut child = herdr_scrum()
        .args(["item", "prompt", "S-1", "--from-file", "-", "--json"])
        .current_dir(&project)
        .env("HERDR_PLUGIN_STATE_DIR", &state)
        .env("HERDR_PLUGIN_CONFIG_DIR", &config)
        .env("HERDR_BIN_PATH", &herdr)
        .env("FAKE_HERDR_LOG", &log)
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn herdr-scrum");
    {
        let mut stdin = child.stdin.take().expect("stdin");
        stdin.write_all(b"from stdin\n").expect("write stdin");
    }
    let output = child.wait_with_output().expect("wait");
    assert!(output.status.success(), "stdin prompt failed: {output:?}");

    let log_text = fs::read_to_string(&log).expect("read herdr log");
    assert!(
        log_text.contains("agent prompt scrum-demo-project-s-1 from stdin"),
        "log: {log_text}"
    );

    let both = scrum_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "prompt", "S-1", "hello", "--from-file", "notes.md"],
    );
    assert!(!both.status.success(), "two sources must fail");
    let stderr = String::from_utf8_lossy(&both.stderr);
    assert!(stderr.contains("not both"), "stderr: {stderr}");
}

/// The name is given by hand, and another agent of the same name must not get the message.
#[test]
fn a_prompt_does_not_go_to_another_agent_with_the_same_name() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let (herdr, log) = fake_herdr(temp.path());
    let run = |args: &[&str]| scrum_with_fake(&state, &config, &project, &herdr, &log, None, args);
    assert!(run(&["item", "new", "prompt me"]).status.success());
    list_agents_as(&log, vec![agent("claude", "w1:p1", "old")]);
    assert!(
        run(&[
            "item", "link", "S-1", "--pane", "w1:p1", "--agent", "claude"
        ])
        .status
        .success()
    );
    list_agents_as(&log, vec![agent("claude", "w1:p2", "new")]);

    let output = run(&["item", "prompt", "S-1", "hello"]);

    assert!(
        !output.status.success(),
        "the other agent must not get the message: {output:?}"
    );
    let log_text = fs::read_to_string(&log).expect("read herdr log");
    assert!(
        !log_text.contains("agent prompt claude hello"),
        "log: {log_text}"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("another agent"),
        "the reason must say what happened: {stderr}"
    );
}

/// The agent is the same when its session is the same, whatever it is called now.
#[test]
fn a_prompt_reaches_the_same_agent_after_it_is_renamed() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let (herdr, log) = fake_herdr(temp.path());
    let run = |args: &[&str]| scrum_with_fake(&state, &config, &project, &herdr, &log, None, args);
    assert!(run(&["item", "new", "prompt me"]).status.success());
    list_agents_as(&log, vec![agent("claude", "w1:p1", "old")]);
    assert!(
        run(&[
            "item", "link", "S-1", "--pane", "w1:p1", "--agent", "claude"
        ])
        .status
        .success()
    );
    list_agents_as(&log, vec![agent("helper", "w1:p1", "old")]);

    let output = run(&["item", "prompt", "S-1", "hello"]);

    assert!(output.status.success(), "{output:?}");
    let log_text = fs::read_to_string(&log).expect("read herdr log");
    assert!(
        log_text.contains("agent prompt helper hello"),
        "log: {log_text}"
    );
}

/// A moved tab leaves the pane and the session, which still show that it is the same agent.
#[test]
fn a_prompt_reaches_the_same_agent_after_it_moved_to_another_tab() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let (herdr, log) = fake_herdr(temp.path());
    let run = |args: &[&str]| scrum_with_fake(&state, &config, &project, &herdr, &log, None, args);
    assert!(run(&["item", "new", "prompt me"]).status.success());
    list_agents_as(&log, vec![agent("claude", "w1:p1", "old")]);
    assert!(
        run(&[
            "item", "link", "S-1", "--pane", "w1:p1", "--tab", "w1:t1", "--agent", "claude"
        ])
        .status
        .success()
    );
    let mut moved = agent("claude", "w1:p1", "old");
    moved["tab_id"] = json!("w1:t2");
    list_agents_as(&log, vec![moved]);

    let output = run(&["item", "prompt", "S-1", "hello"]);

    assert!(output.status.success(), "{output:?}");
    let log_text = fs::read_to_string(&log).expect("read herdr log");
    assert!(
        log_text.contains("agent prompt claude hello"),
        "log: {log_text}"
    );
}

/// Nothing is sent to whoever has the name when no agent can be confirmed.
#[test]
fn a_prompt_to_an_agent_that_is_gone_says_so() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let (herdr, log) = fake_herdr(temp.path());
    let run = |args: &[&str]| scrum_with_fake(&state, &config, &project, &herdr, &log, None, args);
    assert!(run(&["item", "new", "prompt me"]).status.success());
    list_agents_as(&log, vec![agent("claude", "w1:p1", "old")]);
    assert!(
        run(&[
            "item", "link", "S-1", "--pane", "w1:p1", "--agent", "claude"
        ])
        .status
        .success()
    );
    list_agents_as(&log, vec![]);

    let output = run(&["item", "prompt", "S-1", "hello"]);

    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("is not running; nothing was sent"),
        "stderr: {stderr}"
    );
    let log_text = fs::read_to_string(&log).expect("read herdr log");
    assert!(!log_text.contains("agent prompt"), "log: {log_text}");
}
