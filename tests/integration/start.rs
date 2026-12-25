//! `item start`: workspaces, tabs, worktrees, agent args and prompt templates.

use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::common::{
    fake_herdr, git_init, scrum, scrum_json, scrum_json_with_fake, scrum_with_fake,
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
    assert!(stderr.contains("require_commit"), "stderr: {stderr}");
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
    assert_eq!(outcome["prompt"], "BRIEF S-1: custom brief [{nope}]");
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
