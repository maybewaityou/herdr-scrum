//! Puts the commit into the version that `--version` and `doctor` show.
#![allow(clippy::disallowed_macros, reason = "Cargo reads all of this output")]

use std::env;
use std::process::Command;

fn main() {
    // Without any such line, Cargo runs this again after every changed file.
    println!("cargo::rerun-if-changed=build.rs");

    let version = env::var("CARGO_PKG_VERSION").expect("set by Cargo");
    // The checks use debug builds. With the commit in them, each commit would
    // compile everything for Clippy and the tests again.
    let build = if env::var("PROFILE").as_deref() == Ok("release") {
        commit()
    } else {
        Some("debug".to_string())
    };
    let version = match build {
        Some(build) => format!("{version} ({build})"),
        None => version,
    };
    println!("cargo::rustc-env=HERDR_SCRUM_VERSION={version}");
}

/// The commit that is checked out, or `None` if Git cannot tell.
fn commit() -> Option<String> {
    // Git adds a line to this file whenever HEAD moves. `HEAD` itself stays the
    // same after a commit on a branch, and the file of the branch may be packed.
    // Cargo runs this every time if the file is missing, as with
    // `core.logAllRefUpdates = false`: slower, but never the wrong commit.
    let log = git(&["--git-path", "logs/HEAD"])?;
    println!("cargo::rerun-if-changed={log}");
    git(&["--short", "HEAD"])
}

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        // Only the repository of this directory counts, not one further up that
        // the sources were unpacked into. In a worktree `.git` is a file, which
        // Git follows.
        .args(["--git-dir=.git", "rev-parse"])
        .args(args)
        .output()
        .ok()?;
    let answer = String::from_utf8(output.stdout).ok()?;
    let answer = answer.trim();
    (output.status.success() && !answer.is_empty()).then(|| answer.to_string())
}
