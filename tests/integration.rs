use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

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
