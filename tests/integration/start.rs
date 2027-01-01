//! `item start`: workspaces, tabs, worktrees, agent args and prompt templates.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::Value;

use crate::common::{
    command_with_fake, fake_herdr, for_at_most, git, git_init, git_run, herdr_scrum, is_running,
    scrum, scrum_json, scrum_json_with_fake, scrum_with_fake, wait_until, while_test_runs,
    write_config, write_script,
};

#[test]
fn m2_start_item_creates_workspace_and_agent() {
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
        &["item", "new", "start me", "--points", "3", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );

    let outcome = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "start", "S-1", "--agent", "claude", "--json"],
    );

    assert_eq!(outcome["dry_run"], false);
    assert_eq!(outcome["workspace_id"], "w9");
    assert_eq!(outcome["tab_id"], "w9:t1");
    assert_eq!(outcome["pane_id"], "w9:p1");
    assert_eq!(outcome["workspace_mode"], "shared");
    assert_eq!(outcome["agent_name"], "scrum-demo-project-s-1");
    assert!(
        outcome["prompt"]
            .as_str()
            .expect("prompt")
            .contains("start me")
    );

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["item"]["status"], "in_progress");
    assert_eq!(shown["item"]["workspace_id"], "w9");
    assert_eq!(shown["item"]["tab_id"], "w9:t1");
    assert_eq!(shown["item"]["pane_id"], "w9:p1");
    assert_eq!(shown["item"]["agent_name"], "scrum-demo-project-s-1");

    let log = fs::read_to_string(&log).expect("read fake herdr log");
    assert!(log.contains("workspace create"), "log: {log}");
    assert!(log.contains("tab rename w9:t1"), "log: {log}");
    assert!(!log.contains("tab create"), "log: {log}");
    assert!(log.contains("agent start"), "log: {log}");
    assert!(log.contains("agent prompt"), "log: {log}");
}

/// Moving the item out of Ready while its agent boots must not send the brief.
#[test]
fn an_item_moved_out_of_ready_while_its_agent_starts_is_not_briefed() {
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
        &["item", "new", "start me", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );
    let fake_state = PathBuf::from(format!("{}.state", log.display()));
    fs::create_dir_all(&fake_state).expect("fake herdr state");
    let slow = fake_state.join("agents_slow");
    fs::write(&slow, "").expect("hold the agent start");

    let mut start = command_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "start", "S-1"],
    );
    let start = start
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start herdr-scrum");
    wait_until("the agent is asked to start", || {
        fs::read_to_string(&log).is_ok_and(|log| log.contains("agent start "))
    });
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "backlog", "--json"],
    );
    fs::remove_file(&slow).expect("let the start go on");

    let output = start.wait_with_output().expect("wait for the start");
    assert!(!output.status.success(), "{output:?}");
    let calls = fs::read_to_string(&log).expect("fake herdr log");
    assert!(!calls.contains("agent prompt"), "{calls}");
    assert_eq!(item_status(&state, &config, &project, "S-1"), "backlog");
}

#[test]
fn m2_start_dry_run_does_not_call_herdr() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "dry run", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );

    let outcome = scrum_json_with_fake(
        &state,
        &config,
        &project,
        Path::new("/nonexistent/herdr"),
        Path::new("/nonexistent/herdr.log"),
        None,
        &["item", "start", "S-1", "--dry-run", "--json"],
    );

    assert_eq!(outcome["dry_run"], true);
    assert!(outcome["workspace_id"].is_null());
    assert!(
        outcome["prompt"]
            .as_str()
            .expect("prompt")
            .contains("dry run")
    );

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["item"]["status"], "ready");
    assert!(shown["item"]["agent_name"].is_null());
}

#[test]
fn m2_start_worktree_mode_creates_then_reuses_checkout() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    git_init(&project);
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "workspace_mode = \"worktree\"\n",
    )
    .expect("write config");
    let (herdr, log) = fake_herdr(temp.path());

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "worktree me", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );

    let outcome = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "start", "S-1", "--json"],
    );

    assert_eq!(outcome["workspace_mode"], "worktree");
    assert_eq!(outcome["branch"], "scrum/demo-project/s-1");
    let worktree_path = temp.path().join("herdr.log.state/wt-checkout");
    assert_eq!(outcome["worktree_path"], worktree_path.to_str().unwrap());
    assert_eq!(outcome["workspace_id"], "w8");
    assert!(
        outcome["prompt"]
            .as_str()
            .expect("prompt")
            .contains(worktree_path.to_str().unwrap())
    );

    let log_text = fs::read_to_string(&log).expect("read fake herdr log");
    assert!(
        log_text.contains("worktree create --cwd"),
        "log: {log_text}"
    );
    assert!(
        log_text.contains("--branch scrum/demo-project/s-1"),
        "log: {log_text}"
    );
    assert!(!log_text.contains("workspace create"), "log: {log_text}");
    // Worktree workspaces are dedicated, so item badges go to the workspace.
    assert!(
        log_text.contains("workspace report-metadata w8"),
        "log: {log_text}"
    );

    // Restarting the same item must reuse the checkout instead of creating a
    // second worktree for the same branch.
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );
    let second = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "start", "S-1", "--json"],
    );
    assert_eq!(second["workspace_mode"], "worktree");
    assert_eq!(second["workspace_id"], "w8");

    let log_text = fs::read_to_string(&log).expect("read fake herdr log");
    assert_eq!(
        log_text.matches("worktree create").count(),
        1,
        "log: {log_text}"
    );
    assert!(
        log_text.contains("tab create --workspace w8"),
        "log: {log_text}"
    );
}

#[test]
fn a_board_can_start_in_its_own_workspace_mode() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    write_config(
        &config,
        "workspace_mode = \"per-item\"\n[boards.app]\nworkspace_mode = \"worktree\"\n",
    );

    for (name, mode) in [("app", "worktree"), ("docs", "per-item")] {
        let project = temp.path().join(name);
        fs::create_dir_all(&project).expect("project dir");
        git_init(&project);
        let run = |args: &[&str]| scrum_json(&state, &config, &project, args);
        run(&["item", "new", "start me", "--json"]);
        run(&["item", "move", "S-1", "ready", "--json"]);
        let outcome = run(&["item", "start", "S-1", "--dry-run", "--json"]);
        assert_eq!(outcome["workspace_mode"], mode, "board {name}");
    }
}

#[test]
fn a_broken_config_warns_instead_of_silently_changing_the_mode() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    git_init(&project);
    fs::create_dir_all(&config).expect("config dir");
    // `require_commit` is not a field of ReviewConfig, and deny_unknown_fields
    // rejects the whole file. Starting must stay usable, but it has to say so
    // instead of quietly falling back to shared mode.
    fs::write(
        config.join("config.toml"),
        "workspace_mode = \"worktree\"\n\n[review]\nrequire_commit = true\n",
    )
    .expect("write config");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "config typo", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );

    let output = scrum(
        &state,
        &config,
        &project,
        &["item", "start", "S-1", "--dry-run", "--json"],
    );
    assert!(
        output.status.success(),
        "start must stay usable: {output:?}\nstderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("`[review]` has no setting `require_commit`\n"),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("built-in defaults"), "stderr: {stderr}");

    let outcome: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    assert_eq!(outcome["workspace_mode"], "shared");
    assert!(outcome["branch"].is_null());
}

#[test]
fn m2_start_worktree_mode_falls_back_on_a_non_git_board() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("plain-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "workspace_mode = \"worktree\"\n",
    )
    .expect("write config");
    let (herdr, log) = fake_herdr(temp.path());

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "fallback me", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );

    let outcome = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "start", "S-1", "--json"],
    );

    assert_eq!(outcome["workspace_mode"], "shared");
    assert!(outcome["branch"].is_null());
    assert!(outcome["worktree_path"].is_null());
    let warning = outcome["warning"].as_str().expect("warning");
    assert!(warning.contains("needs a Git repository"), "{warning}");

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["item"]["status"], "in_progress");
    assert_eq!(shown["item"]["workspace_id"], "w9");

    let log_text = fs::read_to_string(&log).expect("read fake herdr log");
    assert!(log_text.contains("workspace create"), "log: {log_text}");
    assert!(!log_text.contains("worktree list"), "log: {log_text}");

    // Badges must treat the fallback item as shared: pane tokens, plus the
    // board summary, but no per-item tokens on the shared workspace.
    fs::write(&log, "").expect("clear fake herdr log");
    let badges = scrum_with_fake(&state, &config, &project, &herdr, &log, None, &["badges"]);
    assert!(
        badges.status.success(),
        "badges failed: {}",
        String::from_utf8_lossy(&badges.stderr)
    );
    let log_text = fs::read_to_string(&log).expect("read fake herdr log");
    assert!(
        log_text
            .lines()
            .any(|line| line.starts_with("pane report-metadata") && line.contains("scrum_key=")),
        "log: {log_text}"
    );
    assert!(
        log_text
            .lines()
            .any(|line| line.starts_with("workspace report-metadata")
                && line.contains("scrum_items=")),
        "log: {log_text}"
    );
    assert!(
        !log_text.lines().any(|line| {
            line.starts_with("workspace report-metadata") && line.contains("scrum_key=")
        }),
        "log: {log_text}"
    );
}

#[test]
fn start_passes_configured_agent_args() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "[agent_args]\nclaude = [\"--dangerously-skip-permissions\"]\n",
    )
    .expect("write config");
    let (herdr, log) = fake_herdr(temp.path());

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "skip permissions", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );

    let outcome = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "start", "S-1", "--agent", "claude", "--json"],
    );
    assert_eq!(outcome["agent_args"][0], "--dangerously-skip-permissions");

    let log_text = fs::read_to_string(&log).expect("read fake herdr log");
    assert!(
        log_text.contains(
            "agent start scrum-demo-project-s-1 --kind claude --pane w9:p1 -- --dangerously-skip-permissions"
        ),
        "log: {log_text}"
    );
}

#[test]
fn start_agent_arg_flag_overrides_config() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "[agent_args]\nclaude = [\"--from-config\"]\n",
    )
    .expect("write config");
    let (herdr, log) = fake_herdr(temp.path());

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "override args", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );

    let outcome = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item",
            "start",
            "S-1",
            "--agent",
            "claude",
            "--agent-arg",
            "--dangerously-skip-permissions",
            "--json",
        ],
    );
    assert_eq!(outcome["agent_args"][0], "--dangerously-skip-permissions");

    let log_text = fs::read_to_string(&log).expect("read fake herdr log");
    assert!(
        log_text.contains("-- --dangerously-skip-permissions"),
        "log: {log_text}"
    );
    assert!(!log_text.contains("--from-config"), "log: {log_text}");
}

#[test]
fn m5_shared_workspace_opens_one_workspace_with_many_tabs() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let (herdr, log) = fake_herdr(temp.path());

    for title in ["first task", "second task"] {
        scrum_json(&state, &config, &project, &["item", "new", title, "--json"]);
    }
    for key in ["S-1", "S-2"] {
        scrum_json(
            &state,
            &config,
            &project,
            &["item", "move", key, "ready", "--json"],
        );
    }

    let first = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "start", "S-1", "--agent", "claude", "--json"],
    );
    let second = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "start", "S-2", "--agent", "claude", "--json"],
    );

    assert_eq!(first["workspace_id"], "w9");
    assert_eq!(second["workspace_id"], "w9");
    assert_eq!(first["tab_id"], "w9:t1");
    assert_eq!(second["tab_id"], "w9:t2");
    assert_ne!(first["pane_id"], second["pane_id"]);
    assert_eq!(first["workspace_label"], "demo-project · scrum");

    let log_text = fs::read_to_string(&log).expect("read fake herdr log");
    assert_eq!(
        log_text.matches("workspace create").count(),
        1,
        "workspace should be created once: {log_text}"
    );
    assert_eq!(
        log_text.matches("tab rename").count(),
        1,
        "the seed tab is reused, not wasted: {log_text}"
    );
    assert_eq!(
        log_text.matches("tab create").count(),
        1,
        "only the second item needs a new tab: {log_text}"
    );
    assert!(log_text.contains("[S-1] first task"), "log: {log_text}");
    assert!(log_text.contains("[S-2] second task"), "log: {log_text}");
    assert!(
        log_text.contains("workspace report-metadata w9"),
        "summary badge on the shared workspace: {log_text}"
    );
    assert!(
        log_text.contains("scrum_items=2"),
        "summary counts both tabs: {log_text}"
    );

    // Each pane is written exactly once for its own start. The old code ran a
    // full-board refresh after every start, which rewrote the other panes.
    assert_eq!(
        log_text.matches("pane report-metadata w9:p1").count(),
        1,
        "S-1's pane badge should be written once:\n{log_text}"
    );
    assert_eq!(
        log_text.matches("pane report-metadata w9:p2").count(),
        1,
        "S-2's pane badge should be written once:\n{log_text}"
    );
}

#[test]
fn moving_back_to_ready_allows_a_restart() {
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
        &["item", "new", "restart me", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );
    let first = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "start", "S-1", "--agent", "claude", "--json"],
    );
    assert_eq!(first["workspace_id"], "w9");

    // Back to Ready: the link belongs to the old run and must be dropped.
    let ready = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "move", "S-1", "ready", "--json"],
    );
    assert_eq!(ready["status"], "ready");
    assert!(ready["workspace_id"].is_null());
    assert!(ready["pane_id"].is_null());
    assert!(ready["agent_name"].is_null());

    let second = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "start", "S-1", "--agent", "claude", "--json"],
    );
    assert_eq!(second["workspace_id"], "w9");
    assert_eq!(second["agent_name"], "scrum-demo-project-s-1");
}

#[test]
fn start_clears_a_link_whose_agent_is_gone() {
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
        &["item", "new", "stale link", "--json"],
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

    // The fake herdr returns no live agents, so the link is stale.
    let outcome = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "start", "S-1", "--agent", "claude", "--json"],
    );
    assert_eq!(outcome["workspace_id"], "w9");
    assert_eq!(outcome["agent_name"], "scrum-demo-project-s-1");

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["item"]["status"], "in_progress");
    assert_eq!(shown["item"]["workspace_id"], "w9");
    assert_eq!(shown["item"]["agent_name"], "scrum-demo-project-s-1");
}

#[test]
fn start_refuses_a_link_whose_agent_is_alive() {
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
        &["item", "new", "live link", "--json"],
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

    // The fake herdr reports `reviewer` at w1:p1, so the link is live.
    let output = scrum_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        Some("idle"),
        &["item", "start", "S-1", "--agent", "claude"],
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("already linked"), "stderr: {stderr}");
}

#[test]
fn m7_start_uses_a_configured_prompt_template() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&config).expect("config dir");
    fs::create_dir_all(&project).expect("project dir");
    fs::write(
        config.join("config.toml"),
        "[start]\nprompt_template = \"BRIEF {key}: {title} [{nope}]\"\n",
    )
    .expect("write config");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "custom brief", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );

    let outcome = scrum_json(
        &state,
        &config,
        &project,
        &["item", "start", "S-1", "--dry-run", "--json"],
    );
    let brief = outcome["prompt"].as_str().expect("prompt");
    assert!(
        brief.starts_with("BRIEF S-1: custom brief [{nope}]\nSteps:\n"),
        "{brief}"
    );
    assert!(brief.contains("\n\nReporting:\n"), "{brief}");
}

#[test]
fn m7_start_rejects_two_prompt_template_sources() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&config).expect("config dir");
    fs::create_dir_all(&project).expect("project dir");
    fs::write(
        config.join("config.toml"),
        "[start]\nprompt_template = \"inline\"\nprompt_template_file = \"/tmp/brief.md\"\n",
    )
    .expect("write config");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "two sources", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );

    let output = scrum(
        &state,
        &config,
        &project,
        &["item", "start", "S-1", "--dry-run"],
    );
    assert!(!output.status.success(), "two sources must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("not both"), "stderr: {stderr}");
}

/// A worktree-mode board whose first `count` items are Ready.
fn ready_worktree_board(root: &Path, count: usize) -> (PathBuf, PathBuf, PathBuf) {
    let state = root.join("state");
    let config = root.join("config");
    let project = root.join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    git_init(&project);
    write_config(&config, "workspace_mode = \"worktree\"\n");
    for number in 1..=count {
        scrum_json(
            &state,
            &config,
            &project,
            &["item", "new", &format!("task {number}"), "--json"],
        );
        scrum_json(
            &state,
            &config,
            &project,
            &["item", "move", &format!("S-{number}"), "ready", "--json"],
        );
    }
    (state, config, project)
}

fn item_status(state: &Path, config: &Path, project: &Path, key: &str) -> String {
    let shown = scrum_json(state, config, project, &["item", "show", key, "--json"]);
    shown["item"]["status"]
        .as_str()
        .expect("status")
        .to_string()
}

#[test]
fn one_start_gives_each_item_its_own_worktree_and_agent() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (state, config, project) = ready_worktree_board(temp.path(), 3);
    let (herdr, log) = fake_herdr(temp.path());

    let started = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "start", "S-3", "S-1", "S-3", "--json"],
    );

    let keys: Vec<&str> = started
        .as_array()
        .expect("a list for several keys")
        .iter()
        .map(|outcome| outcome["key"].as_str().expect("key"))
        .collect();
    assert_eq!(keys, ["S-3", "S-1"], "in the order given, without repeats");

    let log_text = fs::read_to_string(&log).expect("read fake herdr log");
    for key in ["s-1", "s-3"] {
        let branch = format!("--branch scrum/demo-project/{key} ");
        let agent = format!("agent start scrum-demo-project-{key} ");
        assert_eq!(log_text.matches(&branch).count(), 1, "log: {log_text}");
        assert_eq!(log_text.matches(&agent).count(), 1, "log: {log_text}");
    }
    assert_eq!(item_status(&state, &config, &project, "S-1"), "in_progress");
    assert_eq!(item_status(&state, &config, &project, "S-2"), "ready");
    assert_eq!(item_status(&state, &config, &project, "S-3"), "in_progress");
}

/// The agent of S-1 is not ready before that of S-2.
#[test]
fn a_slow_agent_does_not_hold_up_the_others() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (state, config, project) = ready_worktree_board(temp.path(), 2);
    let (herdr, log) = fake_herdr(temp.path());
    let slow_herdr = temp.path().join("slow-herdr");
    let script = format!(
        r#"#!/bin/sh
other='{other}'
if [ "$1 $2 $3" = "agent start scrum-demo-project-s-1" ]; then
  tries=0
  while [ ! -e "$other" ] && {test_runs}; do
    tries=$((tries + 1))
    [ $tries -lt 600 ] || {{ echo "S-2 waits for S-1" >&2; exit 1; }}
    sleep 0.1
  done
  {test_runs} || exit 1
fi
'{herdr}' "$@" || exit
if [ "$1 $2 $3" = "agent start scrum-demo-project-s-2" ]; then touch "$other"; fi
"#,
        other = temp.path().join("s-2-is-ready").display(),
        herdr = herdr.display(),
        test_runs = while_test_runs(temp.path()),
    );
    write_script(&slow_herdr, script);

    let started = scrum_with_fake(
        &state,
        &config,
        &project,
        &slow_herdr,
        &log,
        None,
        &["item", "start", "S-1", "S-2", "--json"],
    );

    assert!(started.status.success(), "{started:?}");
    for key in ["S-1", "S-2"] {
        assert_eq!(item_status(&state, &config, &project, key), "in_progress");
    }
}

/// The brief of a dry run points at the checkout the agent will work in, also in a worktree.
#[test]
fn a_dry_run_of_a_worktree_start_names_its_worktree() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (state, config, project) = ready_worktree_board(temp.path(), 1);
    let (herdr, log) = fake_herdr(temp.path());
    let started = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "start", "S-1", "--json"],
    );
    let worktree = started["worktree_path"].as_str().expect("a worktree");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );

    let planned = scrum_json(
        &state,
        &config,
        &project,
        &["item", "start", "S-1", "--dry-run", "--json"],
    );

    let planned_worktree = planned["worktree_path"].as_str().expect("a worktree");
    assert_eq!(
        fs::canonicalize(planned_worktree).expect("planned worktree"),
        fs::canonicalize(worktree).expect("started worktree"),
        "{planned}"
    );
    let prompt = planned["prompt"].as_str().expect("a brief");
    assert!(prompt.contains(planned_worktree), "{prompt}");
}

#[test]
fn a_batch_starts_nothing_while_one_item_may_not_start() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (state, config, project) = ready_worktree_board(temp.path(), 2);
    let (herdr, log) = fake_herdr(temp.path());
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "not ready", "--json"],
    );
    let depend = scrum(
        &state,
        &config,
        &project,
        &["item", "depend", "S-2", "--on", "S-1"],
    );
    assert!(depend.status.success(), "{depend:?}");
    let start = |args: &[&str]| {
        let args = [&["item", "start"], args].concat();
        scrum_with_fake(&state, &config, &project, &herdr, &log, None, &args)
    };

    let refused = start(&["S-1", "S-2", "S-3", "S-9"]);

    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("S-2 is blocked by S-1"), "{stderr}");
    assert!(stderr.contains("S-3 is Backlog"), "{stderr}");
    assert!(stderr.contains("item not found: S-9"), "{stderr}");
    assert!(!log.exists(), "herdr was called");
    assert_eq!(item_status(&state, &config, &project, "S-1"), "ready");

    let forced = start(&["S-2", "--force"]);
    assert!(forced.status.success(), "{forced:?}");
    assert_eq!(item_status(&state, &config, &project, "S-2"), "in_progress");
}

#[test]
fn a_start_that_fails_leaves_the_rest_of_the_batch_running() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (state, config, project) = ready_worktree_board(temp.path(), 2);
    let (herdr, log) = fake_herdr(temp.path());

    let output = herdr_scrum()
        .args(["item", "start", "S-1", "S-2", "--json"])
        .current_dir(&project)
        .env("HERDR_PLUGIN_STATE_DIR", &state)
        .env("HERDR_PLUGIN_CONFIG_DIR", &config)
        .env("HERDR_BIN_PATH", &herdr)
        .env("FAKE_HERDR_LOG", &log)
        .env("FAKE_BROKEN_BRANCH", "scrum/demo-project/s-1")
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
        .output()
        .expect("run herdr-scrum");

    assert!(!output.status.success(), "a script must notice the failure");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("S-1: create worktree"), "{stderr}");
    assert!(stderr.contains("1 of 2 items did not start"), "{stderr}");
    let started: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    assert_eq!(started[0]["key"], "S-2");
    assert_eq!(started.as_array().map(Vec::len), Some(1));
    assert_eq!(item_status(&state, &config, &project, "S-1"), "ready");
    assert_eq!(item_status(&state, &config, &project, "S-2"), "in_progress");
}

/// The board's setting, else the global one, else the branch of the main
/// checkout, which is on neither of the other two here.
#[test]
fn a_new_worktree_is_cut_from_the_base_branch() {
    let board = "[boards.demo-project.worktree]\nbase_branch = \"develop\"\n";
    let global = "[worktree]\nbase_branch = \"main\"\n";
    for (settings, base) in [
        (format!("{global}{board}"), "develop"),
        (global.to_string(), "main"),
        (String::new(), "other"),
    ] {
        let temp = tempfile::tempdir().expect("tempdir");
        let (state, config, project) = ready_worktree_board(temp.path(), 1);
        write_config(
            &config,
            &format!("workspace_mode = \"worktree\"\n{settings}"),
        );
        for branch in ["develop", "other"] {
            git_run(&project, &["checkout", "--quiet", "-b", branch, "main"]);
            git_run(
                &project,
                &["commit", "--quiet", "--allow-empty", "-m", branch],
            );
        }
        let (herdr, log) = fake_herdr(temp.path());

        let started = scrum_json_with_fake(
            &state,
            &config,
            &project,
            &herdr,
            &log,
            None,
            &["item", "start", "S-1", "--json"],
        );

        assert_eq!(started["base_branch"], base);
        let shown = scrum_json(
            &state,
            &config,
            &project,
            &["item", "show", "S-1", "--json"],
        );
        assert_eq!(shown["item"]["base_branch"], base);
        let shown = scrum(&state, &config, &project, &["item", "show", "S-1"]);
        let shown = String::from_utf8_lossy(&shown.stdout);
        assert!(shown.contains(&format!("base branch: {base}\n")), "{shown}");
        assert_eq!(
            git(&project, &["rev-parse", "scrum/demo-project/s-1"]),
            git(&project, &["rev-parse", base]),
            "cut from {base}"
        );
    }
}

#[test]
fn a_start_without_a_usable_base_branch_changes_nothing() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (state, config, project) = ready_worktree_board(temp.path(), 1);
    let (herdr, log) = fake_herdr(temp.path());
    let refusal = || {
        let args = ["item", "start", "S-1"];
        let output = scrum_with_fake(&state, &config, &project, &herdr, &log, None, &args);
        assert!(!output.status.success(), "{output:?}");
        assert_eq!(item_status(&state, &config, &project, "S-1"), "ready");
        assert!(!log.exists(), "herdr was called");
        String::from_utf8_lossy(&output.stderr).into_owned()
    };

    git_run(&project, &["checkout", "--quiet", "--detach"]);
    let detached = refusal();
    assert!(detached.contains("not on a branch"), "{detached}");
    assert!(detached.contains("[worktree] base_branch"), "{detached}");

    write_config(
        &config,
        "workspace_mode = \"worktree\"\n[worktree]\nbase_branch = \"develop\"\n",
    );
    let missing = refusal();
    assert!(missing.contains("develop does not exist"), "{missing}");
}

/// The worktree outlives a start whose agent did not boot, so the base it was
/// cut from has to outlive it as well.
#[test]
fn a_failed_start_remembers_the_base_of_the_worktree_it_left() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (state, config, project) = ready_worktree_board(temp.path(), 1);
    git_run(&project, &["branch", "develop"]);
    let (herdr, log) = fake_herdr(temp.path());
    let start = || {
        let args = ["item", "start", "S-1", "--json"];
        scrum_with_fake(&state, &config, &project, &herdr, &log, None, &args)
    };
    let broken = temp.path().join("herdr.log.state/agents_broken");
    fs::create_dir_all(broken.parent().unwrap()).expect("fake herdr state dir");
    fs::write(&broken, "").expect("break agents");

    let failed = start();
    assert!(!failed.status.success(), "{failed:?}");
    write_config(
        &config,
        "workspace_mode = \"worktree\"\n[worktree]\nbase_branch = \"develop\"\n",
    );
    fs::remove_file(&broken).expect("repair agents");
    let started = start();

    assert!(started.status.success(), "{started:?}");
    let started: Value = serde_json::from_slice(&started.stdout).expect("valid json");
    assert_eq!(started["base_branch"], "main");
}

/// A worktree-mode board with S-1 in Ready and these settings.
struct PreparedBoard {
    temp: tempfile::TempDir,
    state: PathBuf,
    config: PathBuf,
    project: PathBuf,
    herdr: PathBuf,
    log: PathBuf,
}

impl PreparedBoard {
    fn new(settings: &str) -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        let (state, config, project) = ready_worktree_board(temp.path(), 1);
        let (herdr, log) = fake_herdr(temp.path());
        write_config(
            &config,
            &format!("workspace_mode = \"worktree\"\n{settings}"),
        );
        Self {
            temp,
            state,
            config,
            project,
            herdr,
            log,
        }
    }

    fn start(&self, args: &[&str]) -> std::process::Output {
        let args = [&["item", "start", "S-1"], args].concat();
        scrum_with_fake(
            &self.state,
            &self.config,
            &self.project,
            &self.herdr,
            &self.log,
            None,
            &args,
        )
    }

    /// The stderr of a start that must not work.
    fn failed_start(&self) -> String {
        let output = self.start(&[]);
        assert!(!output.status.success(), "{output:?}");
        assert!(!self.log().contains("agent start"), "{}", self.log());
        assert!(self.shown()["item"]["agent_name"].is_null());
        String::from_utf8_lossy(&output.stderr).into_owned()
    }

    fn shown(&self) -> Value {
        let args = ["item", "show", "S-1", "--json"];
        scrum_json(&self.state, &self.config, &self.project, &args)
    }

    fn log(&self) -> String {
        fs::read_to_string(&self.log).unwrap_or_default()
    }

    fn worktree(&self) -> PathBuf {
        self.temp.path().join("herdr.log.state/wt-checkout")
    }

    /// The files in which the processes of [`two_processes`] have left their ids.
    fn pid_files(&self) -> [PathBuf; 2] {
        ["shell", "child"].map(|name| self.worktree().join(name))
    }

    fn has_two_processes(&self) -> bool {
        self.pid_files()
            .iter()
            .all(|file| fs::read_to_string(file).is_ok_and(|pid| pid.ends_with('\n')))
    }

    fn wait_until_both_are_gone(&self) {
        for file in self.pid_files() {
            wait_until("it is stopped", || !is_running(&file));
        }
    }
}

/// A setup that goes on for longer than any test, in its shell and in a child of that.
fn two_processes(dir: &Path) -> String {
    let slow = for_at_most(300, dir);
    format!("echo $$ >shell; {slow} & echo $! >child; {slow}; true")
}

/// The setup sees the log of the fake herdr, so it can tell that the worktree
/// is open and the agent has not started.
#[test]
fn a_boards_setup_runs_in_the_worktree_before_the_agent_starts() {
    let setup = "grep -q '^worktree create' $FAKE_HERDR_LOG \
                 && ! grep -q '^agent start' $FAKE_HERDR_LOG && pwd > setup-ran";
    let board = PreparedBoard::new(&format!(
        "[worktree]\nsetup = \"exit 9\"\n[boards.demo-project.worktree]\nsetup = \"{setup}\"\n"
    ));

    let dry_run = board.start(&["--dry-run", "--json"]);
    let dry_run: Value = serde_json::from_slice(&dry_run.stdout).expect("valid json");
    assert_eq!(dry_run["setup"], setup);
    assert!(!board.worktree().exists(), "a dry run changes nothing");

    let output = board.start(&["--json"]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(stderr.contains("S-1: running `grep"), "{stderr}");
    let started: Value = serde_json::from_slice(&output.stdout).expect("only json on stdout");
    assert_eq!(started["setup"], setup);
    let ran = fs::read_to_string(board.worktree().join("setup-ran")).expect("setup ran");
    assert_eq!(
        fs::canonicalize(ran.trim()).expect("setup directory"),
        fs::canonicalize(board.worktree()).expect("worktree")
    );
    assert!(board.log().contains("agent start"), "{}", board.log());
    assert_eq!(board.shown()["item"]["status"], "in_progress");
}

#[test]
fn a_failed_setup_starts_no_agent_and_the_next_start_tries_again() {
    let temp = tempfile::tempdir().expect("tempdir");
    let network = temp.path().join("network");
    let board = PreparedBoard::new(&format!(
        "[worktree]\nsetup = \"echo x >> runs; echo fetching; \
         test -f '{}' || {{ echo no network >&2; exit 4; }}\"\n",
        network.display()
    ));

    let stderr = board.failed_start();

    assert!(stderr.contains("prepare the worktree"), "{stderr}");
    assert!(stderr.contains("exit status: 4"), "{stderr}");
    // anyhow indents the lines of a cause.
    assert!(stderr.contains("fetching\n    no network"), "{stderr}");
    let shown = board.shown();
    assert_eq!(shown["item"]["status"], "ready");
    let event = shown["events"].as_array().and_then(|events| events.last());
    let event = event.expect("an event");
    assert_eq!(event["kind"], "preparation_failed");
    let note = event["note"].as_str().expect("note");
    assert!(note.ends_with("fetching\nno network"), "{note}");
    // The surface is closed again, the checkout stays.
    assert!(board.log().contains("workspace close w8"));
    assert!(board.worktree().is_dir());

    fs::write(&network, "").expect("connect");
    let output = board.start(&[]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(board.shown()["item"]["status"], "in_progress");
    let runs = fs::read_to_string(board.worktree().join("runs")).expect("runs");
    assert_eq!(runs, "x\nx\n");
}

#[test]
fn a_setup_that_takes_too_long_is_stopped() {
    // On a busy machine the setup can take longer than a second to begin.
    let stopped_after = |limit: u64| {
        let board = PreparedBoard::new("");
        let setup = format!("echo resolving; {}", two_processes(board.temp.path()));
        write_config(
            &board.config,
            &format!(
                "workspace_mode = \"worktree\"\n[worktree]\nsetup = \"{setup}\"\n\
                 setup_timeout_secs = {limit}\n"
            ),
        );
        let stderr = board.failed_start();
        let why = format!("timed out after {limit}s");
        assert!(stderr.contains(&why), "{stderr}");
        let resolving = stderr.contains("resolving");
        (resolving && board.has_two_processes()).then_some(board)
    };
    let board = [1, 2, 4, 8, 16].into_iter().find_map(stopped_after);
    let board = board.expect("the setup began");

    assert_eq!(board.shown()["item"]["status"], "ready");
    board.wait_until_both_are_gone();
}

/// Ctrl-C and quitting the TUI end herdr-scrum in the middle of a setup. If that
/// went on, the next start would run a second one in the same worktree.
#[test]
fn a_setup_does_not_outlive_the_start() {
    let board = PreparedBoard::new("");
    let setup = two_processes(board.temp.path());
    write_config(
        &board.config,
        &format!("workspace_mode = \"worktree\"\n[worktree]\nsetup = \"{setup}\"\n"),
    );
    let mut start = herdr_scrum()
        .args(["item", "start", "S-1"])
        .current_dir(&board.project)
        .env("HERDR_PLUGIN_STATE_DIR", &board.state)
        .env("HERDR_PLUGIN_CONFIG_DIR", &board.config)
        .env("HERDR_BIN_PATH", &board.herdr)
        .env("FAKE_HERDR_LOG", &board.log)
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
        .spawn()
        .expect("run herdr-scrum");
    wait_until("the setup runs", || board.has_two_processes());

    start.kill().expect("kill");
    start.wait().expect("wait");

    board.wait_until_both_are_gone();
    assert_eq!(board.shown()["item"]["status"], "ready");
}

#[test]
fn a_start_brings_the_ignored_files_along_and_never_overwrites_them() {
    let board = PreparedBoard::new("");
    let write = |root: &Path, name: &str, text: &str| {
        let path = root.join(name);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(path, text).expect("write");
    };
    write(&board.project, ".gitignore", ".env*\nnode_modules/\n");
    git_run(&board.project, &["add", "."]);
    git_run(&board.project, &["commit", "--quiet", "-m", "ignore"]);
    write(&board.project, ".env", "KEY=1");
    write(&board.project, "node_modules/pkg/index.js", "pkg");
    write(&board.project, ".worktreeinclude", ".env*\nnode_modules/\n");

    let output = board.start(&[]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(stderr.contains("copying ignored files (2)"), "{stderr}");
    let read = |name: &str| fs::read_to_string(board.worktree().join(name)).expect("read");
    assert_eq!(read(".env"), "KEY=1");
    assert_eq!(read("node_modules/pkg/index.js"), "pkg");

    // The agent changed one, and the source checkout got another.
    write(&board.worktree(), ".env", "KEY=2");
    write(&board.project, ".env.local", "NEW=1");
    let ready = ["item", "move", "S-1", "ready", "--json"];
    scrum_json(&board.state, &board.config, &board.project, &ready);
    let output = board.start(&[]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(read(".env"), "KEY=2");
    assert_eq!(read(".env.local"), "NEW=1");
}

/// The board stays usable while the setup runs, so the item can change.
#[test]
fn the_agent_gets_the_item_as_it_is_after_the_setup() {
    let scrum = env!("CARGO_BIN_EXE_herdr-scrum");
    let setup = |args: &str| {
        format!("[worktree]\nsetup = \"'{scrum}' --board demo-project item {args}\"\n")
    };

    let board = PreparedBoard::new(&setup("edit S-1 --title 'changed meanwhile'"));
    let output = board.start(&["--json"]);
    let started: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let prompt = started["prompt"].as_str().expect("prompt");
    assert!(prompt.contains("changed meanwhile"), "{prompt}");

    let board = PreparedBoard::new(&setup("move S-1 backlog"));
    let stderr = board.failed_start();
    assert!(stderr.contains("S-1 is Backlog"), "{stderr}");
    assert!(board.log().contains("workspace close w8"));
    assert_eq!(board.shown()["item"]["status"], "backlog");
}

/// There is no worktree to prepare in the other modes.
#[test]
fn only_worktree_mode_runs_the_setup() {
    let board = PreparedBoard::new("");
    write_config(&board.config, "[worktree]\nsetup = \"exit 9\"\n");
    let output = board.start(&["--json"]);
    let started: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    assert_eq!(started["workspace_mode"], "shared");
    assert!(started["setup"].is_null());
}
