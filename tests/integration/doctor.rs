//! `doctor`: herdr detection and config validation.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use crate::common::{fake_herdr, fixture, scrum_json, scrum_with_fake, write_config};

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

#[test]
fn doctor_names_overrides_for_boards_that_do_not_exist() {
    let temp = tempfile::tempdir().expect("tempdir");
    let state = temp.path().join("state");
    let config = temp.path().join("config");
    let project = temp.path().join("demo-project");
    fs::create_dir_all(&project).expect("project dir");
    write_config(
        &config,
        "[boards.demo-project]\nworkspace_mode = \"worktree\"\n\
         [boards.demo-projet.worktree]\nbase_branch = \"develop\"\n",
    );
    let (herdr, log) = fake_herdr(temp.path());
    let doctor = || {
        let output = scrum_with_fake(&state, &config, &project, &herdr, &log, None, &["doctor"]);
        assert!(output.status.success(), "doctor failed: {output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let unknown = |slug: &str| format!("[boards.{slug}]: WARNING no board with this slug exists");

    // Without any board, every override is still without effect.
    let stdout = doctor();
    assert!(stdout.contains(&unknown("demo-project")), "{stdout}");
    assert!(stdout.contains(&unknown("demo-projet")), "{stdout}");

    scrum_json(&state, &config, &project, &["item", "new", "x", "--json"]);
    let stdout = doctor();
    assert!(!stdout.contains(&unknown("demo-project")), "{stdout}");
    assert!(stdout.contains(&unknown("demo-projet")), "{stdout}");
}
