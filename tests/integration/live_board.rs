//! Which builds may open the live board, the database in the default place.

use std::path::Path;
use std::process::{Command, Output};

const DEFAULT_DATABASE: &str = ".local/state/herdr/plugins/maybewaityou.scrum/scrum.db";

/// Run without `HERDR_PLUGIN_STATE_DIR`. `home` stands in for the user's home
/// directory, so not even a missing guard reaches the real board.
fn scrum_without_state_dir(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_herdr-scrum"))
        .args(args)
        .current_dir(home)
        .env("HOME", home)
        .env("HERDR_BIN_PATH", home.join("no-herdr"))
        .env_remove("HERDR_PLUGIN_STATE_DIR")
        .env_remove("HERDR_PLUGIN_CONFIG_DIR")
        .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
        .output()
        .expect("run herdr-scrum")
}

#[cfg(debug_assertions)]
#[test]
fn a_debug_build_refuses_to_open_the_live_board() {
    let home = tempfile::tempdir().expect("tempdir");
    let database = home.path().join(DEFAULT_DATABASE);

    let output = scrum_without_state_dir(home.path(), &["item", "new", "probe"]);
    assert!(!output.status.success(), "must refuse: {output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    for expected in [
        database.to_str().expect("utf-8 path"),
        r#"T=$(mktemp -d) && mkdir "$T/state" "$T/config""#,
        r#"HERDR_PLUGIN_STATE_DIR="$T/state" HERDR_PLUGIN_CONFIG_DIR="$T/config" cargo run"#,
    ] {
        assert!(stderr.contains(expected), "no `{expected}` in: {stderr}");
    }

    // Diagnostics still run, and say why there is no database.
    let output = scrum_without_state_dir(home.path(), &["doctor"]);
    assert!(output.status.success(), "doctor must not fail: {output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("database: ERROR a debug build"),
        "stdout: {stdout}"
    );

    assert!(!database.exists(), "the database must not be created");
}

/// Only `cargo test --release` runs this one.
#[cfg(not(debug_assertions))]
#[test]
fn a_release_build_opens_the_live_board() {
    let home = tempfile::tempdir().expect("tempdir");

    let output = scrum_without_state_dir(home.path(), &["item", "new", "probe"]);
    assert!(output.status.success(), "must open: {output:?}");
    assert!(home.path().join(DEFAULT_DATABASE).exists());
}
