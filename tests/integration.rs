use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;

const FAKE_HERDR: &str = r#"#!/bin/sh
log="${FAKE_HERDR_LOG:-/dev/null}"
state="${log}.state"
mkdir -p "$state"
echo "$*" >> "$log"

flag_value() {
  wanted="$1"
  shift
  prev=""
  value=""
  for arg in "$@"; do
    if [ "$prev" = "$wanted" ]; then
      value="$arg"
    fi
    prev="$arg"
  done
  printf '%s' "$value"
}

case "$1" in
  --version)
    echo 'herdr 0.9.5'
    ;;
  workspace)
    case "$2" in
      list)
        if [ -f "$state/workspace_id" ]; then
          ws=$(cat "$state/workspace_id")
          label=$(cat "$state/workspace_label")
          printf '{"id":"cli:workspace:list","result":{"type":"workspace_list","workspaces":[{"workspace_id":"%s","label":"%s","focused":false}]}}\n' "$ws" "$label"
        else
          echo '{"id":"cli:workspace:list","result":{"type":"workspace_list","workspaces":[]}}'
        fi
        ;;
      create)
        label=$(flag_value --label "$@")
        printf 'w9' > "$state/workspace_id"
        printf '%s' "$label" > "$state/workspace_label"
        echo '{"id":"cli:workspace:create","result":{"workspace":{"workspace_id":"w9","label":"demo"},"tab":{"tab_id":"w9:t1","workspace_id":"w9"},"root_pane":{"pane_id":"w9:p1","tab_id":"w9:t1"}}}'
        ;;
      close)
        echo '{"id":"cli:workspace:close","result":{"type":"ok"}}'
        ;;
      report-metadata)
        echo '{"id":"cli:workspace:report-metadata","result":{"type":"ok"}}'
        ;;
      *)
        echo '{"error":{"code":"unexpected","message":"unexpected workspace command"}}' >&2
        exit 1
        ;;
    esac
    ;;
  tab)
    case "$2" in
      create)
        count_file="$state/tab_count"
        count=$(cat "$count_file" 2>/dev/null || echo 0)
        count=$((count + 1))
        printf '%s' "$count" > "$count_file"
        ws=$(flag_value --workspace "$@")
        number=$((count + 1))
        tab="$ws:t$number"
        pane="$ws:p$number"
        printf '{"id":"cli:tab:create","result":{"tab":{"tab_id":"%s","workspace_id":"%s"},"root_pane":{"pane_id":"%s","tab_id":"%s"}}}\n' "$tab" "$ws" "$pane" "$tab"
        ;;
      close)
        echo '{"id":"cli:tab:close","result":{"type":"ok"}}'
        ;;
      *)
        echo '{"error":{"code":"unexpected","message":"unexpected tab command"}}' >&2
        exit 1
        ;;
    esac
    ;;
  pane)
    case "$2" in
      report-metadata)
        echo '{"id":"cli:pane:report-metadata","result":{"type":"ok"}}'
        ;;
      *)
        echo '{"error":{"code":"unexpected","message":"unexpected pane command"}}' >&2
        exit 1
        ;;
    esac
    ;;
  worktree)
    case "$2" in
      list)
        if [ -f "$state/worktree_path" ]; then
          path=$(cat "$state/worktree_path")
          branch=$(cat "$state/worktree_branch")
          label=$(cat "$state/worktree_label")
          ws=$(cat "$state/worktree_workspace" 2>/dev/null || echo "")
          if [ -n "$ws" ]; then open="\"$ws\""; else open="null"; fi
          printf '{"id":"cli:worktree:list","result":{"type":"worktree_list","source":{"repo_root":"/tmp/repo"},"worktrees":[{"path":"%s","branch":"%s","label":"%s","open_workspace_id":%s,"is_linked_worktree":true,"is_bare":false,"is_detached":false,"is_prunable":false}]}}\n' "$path" "$branch" "$label" "$open"
        else
          echo '{"id":"cli:worktree:list","result":{"type":"worktree_list","source":{"repo_root":"/tmp/repo"},"worktrees":[]}}'
        fi
        ;;
      create|open)
        branch=$(flag_value --branch "$@")
        if [ -z "$branch" ]; then branch=$(cat "$state/worktree_branch" 2>/dev/null || echo ""); fi
        path=$(flag_value --path "$@")
        if [ -z "$path" ]; then path="$state/wt-checkout"; fi
        label=$(flag_value --label "$@")
        printf '%s' "$branch" > "$state/worktree_branch"
        printf '%s' "$path" > "$state/worktree_path"
        printf '%s' "$label" > "$state/worktree_label"
        printf 'w9' > "$state/worktree_workspace"
        printf '{"id":"cli:worktree:create","result":{"type":"worktree_created","workspace":{"workspace_id":"w9","label":"demo"},"tab":{"tab_id":"w9:t1","workspace_id":"w9"},"root_pane":{"pane_id":"w9:p1","tab_id":"w9:t1"},"worktree":{"path":"%s","branch":"%s","label":"%s","is_linked_worktree":true,"is_bare":false,"is_detached":false,"is_prunable":false}}}\n' "$path" "$branch" "$label"
        ;;
      remove)
        rm -f "$state/worktree_workspace"
        echo '{"id":"cli:worktree:remove","result":{"type":"ok"}}'
        ;;
      *)
        echo '{"error":{"code":"unexpected","message":"unexpected worktree command"}}' >&2
        exit 1
        ;;
    esac
    ;;
  agent)
    case "$2" in
      list)
        if [ -n "${FAKE_AGENT_STATUS:-}" ]; then
          printf '{"id":"cli:agent:list","result":{"type":"agent_list","agents":[{"agent":"claude","name":"reviewer","agent_status":"%s","pane_id":"w1:p1","workspace_id":"w1","tokens":{}}]}}\n' "$FAKE_AGENT_STATUS"
        else
          echo '{"id":"cli:agent:list","result":{"type":"agent_list","agents":[]}}'
        fi
        ;;
      start|prompt)
        pane=$(flag_value --pane "$@")
        printf '{"id":"cli:agent","result":{"agent":{"agent":"claude","name":"%s","pane_id":"%s","agent_status":"idle"}}}\n' "$3" "$pane"
        ;;
      read)
        printf 'recent output for %s\n' "$3"
        ;;
      focus)
        echo '{"id":"cli:agent:focus","result":{"type":"ok"}}'
        ;;
      *)
        echo '{"error":{"code":"unexpected","message":"unexpected agent command"}}' >&2
        exit 1
        ;;
    esac
    ;;
  *)
    echo '{"error":{"code":"unexpected","message":"unexpected command"}}' >&2
    exit 1
    ;;
esac
"#;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/herdr")
        .join(name)
}

fn fake_herdr(dir: &Path) -> (PathBuf, PathBuf) {
    let script = dir.join("herdr");
    let log = dir.join("herdr.log");
    fs::write(&script, FAKE_HERDR).expect("write fake herdr");
    let mut permissions = fs::metadata(&script).expect("stat").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&script, permissions).expect("chmod");
    (script, log)
}

/// Worktree mode checks `git rev-parse --is-inside-work-tree` before calling
/// Herdr, so tests that exercise it need a real Git working tree.
fn git_init(dir: &Path) {
    let status = Command::new("git")
        .arg("init")
        .arg("--quiet")
        .arg(dir)
        .status()
        .expect("run git init");
    assert!(status.success(), "git init failed in {}", dir.display());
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

#[test]
fn doctor_reports_a_broken_config_and_an_old_herdr() {
    let temp = tempfile::tempdir().expect("tempdir");
    let script = temp.path().join("herdr");
    fs::write(&script, "#!/bin/sh\necho 'herdr 0.8.0'\n").expect("write");
    let mut permissions = fs::metadata(&script).expect("stat").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&script, permissions).expect("chmod");

    let config_dir = temp.path().join("config");
    let state_dir = temp.path().join("state");
    fs::create_dir_all(&config_dir).expect("config dir");
    fs::write(config_dir.join("config.toml"), "not = [valid").expect("config");

    let output = Command::new(env!("CARGO_BIN_EXE_herdr-scrum"))
        .arg("doctor")
        .env("HERDR_BIN_PATH", &script)
        .env("HERDR_PLUGIN_CONFIG_DIR", &config_dir)
        .env("HERDR_PLUGIN_STATE_DIR", &state_dir)
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
        .output()
        .expect("run doctor");

    assert!(output.status.success(), "doctor must not fail: {output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("config: ERROR"), "stdout: {stdout}");
    assert!(stdout.contains("requires >= 0.9.5"), "stdout: {stdout}");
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

fn scrum_with_fake(
    state: &Path,
    config: &Path,
    cwd: &Path,
    herdr: &Path,
    log: &Path,
    agent_status: Option<&str>,
    args: &[&str],
) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_herdr-scrum"));
    command
        .args(args)
        .current_dir(cwd)
        .env("HERDR_PLUGIN_STATE_DIR", state)
        .env("HERDR_PLUGIN_CONFIG_DIR", config)
        .env("HERDR_BIN_PATH", herdr)
        .env("FAKE_HERDR_LOG", log)
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON");

    if let Some(status) = agent_status {
        command.env("FAKE_AGENT_STATUS", status);
    } else {
        command.env_remove("FAKE_AGENT_STATUS");
    }

    command.output().expect("run herdr-scrum")
}

fn scrum_json_with_fake(
    state: &Path,
    config: &Path,
    cwd: &Path,
    herdr: &Path,
    log: &Path,
    agent_status: Option<&str>,
    args: &[&str],
) -> Value {
    let output = scrum_with_fake(state, config, cwd, herdr, log, agent_status, args);
    assert!(
        output.status.success(),
        "command failed: {output:?}\nstderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("valid json")
}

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
    assert_eq!(outcome["agent_name"], "scrum-s-1");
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
    assert_eq!(shown["item"]["agent_name"], "scrum-s-1");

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
    assert_eq!(outcome["workspace_id"], "w9");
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
        log_text.contains("workspace report-metadata w9"),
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
    assert_eq!(second["workspace_id"], "w9");

    let log_text = fs::read_to_string(&log).expect("read fake herdr log");
    assert_eq!(
        log_text.matches("worktree create").count(),
        1,
        "log: {log_text}"
    );
    assert!(
        log_text.contains("tab create --workspace w9"),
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
            "agent start scrum-s-1 --kind claude --pane w9:p1 -- --dangerously-skip-permissions"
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
    assert_eq!(second["agent_name"], "scrum-s-1");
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
    assert_eq!(outcome["agent_name"], "scrum-s-1");

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["item"]["status"], "in_progress");
    assert_eq!(shown["item"]["workspace_id"], "w9");
    assert_eq!(shown["item"]["agent_name"], "scrum-s-1");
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
    fs::write(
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
    )
    .expect("write editor");
    let mut permissions = fs::metadata(&editor).expect("stat").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&editor, permissions).expect("chmod");

    let output = Command::new(env!("CARGO_BIN_EXE_herdr-scrum"))
        .args(["item", "edit", "S-1", "--json"])
        .current_dir(&project)
        .env("HERDR_PLUGIN_STATE_DIR", &state)
        .env("HERDR_PLUGIN_CONFIG_DIR", &config)
        .env("EDITOR", &editor)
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

#[test]
fn m4_export_markdown_and_json() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "ready item", "--json"],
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
        &["item", "new", "working item", "--json"],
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

    let json = scrum_json(&state, &config, &project, &["export", "--format", "json"]);
    assert_eq!(json["board"]["slug"], "demo-project");
    assert_eq!(json["items"].as_array().expect("items").len(), 2);

    let path = temp.path().join("board.md");
    let output = scrum(
        &state,
        &config,
        &project,
        &[
            "export",
            "--format",
            "md",
            "--out",
            path.to_str().expect("path"),
        ],
    );
    assert!(output.status.success(), "export failed: {output:?}");

    let markdown = fs::read_to_string(&path).expect("read export");
    assert!(markdown.contains("# Board: demo-project"), "{markdown}");
    assert!(markdown.contains("## Ready (1)"), "{markdown}");
    assert!(markdown.contains("## In Progress (1)"), "{markdown}");
}

fn scrum_with_path(
    state: &Path,
    config: &Path,
    cwd: &Path,
    bin_dir: &Path,
    args: &[&str],
) -> Output {
    let path = format!(
        "{}:{}",
        bin_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    Command::new(env!("CARGO_BIN_EXE_herdr-scrum"))
        .args(args)
        .current_dir(cwd)
        .env("HERDR_PLUGIN_STATE_DIR", state)
        .env("HERDR_PLUGIN_CONFIG_DIR", config)
        .env("PATH", path)
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
        .output()
        .expect("run herdr-scrum")
}

fn scrum_with_stdin(state: &Path, config: &Path, cwd: &Path, args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_herdr-scrum"))
        .args(args)
        .current_dir(cwd)
        .env("HERDR_PLUGIN_STATE_DIR", state)
        .env("HERDR_PLUGIN_CONFIG_DIR", config)
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn herdr-scrum");

    {
        let mut stdin = child.stdin.take().expect("stdin");
        stdin.write_all(input.as_bytes()).expect("write stdin");
    }

    child.wait_with_output().expect("wait for herdr-scrum")
}

const PLAN_JSON: &str = r#"{
  "goal": "ship the plan command",
  "days": 7,
  "items": [
    {
      "title": "add plan command",
      "kind": "story",
      "priority": 1,
      "points": 3,
      "labels": ["cli"],
      "description": "agent-friendly planning",
      "acceptance": "herdr-scrum plan --from works"
    },
    {
      "title": "document the workflow",
      "kind": "task",
      "priority": 2,
      "points": 2
    }
  ]
}"#;

#[test]
fn plan_previews_then_creates_a_sprint_with_items_and_requirements() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("plan-project");
    fs::create_dir_all(&project).expect("project dir");

    let plan_path = project.join("plan.json");
    fs::write(&plan_path, PLAN_JSON).expect("write plan");
    let doc_path = project.join("requirements.md");
    fs::write(&doc_path, "# Requirements\n\nAgents can plan sprints.\n").expect("write doc");
    let plan_arg = plan_path.to_str().expect("path");
    let doc_arg = doc_path.to_str().expect("path");

    let preview = scrum_json(
        &state,
        &config,
        &project,
        &[
            "plan",
            "--from",
            plan_arg,
            "--doc",
            doc_arg,
            "--name",
            "sprint-plan",
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(preview["dry_run"], true);
    assert_eq!(preview["sprint"]["name"], "sprint-plan");
    assert_eq!(preview["sprint"]["days"], 7);
    assert_eq!(preview["sprint"]["item_count"], 2);
    assert_eq!(preview["sprint"]["total_points"], 5);
    assert_eq!(
        preview["requirements_path"],
        "docs/requirements/sprint-plan.md"
    );
    assert!(!project.join("docs/requirements/sprint-plan.md").exists());

    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert!(current["sprint"].is_null());

    let applied = scrum_json(
        &state,
        &config,
        &project,
        &[
            "plan",
            "--from",
            plan_arg,
            "--doc",
            doc_arg,
            "--name",
            "sprint-plan",
            "--json",
        ],
    );
    assert_eq!(applied["sprint"]["name"], "sprint-plan");
    assert_eq!(applied["items"].as_array().expect("items").len(), 2);
    assert_eq!(applied["items"][0]["key"], "S-1");
    assert_eq!(applied["items"][1]["key"], "S-2");
    assert_eq!(
        applied["requirements_path"],
        "docs/requirements/sprint-plan.md"
    );

    let document =
        fs::read_to_string(project.join("docs/requirements/sprint-plan.md")).expect("read doc");
    assert!(document.contains("Agents can plan sprints."), "{document}");

    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert_eq!(current["sprint"]["name"], "sprint-plan");
    assert_eq!(current["items"].as_array().expect("items").len(), 2);

    let again = scrum(
        &state,
        &config,
        &project,
        &[
            "plan",
            "--from",
            plan_arg,
            "--name",
            "sprint-second",
            "--dry-run",
            "--json",
        ],
    );
    assert!(!again.status.success(), "active sprint should be rejected");
    assert!(
        String::from_utf8_lossy(&again.stderr).contains("is active"),
        "stderr={}",
        String::from_utf8_lossy(&again.stderr)
    );
}

#[test]
fn plan_reads_from_stdin_and_rejects_ambiguous_documents() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("stdin-project");
    fs::create_dir_all(&project).expect("project dir");

    let output = scrum_with_stdin(
        &state,
        &config,
        &project,
        &["plan", "--from", "-", "--dry-run", "--json"],
        r#"{"items":[{"title":"stdin item","points":1}]}"#,
    );
    assert!(
        output.status.success(),
        "stdin plan failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let preview: Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(preview["dry_run"], true);
    assert_eq!(preview["items"][0]["title"], "stdin item");

    let plan_with_doc = project.join("inline.json");
    fs::write(
        &plan_with_doc,
        r##"{"requirements":"# Inline","items":[{"title":"one"}]}"##,
    )
    .expect("write plan");
    let doc_path = project.join("extra.md");
    fs::write(&doc_path, "# Extra\n").expect("write doc");

    let output = scrum(
        &state,
        &config,
        &project,
        &[
            "plan",
            "--from",
            plan_with_doc.to_str().expect("path"),
            "--doc",
            doc_path.to_str().expect("path"),
            "--dry-run",
        ],
    );
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("already contains"),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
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
fn requirements_lists_and_shows_saved_documents() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    let requirements = project.join("docs/requirements");
    fs::create_dir_all(&requirements).expect("requirements dir");
    fs::write(requirements.join("sprint-2026-12-10.md"), "# Spec A\n").expect("spec a");
    fs::write(requirements.join("sprint-2026-12-11.md"), "# Spec B\n").expect("spec b");
    fs::write(requirements.join("notes.txt"), "ignored\n").expect("txt");
    fs::create_dir_all(requirements.join("subdir")).expect("subdir");

    let listed = scrum_json(
        &state,
        &config,
        &project,
        &["requirements", "list", "--json"],
    );
    let names: Vec<&str> = listed["requirements"]
        .as_array()
        .expect("array")
        .iter()
        .map(|doc| doc["name"].as_str().expect("name"))
        .collect();
    assert_eq!(names, vec!["sprint-2026-12-10", "sprint-2026-12-11"]);

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["requirements", "show", "sprint-2026-12-10", "--json"],
    );
    assert_eq!(shown["content"], "# Spec A\n");

    // Traversal and unknown names fail.
    let missing = scrum(
        &state,
        &config,
        &project,
        &["requirements", "show", "../secret"],
    );
    assert!(!missing.status.success());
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
    assert_eq!(sent["agent"], "scrum-s-1");
    assert_eq!(sent["event"], "prompted");
    assert_eq!(sent["preview"], "please add tests");
    assert_eq!(sent["chars"], 16);
    assert_eq!(sent["captured"], "recent output for scrum-s-1");

    let log_text = fs::read_to_string(&log).expect("read herdr log");
    assert!(
        log_text.contains("agent prompt scrum-s-1 please add tests"),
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
            event["kind"] == "agent_output" && event["note"] == "recent output for scrum-s-1"
        }),
        "events: {events:?}"
    );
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

    let mut child = Command::new(env!("CARGO_BIN_EXE_herdr-scrum"))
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
        log_text.contains("agent prompt scrum-s-1 from stdin"),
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
    assert_eq!(calls, "herdr-scrum|S-1: In Progress -> Review\n");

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
fn m7_plan_links_the_requirements_document_to_the_sprint() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::write(project.join("plan.json"), PLAN_JSON).expect("plan file");
    fs::write(project.join("spec.md"), "# Spec\n\n- do it\n").expect("spec file");

    let planned = scrum_json(
        &state,
        &config,
        &project,
        &[
            "plan",
            "--from",
            "plan.json",
            "--doc",
            "spec.md",
            "--name",
            "spec-sprint",
            "--json",
        ],
    );
    assert_eq!(
        planned["sprint"]["requirements_path"],
        "docs/requirements/spec-sprint.md"
    );
    assert_eq!(
        planned["requirements_path"],
        "docs/requirements/spec-sprint.md"
    );
    assert!(
        project.join("docs/requirements/spec-sprint.md").is_file(),
        "requirements document should be written"
    );

    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert_eq!(
        current["sprint"]["requirements_path"],
        "docs/requirements/spec-sprint.md"
    );

    let listed = scrum_json(
        &state,
        &config,
        &project,
        &["requirements", "list", "--json"],
    );
    let docs = listed["requirements"]
        .as_array()
        .expect("requirements array");
    let linked = docs
        .iter()
        .find(|doc| doc["name"] == "spec-sprint")
        .expect("linked document");
    assert_eq!(linked["linked"], true);
    assert_eq!(linked["sprint"], "spec-sprint");

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["requirements", "show", "spec-sprint", "--json"],
    );
    assert_eq!(shown["content"], "# Spec\n\n- do it\n");
    assert_eq!(shown["linked"], true);
    assert_eq!(shown["sprint"], "spec-sprint");
}

#[test]
fn m7_plan_appends_and_reuses_backlog_items() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "orphan work", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &[
            "sprint", "start", "--name", "active", "--days", "7", "--json",
        ],
    );
    fs::write(
        project.join("append.json"),
        r#"{"goal":"append","days":7,"items":[
            {"title":"reuse it","existing_key":"S-1"},
            {"title":"new work","kind":"task","points":2}
        ]}"#,
    )
    .expect("plan");

    let preview = scrum_json(
        &state,
        &config,
        &project,
        &[
            "plan",
            "--from",
            "append.json",
            "--mode",
            "append",
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(preview["mode"], "append");
    assert_eq!(preview["items"][0]["existing_key"], "S-1");
    assert_eq!(preview["sprint"]["name"], "active");

    let result = scrum_json(
        &state,
        &config,
        &project,
        &[
            "plan",
            "--from",
            "append.json",
            "--mode",
            "append",
            "--json",
        ],
    );
    assert_eq!(result["mode"], "append");
    assert_eq!(result["sprint"]["name"], "active");
    assert_eq!(result["items"].as_array().expect("new items").len(), 1);
    assert_eq!(result["reused"][0]["key"], "S-1");
    assert_eq!(result["reused"][0]["sprint_id"], result["sprint"]["id"]);

    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert_eq!(current["sprint"]["name"], "active");
    let keys: Vec<&str> = current["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["key"].as_str().expect("key"))
        .collect();
    assert!(keys.contains(&"S-1"), "items: {keys:?}");
    assert_eq!(keys.len(), 2);

    let mixed = scrum(
        &state,
        &config,
        &project,
        &[
            "plan",
            "--from",
            "append.json",
            "--mode",
            "append",
            "--name",
            "other",
        ],
    );
    assert!(!mixed.status.success(), "append must reject --name");
}

#[test]
fn m7_plan_rejects_unknown_reuse_keys() {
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
            "sprint", "start", "--name", "active", "--days", "7", "--json",
        ],
    );
    fs::write(
        project.join("bad.json"),
        r#"{"items":[{"title":"ghost","existing_key":"S-99"}]}"#,
    )
    .expect("plan");

    let output = scrum(
        &state,
        &config,
        &project,
        &["plan", "--from", "bad.json", "--mode", "append", "--json"],
    );
    assert!(!output.status.success(), "unknown key must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("not found"), "stderr: {stderr}");

    let current = scrum_json(&state, &config, &project, &["sprint", "current", "--json"]);
    assert!(
        current["items"].as_array().expect("items").is_empty(),
        "failed plan must not add items"
    );
}

#[test]
fn m7_plan_new_sprint_reuses_backlog_items() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "orphan work", "--json"],
    );
    fs::write(
        project.join("plan.json"),
        r#"{"goal":"reuse","items":[{"title":"reuse it","existing_key":"S-1"}]}"#,
    )
    .expect("plan");

    let result = scrum_json(
        &state,
        &config,
        &project,
        &[
            "plan",
            "--from",
            "plan.json",
            "--name",
            "new-sprint",
            "--json",
        ],
    );
    assert_eq!(result["mode"], "new");
    assert_eq!(result["sprint"]["name"], "new-sprint");
    assert_eq!(result["items"].as_array().expect("new items").len(), 0);
    assert_eq!(result["reused"][0]["key"], "S-1");
    assert_eq!(result["reused"][0]["sprint_id"], result["sprint"]["id"]);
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
fn m7_retro_write_generates_a_template() {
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
            "sprint",
            "start",
            "--name",
            "retro",
            "--days",
            "7",
            "--capacity",
            "20",
            "--json",
        ],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "done-work", "--points", "5", "--json"],
    );
    for status in ["ready", "in-progress", "review", "done"] {
        scrum_json(
            &state,
            &config,
            &project,
            &["item", "move", "S-1", status, "--json"],
        );
    }
    scrum_json(&state, &config, &project, &["sprint", "close", "--json"]);

    let written = scrum_json(
        &state,
        &config,
        &project,
        &["retro", "write", "--sprint", "retro", "--json"],
    );
    let path = PathBuf::from(written["path"].as_str().expect("path"));
    assert!(
        path.is_file(),
        "retro file should exist: {}",
        path.display()
    );
    let content = fs::read_to_string(&path).expect("read retro");
    assert!(content.contains("# Retrospective · retro"));
    assert!(content.contains("- Capacity: 20 points"));
    assert!(content.contains("- Velocity: 5 points"));
    assert!(content.contains("S-1 done-work (5 pts)"));
    assert!(content.contains("## What went well"));
    assert!(content.contains("## Action items"));

    let again = scrum(
        &state,
        &config,
        &project,
        &["retro", "write", "--sprint", "retro"],
    );
    assert!(
        !again.status.success(),
        "existing file must not be overwritten"
    );
    let stderr = String::from_utf8_lossy(&again.stderr);
    assert!(stderr.contains("already exists"), "stderr: {stderr}");

    let forced = scrum_json(
        &state,
        &config,
        &project,
        &["retro", "write", "--sprint", "retro", "--force", "--json"],
    );
    assert_eq!(forced["sprint"]["name"], "retro");

    let custom = scrum_json(
        &state,
        &config,
        &project,
        &[
            "retro",
            "write",
            "--sprint",
            "retro",
            "--out",
            "custom-retro.md",
            "--json",
        ],
    );
    let custom_path = PathBuf::from(custom["path"].as_str().expect("path"));
    let custom_path = if custom_path.is_absolute() {
        custom_path
    } else {
        project.join(custom_path)
    };
    assert!(custom_path.is_file(), "custom retro should exist");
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

#[test]
fn m7_import_markdown_checklist() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::write(
        project.join("checklist.md"),
        "- [ ] first task\n- [x] already done\n* [ ] second task\n- not a task\n",
    )
    .expect("checklist");

    let dry = scrum_json(
        &state,
        &config,
        &project,
        &[
            "import",
            "markdown",
            "--from",
            "checklist.md",
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["titles"].as_array().expect("titles").len(), 2);
    assert!(dry["imported"].as_array().expect("imported").is_empty());

    let applied = scrum_json(
        &state,
        &config,
        &project,
        &["import", "markdown", "--from", "checklist.md", "--json"],
    );
    assert_eq!(applied["imported"].as_array().expect("imported").len(), 2);

    let items = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    let titles: Vec<&str> = items
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["title"].as_str().expect("title"))
        .collect();
    assert_eq!(titles, vec!["first task", "second task"]);
}

#[test]
fn m7_import_github_issues_with_a_fake_gh() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    let bin_dir = temp.path().join("bin");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&bin_dir).expect("bin dir");

    let gh = bin_dir.join("gh");
    fs::write(
        &gh,
        r#"#!/bin/sh
case "$1 $2" in
  "issue list")
    cat <<'JSON'
[
  {"number":7,"title":"Bug report","body":"Line1\nLine2","labels":[{"name":"bug"},{"name":"ui"}],"url":"https://github.com/demo/repo/issues/7","state":"OPEN"},
  {"number":8,"title":"Feature request","body":"","labels":[],"url":"https://github.com/demo/repo/issues/8","state":"OPEN"}
]
JSON
    ;;
  *) echo "unexpected: $*" >&2; exit 2 ;;
esac
"#,
    )
    .expect("write gh");
    let mut permissions = fs::metadata(&gh).expect("stat").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&gh, permissions).expect("chmod");

    let output = scrum_with_path(
        &state,
        &config,
        &project,
        &bin_dir,
        &["import", "github", "--repo", "demo/repo", "--json"],
    );
    assert!(
        output.status.success(),
        "import failed: {output:?}\nstderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let imported: Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(imported["imported"].as_array().expect("imported").len(), 2);

    let items = scrum_json(&state, &config, &project, &["item", "list", "--json"]);
    let bug = items
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["title"] == "Bug report")
        .expect("bug item");
    assert_eq!(bug["kind"], "bug");
    assert_eq!(bug["external_ref"], "github:demo/repo#7");
    assert_eq!(bug["labels"][0], "bug");
    let description = bug["description"].as_str().expect("description");
    assert!(description.contains("untrusted external text"));
    assert!(description.contains("Line1"));

    let output = scrum_with_path(
        &state,
        &config,
        &project,
        &bin_dir,
        &["import", "github", "--repo", "demo/repo", "--json"],
    );
    let second: Value = serde_json::from_slice(&output.stdout).expect("json");
    assert_eq!(second["imported"].as_array().expect("imported").len(), 0);
    assert_eq!(second["skipped"].as_array().expect("skipped").len(), 2);
}

#[test]
fn m7_export_csv_html_and_events() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "<tag> & \"quoted\", now", "--json"],
    );

    let csv = scrum(&state, &config, &project, &["export", "--format", "csv"]);
    assert!(csv.status.success());
    let stdout = String::from_utf8_lossy(&csv.stdout);
    assert!(stdout.contains("key,kind,title,status"), "stdout: {stdout}");
    assert!(
        stdout.contains("\"<tag> & \"\"quoted\"\", now\""),
        "stdout: {stdout}"
    );

    let html = scrum(&state, &config, &project, &["export", "--format", "html"]);
    assert!(html.status.success());
    let stdout = String::from_utf8_lossy(&html.stdout);
    assert!(stdout.contains("<!doctype html>"));
    assert!(stdout.contains("&lt;tag&gt; &amp; &quot;quoted&quot;"));

    let json = scrum_json(
        &state,
        &config,
        &project,
        &["export", "--format", "json", "--include-events"],
    );
    assert!(json["events"]["S-1"].as_array().is_some());
}

/// The token is only sent to the reviewer agent, so tests recover it from the
/// fake herdr prompt log rather than from CLI output.
fn token_from_log(log: &Path, needle: &str) -> String {
    let text = fs::read_to_string(log).expect("read fake herdr log");
    // Badge metadata also uses `--token`, so anchor on the agent's command.
    let command = text
        .find(needle)
        .unwrap_or_else(|| panic!("{needle} in agent prompt"));
    let marker = "--token ";
    let start =
        command + text[command..].find(marker).expect("token in agent prompt") + marker.len();
    text[start..]
        .split_whitespace()
        .next()
        .expect("token value")
        .to_string()
}

fn review_token_from_log(log: &Path) -> String {
    token_from_log(log, "item review finish")
}

fn finalize_token_from_log(log: &Path) -> String {
    token_from_log(log, "item finalize finish")
}

fn item_in_review_with_fake(
    state: &Path,
    config: &Path,
    project: &Path,
    herdr: &Path,
    log: &Path,
) -> String {
    scrum_json(
        state,
        config,
        project,
        &["item", "new", "review me", "--json"],
    );
    scrum_json(
        state,
        config,
        project,
        &["item", "move", "S-1", "ready", "--json"],
    );
    scrum_json_with_fake(
        state,
        config,
        project,
        herdr,
        log,
        None,
        &["item", "start", "S-1", "--agent", "claude", "--json"],
    );
    scrum_json(
        state,
        config,
        project,
        &["item", "move", "S-1", "review", "--json"],
    );
    "S-1".to_string()
}

#[test]
fn agent_review_keeps_review_until_a_human_accepts() {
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
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);

    let started = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item", "review", "start", &key, "--agent", "claude", "--json",
        ],
    );
    assert_eq!(started["agent_name"], "review-s-1");
    assert!(
        started["prompt"].as_str().unwrap().is_empty(),
        "token leaked"
    );

    let token = review_token_from_log(&log);
    let finished = scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "review",
            "finish",
            &key,
            "--verdict",
            "approved",
            "--note",
            "tests pass",
            "--token",
            &token,
            "--json",
        ],
    );
    assert_eq!(finished["review"]["state"], "approved");
    assert_eq!(finished["item"]["status"], "review");

    // The human gate is unchanged.
    let done = scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", &key, "done", "--json"],
    );
    assert_eq!(done["status"], "done");
}

#[test]
fn review_auto_done_moves_an_approval_to_done() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "workspace_mode = \"per-item\"\n[review]\nauto_done = true\n",
    )
    .expect("write config");
    let (herdr, log) = fake_herdr(temp.path());
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);

    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "review", "start", &key, "--json"],
    );
    let token = review_token_from_log(&log);
    let finished = scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "review",
            "finish",
            &key,
            "--verdict",
            "approved",
            "--token",
            &token,
            "--json",
        ],
    );
    assert_eq!(finished["review"]["state"], "approved");
    assert_eq!(finished["item"]["status"], "done");
}

#[test]
fn review_finish_rejects_a_wrong_token_and_keeps_the_round_pending() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let (herdr, log) = fake_herdr(temp.path());
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);

    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "review", "start", &key, "--json"],
    );

    let output = scrum(
        &state,
        &config,
        &project,
        &[
            "item",
            "review",
            "finish",
            &key,
            "--verdict",
            "approved",
            "--token",
            "forged",
            "--json",
        ],
    );
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("token"),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "review", "show", &key, "--json"],
    );
    assert_eq!(shown["current"]["state"], "pending");
}

#[test]
fn review_start_requires_the_review_status() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "not reviewed", "--json"],
    );

    let output = scrum(
        &state,
        &config,
        &project,
        &["item", "review", "start", "S-1", "--dry-run"],
    );
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("Review"),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn git_run(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed in {}", dir.display());
}

#[test]
fn done_starts_the_configured_finalizer_instead_of_moving_immediately() {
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
    assert!(
        fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("agent start finalize-s-1"),
        "finalizer was not started"
    );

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
    assert_eq!(finished["finalize"]["state"], "completed");
    assert_eq!(finished["item"]["status"], "done");
    assert!(finished["item"]["workspace_id"].is_null());
    assert!(finished["item"]["agent_name"].is_null());
}

#[test]
fn force_bypasses_the_finalize_gate() {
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
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);

    let moved = scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", &key, "done", "--force", "--json"],
    );
    assert_eq!(moved["status"], "done");

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "finalize", "show", &key, "--json"],
    );
    assert_eq!(shown["finalizes"].as_array().unwrap().len(), 0);
    assert!(
        !fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("agent start finalize-s-1"),
        "force must not start a finalizer"
    );
}

#[test]
fn auto_done_review_starts_finalize_before_done() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "workspace_mode = \"per-item\"\n[review]\nauto_done = true\n[finalize]\nagent = \"claude\"\n",
    )
    .expect("write config");
    let (herdr, log) = fake_herdr(temp.path());
    let key = item_in_review_with_fake(&state, &config, &project, &herdr, &log);

    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "review", "start", &key, "--json"],
    );
    let review_token = review_token_from_log(&log);
    let approved = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item",
            "review",
            "finish",
            &key,
            "--verdict",
            "approved",
            "--token",
            &review_token,
            "--json",
        ],
    );
    assert_eq!(approved["item"]["status"], "review");
    assert_eq!(approved["finalize_started"], true);

    let finalize_token = finalize_token_from_log(&log);
    let finished = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item",
            "finalize",
            "finish",
            &key,
            "--token",
            &finalize_token,
            "--json",
        ],
    );
    assert_eq!(finished["item"]["status"], "done");
}

#[test]
fn finalize_removes_the_git_worktree_when_herdr_leaves_it_behind() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    fs::create_dir_all(&config).expect("config dir");
    fs::write(
        config.join("config.toml"),
        "workspace_mode = \"worktree\"\n[finalize]\nagent = \"claude\"\nbase_branch = \"main\"\n",
    )
    .expect("write config");
    git_run(&project, &["init", "--quiet", "-b", "main"]);
    fs::write(project.join("README.md"), "base\n").expect("write readme");
    git_run(&project, &["add", "README.md"]);
    git_run(&project, &["commit", "--quiet", "-m", "base"]);

    let (herdr, log) = fake_herdr(temp.path());
    // The fake herdr keeps its script state next to the log: <log>.state.
    let herdr_state = PathBuf::from(format!("{}.state", log.display()));
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "worktree item", "--json"],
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

    // The fake Herdr records the deterministic branch/path but does not create
    // a checkout, so create a real one for the cleanup path.
    let branch = "scrum/demo-project/s-1";
    let worktree = herdr_state.join("wt-checkout");
    git_run(
        &project,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            branch,
            worktree.to_str().unwrap(),
            "main",
        ],
    );
    fs::write(worktree.join("work.txt"), "change\n").expect("write change");
    git_run(&worktree, &["add", "work.txt"]);
    git_run(&worktree, &["commit", "--quiet", "-m", "feature"]);

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "review", "--json"],
    );
    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "move", "S-1", "done", "--json"],
    );
    let token = finalize_token_from_log(&log);

    // The finalizer agent would do this merge; the test performs it directly.
    git_run(
        &project,
        &["merge", "--quiet", "--no-ff", branch, "-m", "merge"],
    );

    let finished = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item", "finalize", "finish", "S-1", "--token", &token, "--json",
        ],
    );
    assert_eq!(finished["item"]["status"], "done");
    assert!(!worktree.exists(), "git worktree was not removed");
    let listed = Command::new("git")
        .arg("-C")
        .arg(&project)
        .args(["worktree", "list", "--porcelain"])
        .output()
        .expect("git worktree list");
    assert!(
        !String::from_utf8_lossy(&listed.stdout).contains(worktree.to_str().unwrap()),
        "worktree still registered:\n{}",
        String::from_utf8_lossy(&listed.stdout)
    );
}

// ---------------------------------------------------------------------------
// M8: Definition of Done and Sprint Goal
// ---------------------------------------------------------------------------

fn write_config(config: &Path, body: &str) {
    fs::create_dir_all(config).expect("config dir");
    fs::write(config.join("config.toml"), body).expect("write config");
}

fn walk_to_review(state: &Path, config: &Path, project: &Path, key: &str) {
    for status in ["ready", "in-progress", "review"] {
        scrum_json(
            state,
            config,
            project,
            &["item", "move", key, status, "--json"],
        );
    }
}

#[test]
fn dod_block_rejects_done_until_checks_pass_and_force_is_recorded() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    write_config(
        &config,
        r#"
[dod]
items = [
  { text = "unit tests pass", check = "test -f tests-ok" },
  { text = "CHANGELOG updated" },
]
enforce = "block"
"#,
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "gated", "--json"],
    );
    walk_to_review(&state, &config, &project, "S-1");

    let rejected = scrum(&state, &config, &project, &["item", "move", "S-1", "done"]);
    assert!(!rejected.status.success(), "{rejected:?}");
    let stderr = String::from_utf8_lossy(&rejected.stderr);
    assert!(stderr.contains("unit tests pass"), "stderr: {stderr}");
    assert!(stderr.contains("--force"), "stderr: {stderr}");

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["item"]["status"], "review");
    assert_eq!(shown["dod"]["entries"][0]["check_passed"], false);
    assert!(shown["dod"]["entries"][1]["check_passed"].is_null());
    let events = shown["events"].as_array().expect("events");
    assert!(events.iter().any(|event| event["kind"] == "dod_checked"));

    let forced = scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "done", "--force", "--json"],
    );
    assert_eq!(forced["status"], "done");
    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    let events = shown["events"].as_array().expect("events");
    assert!(events.iter().any(|event| event["kind"] == "dod_bypassed"));

    // Passing checks let the next item through without --force.
    fs::write(project.join("tests-ok"), "").expect("marker");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "clean", "--json"],
    );
    walk_to_review(&state, &config, &project, "S-2");
    let done = scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-2", "done", "--json"],
    );
    assert_eq!(done["status"], "done");
}

#[test]
fn dod_warn_moves_and_prints_the_failure() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    write_config(
        &config,
        "[dod]\nitems = [{ text = \"lint clean\", check = \"exit 1\" }]\n",
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "warned", "--json"],
    );
    walk_to_review(&state, &config, &project, "S-1");
    let output = scrum(&state, &config, &project, &["item", "move", "S-1", "done"]);
    assert!(output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("lint clean"), "stderr: {stderr}");
}

#[test]
fn briefs_carry_the_definition_of_done_and_reviews_record_it() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    write_config(
        &config,
        r#"
workspace_mode = "per-item"
[dod]
items = [{ text = "Tests pass" }, { text = "Docs updated" }]
enforce = "block"
"#,
    );
    let (herdr, log) = fake_herdr(temp.path());

    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "briefed", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );
    let dry = scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "start", "S-1", "--dry-run", "--json"],
    );
    let prompt = dry["prompt"].as_str().expect("prompt");
    assert!(prompt.contains("Definition of Done"), "prompt: {prompt}");
    assert!(prompt.contains("- [ ] Docs updated"), "prompt: {prompt}");

    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &["item", "start", "S-1", "--agent", "claude", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "review", "--json"],
    );
    scrum_json_with_fake(
        &state,
        &config,
        &project,
        &herdr,
        &log,
        None,
        &[
            "item", "review", "start", "S-1", "--agent", "codex", "--json",
        ],
    );
    let brief = fs::read_to_string(&log).expect("log");
    assert!(brief.contains("--dod-json"), "review brief: {brief}");
    let token = review_token_from_log(&log);

    // Under `block`, an approval must cover every entry.
    let partial = scrum(
        &state,
        &config,
        &project,
        &[
            "item",
            "review",
            "finish",
            "S-1",
            "--verdict",
            "approved",
            "--dod-json",
            r#"[{"text":"Tests pass","met":true}]"#,
            "--token",
            &token,
        ],
    );
    assert!(!partial.status.success(), "{partial:?}");
    assert!(String::from_utf8_lossy(&partial.stderr).contains("Docs updated"));

    let finished = scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "review",
            "finish",
            "S-1",
            "--verdict",
            "rejected",
            "--dod-json",
            r#"[{"text":"tests pass","met":true},{"index":2,"met":false,"note":"README untouched"}]"#,
            "--token",
            &token,
            "--json",
        ],
    );
    assert_eq!(finished["review"]["dod"][1]["met"], false);

    // The reviewer's unmet entry blocks the human accept as well.
    let blocked = scrum(&state, &config, &project, &["item", "move", "S-1", "done"]);
    assert!(!blocked.status.success(), "{blocked:?}");
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("README untouched"));

    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["dod"]["entries"][0]["review"], true);
    assert_eq!(shown["dod"]["entries"][1]["review"], false);
}

#[test]
fn sprint_goal_items_feed_standup_close_velocity_and_retro() {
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
            "sprint",
            "start",
            "--name",
            "s1",
            "--goal",
            "ship login",
            "--json",
        ],
    );
    let goal = scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "login form", "--goal-item", "--json"],
    );
    assert_eq!(goal["goal_item"], true);
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "session store", "--json"],
    );
    let edited = scrum_json(
        &state,
        &config,
        &project,
        &["item", "edit", "S-2", "--goal-item", "--json"],
    );
    assert_eq!(edited["goal_item"], true);
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "chore", "--json"],
    );
    walk_to_review(&state, &config, &project, "S-1");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "done", "--json"],
    );

    let standup = scrum_json(&state, &config, &project, &["standup", "--json"]);
    assert_eq!(standup["sprint_goal"]["goal"], "ship login");
    assert_eq!(standup["sprint_goal"]["done"], 1);
    assert_eq!(standup["sprint_goal"]["total"], 2);
    assert_eq!(standup["sprint_goal"]["open"][0]["key"], "S-2");
    let markdown = scrum(&state, &config, &project, &["standup"]);
    assert!(String::from_utf8_lossy(&markdown.stdout).contains("Sprint Goal progress"));

    let closed = scrum_json(
        &state,
        &config,
        &project,
        &[
            "sprint",
            "close",
            "--goal-met",
            "partial",
            "--goal-note",
            "session store slipped",
            "--json",
        ],
    );
    assert_eq!(closed["sprint"]["goal_met"], "partial");
    assert_eq!(closed["sprint"]["goal_note"], "session store slipped");
    assert_eq!(closed["goal_progress"]["done"], 1);

    let velocity = scrum(&state, &config, &project, &["report", "velocity"]);
    let velocity = String::from_utf8_lossy(&velocity.stdout);
    assert!(velocity.contains("| Goal |"), "{velocity}");
    assert!(velocity.contains("partially met"), "{velocity}");

    let retro_path = temp.path().join("retro.md");
    scrum(
        &state,
        &config,
        &project,
        &[
            "retro",
            "write",
            "--sprint",
            "s1",
            "--out",
            retro_path.to_str().unwrap(),
        ],
    );
    let retro = fs::read_to_string(&retro_path).expect("retro");
    assert!(
        retro.contains("Goal outcome: partially met — session store slipped"),
        "{retro}"
    );
    assert!(retro.contains("Goal items done: 1/2"), "{retro}");
}

#[test]
fn doctor_validates_the_definition_of_done() {
    let temp = tempfile::tempdir().expect("tempdir");
    let config = temp.path().join("config");
    let state = temp.path().join("state");
    write_config(
        &config,
        "[dod]\nitems = [{ text = \"\" }]\nenforce = \"block\"\n",
    );
    let (herdr, log) = fake_herdr(temp.path());
    let output = scrum_with_fake(
        &state,
        &config,
        temp.path(),
        &herdr,
        &log,
        None,
        &["doctor"],
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("[dod]: WARNING"), "stdout: {stdout}");
    assert!(stdout.contains("empty text"), "stdout: {stdout}");
}

// ---------------------------------------------------------------------------
// M9: Sprint Review, Increment and the retrospective loop
// ---------------------------------------------------------------------------

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .expect("run git");
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

#[test]
fn sprint_review_writes_the_increment_and_turns_feedback_into_backlog_items() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    write_config(
        &config,
        "[dod]\nitems = [{ text = \"built\", check = \"test -f built\" }]\n",
    );
    scrum_json(
        &state,
        &config,
        &project,
        &[
            "sprint", "start", "--name", "s1", "--goal", "ship it", "--json",
        ],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "shipped", "--points", "3", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "broken", "--points", "2", "--json"],
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "open", "--json"],
    );
    walk_to_review(&state, &config, &project, "S-1");
    walk_to_review(&state, &config, &project, "S-2");
    fs::write(project.join("built"), "").expect("marker");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "done", "--json"],
    );
    fs::remove_file(project.join("built")).expect("rm");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-2", "done", "--json"],
    );

    let review = scrum_json(
        &state,
        &config,
        &project,
        &[
            "sprint",
            "review",
            "--feedback",
            "Export to CSV",
            "--feedback",
            "Faster search",
            "--json",
        ],
    );
    assert_eq!(review["increment"].as_array().unwrap().len(), 1);
    assert_eq!(review["increment"][0]["key"], "S-1");
    assert_eq!(review["increment_points"], 3);
    assert_eq!(review["excluded"][0]["key"], "S-2");
    assert_eq!(review["unfinished"][0]["key"], "S-3");
    assert_eq!(review["feedback"].as_array().unwrap().len(), 2);
    let path = review["path"].as_str().expect("path");
    assert!(path.ends_with("docs/review/s1.md"), "{path}");
    let doc = fs::read_to_string(path).expect("review doc");
    assert!(doc.contains("## Increment"), "{doc}");
    assert!(doc.contains("## Not in the Increment"), "{doc}");
    assert!(doc.contains("Export to CSV"), "{doc}");

    let backlog = scrum_json(
        &state,
        &config,
        &project,
        &["item", "list", "--sprint", "backlog", "--json"],
    );
    let feedback: Vec<&Value> = backlog
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["external_ref"] == "review:s1")
        .collect();
    assert_eq!(feedback.len(), 2);

    // A second run does not overwrite the document without --force.
    let again = scrum(&state, &config, &project, &["sprint", "review"]);
    assert!(String::from_utf8_lossy(&again.stdout).contains("--force"));
}

#[test]
fn closing_a_sprint_can_tag_the_increment() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    git_init(&project);
    fs::write(project.join("README"), "hi").expect("file");
    git(&project, &["add", "README"]);
    git(&project, &["commit", "-q", "-m", "init"]);
    write_config(&config, "[sprint_review]\ntag = true\n");

    scrum_json(
        &state,
        &config,
        &project,
        &[
            "sprint", "start", "--name", "s 1", "--goal", "tag me", "--json",
        ],
    );
    let closed = scrum_json(&state, &config, &project, &["sprint", "close", "--json"]);
    assert_eq!(closed["tag"], "sprint/s-1");
    let tags = git(&project, &["tag", "--list"]);
    assert!(tags.contains("sprint/s-1"), "{tags}");

    let review = scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "review", "--print", "--json"],
    );
    assert_eq!(review["tag"], "sprint/s-1");
}

#[test]
fn retro_actions_become_improvements_and_carry_into_the_next_retro() {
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
    let action = scrum_json(
        &state,
        &config,
        &project,
        &["retro", "add-action", "Write smaller PRs", "--json"],
    );
    assert_eq!(action["kind"], "improvement");
    assert_eq!(action["external_ref"], "retro:s1");
    assert!(action["sprint_id"].is_null());
    scrum_json(&state, &config, &project, &["sprint", "close", "--json"]);

    let open = scrum_json(&state, &config, &project, &["retro", "actions", "--json"]);
    assert_eq!(open.as_array().unwrap().len(), 1);

    scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "start", "--name", "s2", "--json"],
    );
    let retro_path = temp.path().join("s2.md");
    let output = scrum(
        &state,
        &config,
        &project,
        &["retro", "write", "--out", retro_path.to_str().unwrap()],
    );
    assert!(output.status.success(), "{output:?}");
    let retro = fs::read_to_string(&retro_path).expect("retro");
    assert!(
        retro.contains("Open action items from earlier retrospectives"),
        "{retro}"
    );
    assert!(
        retro.contains("Write smaller PRs — Backlog (from s1)"),
        "{retro}"
    );

    // Finishing the improvement closes the loop.
    let key = action["key"].as_str().unwrap();
    for status in ["ready", "in-progress", "review", "done"] {
        scrum_json(
            &state,
            &config,
            &project,
            &["item", "move", key, status, "--json"],
        );
    }
    let open = scrum_json(&state, &config, &project, &["retro", "actions", "--json"]);
    assert!(open.as_array().unwrap().is_empty());
    let all = scrum_json(
        &state,
        &config,
        &project,
        &["retro", "actions", "--all", "--json"],
    );
    assert_eq!(all.as_array().unwrap().len(), 1);
}

#[test]
fn planner_plans_can_pull_improvements_and_mark_goal_items() {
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
            "Pair on reviews",
            "--kind",
            "improvement",
            "--json",
        ],
    );
    let plan = temp.path().join("plan.json");
    fs::write(
        &plan,
        r#"{"goal":"ship","days":7,"items":[
            {"title":"Login","goal_item":true},
            {"title":"reuse","existing_key":"S-1","goal_item":true}
        ]}"#,
    )
    .expect("plan");
    let applied = scrum_json(
        &state,
        &config,
        &project,
        &["plan", "--from", plan.to_str().unwrap(), "--json"],
    );
    assert_eq!(applied["items"][0]["goal_item"], true);
    assert_eq!(applied["reused"][0]["goal_item"], true);
    assert_eq!(applied["reused"][0]["kind"], "improvement");
}

// ---------------------------------------------------------------------------
// M10: Product Goal, Definition of Ready and refinement
// ---------------------------------------------------------------------------

/// A planner backend that ignores its input and prints `reply`.
fn fake_planner(dir: &Path, reply: &str) -> PathBuf {
    let script = dir.join("fake-planner");
    let reply_file = dir.join("fake-planner-reply.json");
    fs::write(&reply_file, reply).expect("reply");
    fs::write(
        &script,
        format!("#!/bin/sh\ncat '{}'\n", reply_file.display()),
    )
    .expect("script");
    let mut permissions = fs::metadata(&script).expect("stat").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&script, permissions).expect("chmod");
    script
}

#[test]
fn product_goal_has_one_active_goal_and_keeps_history() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");

    let goal = scrum_json(
        &state,
        &config,
        &project,
        &["boards", "goal", "set", "Fastest notes app", "--json"],
    );
    assert_eq!(goal["state"], "active");
    let second = scrum(
        &state,
        &config,
        &project,
        &["boards", "goal", "set", "Other"],
    );
    assert!(!second.status.success());
    assert!(String::from_utf8_lossy(&second.stderr).contains("achieved or abandoned"));

    scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "start", "--name", "s1", "--json"],
    );
    let review = scrum_json(
        &state,
        &config,
        &project,
        &["sprint", "review", "--print", "--json"],
    );
    assert_eq!(review["product_goal"], "Fastest notes app");

    let achieved = scrum_json(
        &state,
        &config,
        &project,
        &[
            "boards",
            "goal",
            "achieve",
            "--note",
            "shipped v1",
            "--json",
        ],
    );
    assert_eq!(achieved["state"], "achieved");
    scrum_json(
        &state,
        &config,
        &project,
        &["boards", "goal", "set", "Sync everywhere", "--json"],
    );
    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["boards", "goal", "show", "--json"],
    );
    assert_eq!(shown["active"]["text"], "Sync everywhere");
    assert_eq!(shown["history"][0]["text"], "Fastest notes app");
    assert_eq!(shown["history"][0]["note"], "shipped v1");

    // Product Goals survive a backup round trip.
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "keep me", "--json"],
    );
    let backup = temp.path().join("backup.json");
    scrum(
        &state,
        &config,
        &project,
        &["backup", "--out", backup.to_str().unwrap()],
    );
    let restored = scrum(
        &state,
        &config,
        &project,
        &[
            "restore",
            "--from",
            backup.to_str().unwrap(),
            "--as-slug",
            "copy",
        ],
    );
    assert!(restored.status.success(), "{restored:?}");
    let copy = scrum_json(
        &state,
        &config,
        &project,
        &["--board", "copy", "boards", "goal", "show", "--json"],
    );
    assert_eq!(copy["active"]["text"], "Sync everywhere");
}

#[test]
fn definition_of_ready_gates_backlog_to_ready_and_refine_fixes_it() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let planner = fake_planner(
        temp.path(),
        r#"{"acceptance":"- exports a CSV\n- includes headers","points":13,
            "split":[{"title":"CSV writer","points":5},{"title":"Export button","kind":"story","points":3}],
            "notes":"split to fit the sprint"}"#,
    );
    write_config(
        &config,
        &format!(
            "[dor]\nrequire_acceptance = true\nrequire_points = true\nenforce = \"block\"\n\
             [sprint_planner]\ncommand = \"{}\"\nargs = [\"--fake\"]\n",
            planner.display()
        ),
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "Export data", "--json"],
    );

    let refused = scrum(&state, &config, &project, &["item", "move", "S-1", "ready"]);
    assert!(!refused.status.success(), "{refused:?}");
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("no acceptance criteria"), "{stderr}");
    assert!(stderr.contains("item refine S-1"), "{stderr}");

    let not_ready = scrum_json(
        &state,
        &config,
        &project,
        &["item", "list", "--not-ready", "--json"],
    );
    assert_eq!(not_ready.as_array().unwrap().len(), 1);
    let shown = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert_eq!(shown["dor"]["ready"], false);

    // Without --apply and without a terminal nothing is written.
    let preview = scrum_json(
        &state,
        &config,
        &project,
        &["item", "refine", "S-1", "--json"],
    );
    assert_eq!(preview["applied"], false);
    assert_eq!(preview["refinement"]["points"], 13);
    let unchanged = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-1", "--json"],
    );
    assert!(unchanged["item"]["acceptance"].is_null());

    let applied = scrum_json(
        &state,
        &config,
        &project,
        &["item", "refine", "S-1", "--apply", "--json"],
    );
    assert_eq!(applied["applied"], true);
    assert_eq!(applied["item"]["points"], 13);
    assert_eq!(applied["children"].as_array().unwrap().len(), 2);
    assert_eq!(applied["children"][1]["kind"], "story");
    let child = scrum_json(
        &state,
        &config,
        &project,
        &["item", "show", "S-2", "--json"],
    );
    assert_eq!(child["hierarchy"]["parent"], "S-1");

    let ready = scrum_json(
        &state,
        &config,
        &project,
        &["item", "move", "S-1", "ready", "--json"],
    );
    assert_eq!(ready["status"], "ready");

    // A hand-written refinement can be applied without a planner.
    let file = temp.path().join("refine.json");
    fs::write(&file, r#"{"acceptance":"- done","points":2}"#).expect("file");
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "Tiny", "--json"],
    );
    let from_file = scrum_json(
        &state,
        &config,
        &project,
        &[
            "item",
            "refine",
            "S-4",
            "--from",
            file.to_str().unwrap(),
            "--apply",
            "--json",
        ],
    );
    assert_eq!(from_file["item"]["points"], 2);
}

#[test]
fn item_estimate_collects_independent_estimates() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    let planner = fake_planner(temp.path(), r#"{"points":5,"rationale":"medium"}"#);
    write_config(
        &config,
        &format!(
            "[sprint_planner]\ncommand = \"{}\"\nargs = [\"--fake\"]\n",
            planner.display()
        ),
    );
    scrum_json(
        &state,
        &config,
        &project,
        &["item", "new", "Estimate me", "--json"],
    );
    let estimates = scrum_json(
        &state,
        &config,
        &project,
        &["item", "estimate", "S-1", "--runs", "3", "--json"],
    );
    assert_eq!(estimates["estimates"].as_array().unwrap().len(), 3);
    assert_eq!(estimates["spread"]["median"], 5);
    assert_eq!(estimates["spread"]["diverges"], false);
    // Estimating never writes the points.
    assert!(estimates["current_points"].is_null());
}

// ---------------------------------------------------------------------------
// M11: cancellation, scope, forecast, aging and impediments
// ---------------------------------------------------------------------------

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
