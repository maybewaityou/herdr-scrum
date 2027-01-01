//! Shell scripts that Herdr runs for the plugin.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use crate::common::with_git;

/// `scripts/refresh-cli-link.sh` as it lies in one installation of the plugin.
fn install(root: &Path, number: &str) -> PathBuf {
    let checkout = root
        .join("github-installations/me.scrum-1a2b")
        .join(number)
        .join("checkout");
    fs::create_dir_all(checkout.join("scripts")).expect("checkout");
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/refresh-cli-link.sh"),
        checkout.join("scripts/refresh-cli-link.sh"),
    )
    .expect("copy the script");
    checkout
}

/// Run it the way Herdr runs a build step of the installation in `checkout`.
fn build(checkout: &Path, home: &Path) {
    let output = with_git("sh")
        .arg("scripts/refresh-cli-link.sh")
        .current_dir(checkout)
        .env("HOME", home)
        .env_remove("HERDR_PLUGIN_STATE_DIR")
        .output()
        .expect("run the script");
    assert!(output.status.success(), "aborts the install: {output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
}

#[test]
fn an_update_moves_the_cli_link_to_the_new_build() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = fs::canonicalize(temp.path()).expect("root");
    let link = root.join(".local/bin/herdr-scrum");
    fs::create_dir_all(link.parent().unwrap()).expect("bin dir");
    let old = install(&root, "100-0").join("target/release/herdr-scrum");
    let new = install(&root, "200-0");

    symlink(&old, &link).expect("link");
    build(&new, &root);

    assert_eq!(
        fs::read_link(&link).expect("still a link"),
        new.join("target/release/herdr-scrum")
    );
}

#[test]
fn an_update_moves_the_link_of_the_background_timer() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = fs::canonicalize(temp.path()).expect("root");
    let link = root.join(".local/state/herdr/plugins/maybewaityou.scrum/watch/herdr-scrum");
    fs::create_dir_all(link.parent().unwrap()).expect("watch dir");
    let old = install(&root, "100-0").join("target/release/herdr-scrum");
    let new = install(&root, "200-0");

    symlink(&old, &link).expect("link");
    build(&new, &root);

    assert_eq!(
        fs::read_link(&link).expect("still a link"),
        new.join("target/release/herdr-scrum")
    );
    assert!(!root.join(".local/bin").exists(), "no other link was made");
}

#[test]
fn an_update_leaves_every_other_cli_alone() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = fs::canonicalize(temp.path()).expect("root");
    let link = root.join(".local/bin/herdr-scrum");
    let new = install(&root, "200-0");

    build(&new, &root);
    assert!(!link.exists(), "no link was asked for");

    fs::create_dir_all(link.parent().unwrap()).expect("bin dir");
    let own_build = root.join("src/herdr-scrum/target/release/herdr-scrum");
    symlink(&own_build, &link).expect("link to a development build");
    build(&new, &root);
    assert_eq!(fs::read_link(&link).expect("link"), own_build);

    fs::remove_file(&link).expect("unlink");
    fs::write(&link, "a copy").expect("a real file");
    build(&new, &root);
    assert_eq!(fs::read_to_string(&link).expect("file"), "a copy");
}

/// `skills/herdr-scrum/scripts/scrum.sh` in a checkout of its own under `root`.
fn skill_script(root: &Path) -> PathBuf {
    let script = root.join("skills/herdr-scrum/scripts/scrum.sh");
    fs::create_dir_all(script.parent().unwrap()).expect("skill dir");
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("skills/herdr-scrum/scripts/scrum.sh"),
        &script,
    )
    .expect("copy the script");
    script
}

/// A program at `path` that prints `marker` and its arguments.
fn fake_binary(path: &Path, marker: &str) {
    fs::create_dir_all(path.parent().unwrap()).expect("binary dir");
    fs::write(
        path,
        format!("#!/bin/sh\nprintf '%s %s\\n' '{marker}' \"$*\"\n"),
    )
    .expect("binary");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("executable");
}

/// Run `scrum.sh` in `cwd` with a clean environment and no `herdr-scrum` on `PATH`.
fn run_wrapper(script: &Path, home: &Path, cwd: &Path) -> Output {
    Command::new("/bin/sh")
        .arg(script)
        .args(["item", "list", "--sprint", "current", "--json"])
        .current_dir(cwd)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("run scrum.sh")
}

#[test]
fn the_wrapper_finds_an_installed_plugin_off_the_path() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = fs::canonicalize(temp.path()).expect("root");
    let home = root.join("home");
    let script = skill_script(&root.join("skill"));
    let plugin = home.join(
        ".config/herdr/plugins/github-installations/maybewaityou.scrum/100-0/checkout/\
         target/release/herdr-scrum",
    );
    fake_binary(&plugin, "plugin");
    let project = root.join("project");
    fake_binary(&project.join("target/release/herdr-scrum"), "cwd");

    let output = run_wrapper(&script, &home, &project);
    assert!(output.status.success(), "{output:?}");
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "plugin item list --sprint current --json\n"
    );
}

#[test]
fn the_wrapper_does_not_run_a_binary_from_the_current_directory() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = fs::canonicalize(temp.path()).expect("root");
    let home = root.join("home");
    fs::create_dir_all(&home).expect("home");
    let script = skill_script(&root.join("skill"));
    let project = root.join("project");
    fake_binary(&project.join("target/release/herdr-scrum"), "cwd");

    let output = run_wrapper(&script, &home, &project);
    assert_eq!(output.status.code(), Some(127), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("cannot find the herdr-scrum binary"),
        "{stderr}"
    );
}

/// What `scripts/show-diff.sh` prints around `command`, when nobody presses a key.
fn show_diff(command: &str) -> String {
    let output = Command::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/show-diff.sh"))
        .env("HERDR_SCRUM_DIFF_COMMAND", command)
        .stdin(Stdio::null())
        .output()
        .expect("run the script");
    assert!(output.stderr.is_empty(), "{output:?}");
    String::from_utf8(output.stdout).expect("utf-8")
}

#[test]
fn the_diff_pane_closes_after_a_tool_that_was_used() {
    assert_eq!(show_diff("sleep 2.1; echo shown"), "shown\n");
}

/// That is how Git ends when the pager is left before it has read everything.
#[test]
fn the_diff_pane_closes_after_leaving_a_long_diff_early() {
    assert_eq!(show_diff("sleep 2.1; kill -PIPE $$"), "");
}

#[test]
fn the_diff_pane_stays_when_the_tool_ends_at_once() {
    let output = show_diff("echo shown");
    assert!(output.starts_with("shown\n\necho shown\n"), "{output}");
    assert!(output.contains("Exit code 0. Press Enter"), "{output}");
}

#[test]
fn the_diff_pane_stays_when_the_tool_fails() {
    let output = show_diff("sleep 2.1; exit 4");
    assert!(output.contains("Exit code 4. Press Enter"), "{output}");
}
