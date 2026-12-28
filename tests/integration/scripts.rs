//! Shell scripts that Herdr runs for the plugin.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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
