//! The commit in `--version` and `doctor`, and when it makes Cargo compile again.

use std::fs;
use std::path::Path;
use std::process::Command;

use crate::common::{git, git_init, scrum, with_git};

#[test]
fn version_and_doctor_show_the_same_build() {
    let temp = tempfile::tempdir().expect("tempdir");
    let run = |command: &str| {
        let output = scrum(temp.path(), temp.path(), temp.path(), &[command]);
        assert!(output.status.success(), "{command}: {output:?}");
        String::from_utf8(output.stdout).expect("utf-8")
    };

    let version = run("--version");
    // Scripts read the number as the second word.
    let words: Vec<_> = version.split_whitespace().collect();
    assert_eq!(words[..2], ["herdr-scrum", env!("CARGO_PKG_VERSION")]);
    if cfg!(debug_assertions) {
        assert_eq!(words[2..], ["(debug)"]);
    }
    assert_eq!(run("doctor").lines().next(), Some(version.trim_end()));
}

/// A package with our `build.rs` that prints the version, because building
/// herdr-scrum itself takes too long.
fn package(dir: &Path) {
    fs::create_dir_all(dir.join("src")).expect("create package");
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("build.rs"),
        dir.join("build.rs"),
    )
    .expect("copy build.rs");
    for (file, content) in [
        (
            "Cargo.toml",
            "[package]\nname = \"probe\"\nversion = \"1.2.3\"\nedition = \"2024\"\n[workspace]\n",
        ),
        (
            "src/main.rs",
            "fn main() { println!(\"{}\", env!(\"HERDR_SCRUM_VERSION\")); }\n",
        ),
        (".gitignore", "/target\n/Cargo.lock\n"),
    ] {
        fs::write(dir.join(file), content).expect("write package");
    }
}

/// Build the package. Returns the version, and whether Cargo compiled anything.
fn build(dir: &Path, profile: &str) -> (String, bool) {
    let output = with_git(env!("CARGO"))
        .args(["build", "--offline", "--profile", profile])
        .arg("--target-dir")
        .arg(dir.join("target"))
        .current_dir(dir)
        .env_remove("CARGO_BUILD_TARGET")
        .output()
        .expect("run cargo");
    let messages = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "cargo build: {messages}");

    let directory = if profile == "dev" { "debug" } else { profile };
    let program = dir.join("target").join(directory).join("probe");
    let printed = Command::new(program).output().expect("run probe").stdout;
    let version = String::from_utf8(printed).expect("utf-8");
    (version.trim().to_string(), messages.contains("Compiling"))
}

fn commit(dir: &Path) {
    git(dir, &["commit", "-q", "--allow-empty", "-m", "change"]);
}

fn expected(dir: &Path) -> String {
    format!("1.2.3 ({})", git(dir, &["rev-parse", "--short", "HEAD"]))
}

/// Build a release before and after a commit in `dir`.
fn assert_follows_commits(dir: &Path) {
    assert_eq!(build(dir, "release"), (expected(dir), true));
    assert_eq!(build(dir, "release"), (expected(dir), false));
    commit(dir);
    assert_eq!(build(dir, "release"), (expected(dir), true));
    assert_eq!(build(dir, "release"), (expected(dir), false));
}

#[test]
fn a_release_shows_its_commit_and_is_compiled_again_only_after_a_new_one() {
    let temp = tempfile::tempdir().expect("tempdir");
    let repo = temp.path().join("repo");
    package(&repo);
    git_init(&repo);
    // The branch has no file of its own then.
    git(&repo, &["pack-refs", "--all"]);
    assert_follows_commits(&repo);
}

#[test]
fn a_release_shows_the_commit_of_its_worktree() {
    let temp = tempfile::tempdir().expect("tempdir");
    let repo = temp.path().join("repo");
    fs::create_dir(&repo).expect("create repository");
    git_init(&repo);
    let worktree = temp.path().join("worktree");
    let path = worktree.to_str().expect("utf-8 path");
    git(&repo, &["worktree", "add", "-q", "-b", "item", path]);
    package(&worktree);
    commit(&worktree);
    assert_follows_commits(&worktree);

    // What happens in another checkout does not matter here.
    commit(&repo);
    assert_eq!(build(&worktree, "release"), (expected(&worktree), false));
}

#[test]
fn a_debug_build_is_not_compiled_again_after_a_commit() {
    let temp = tempfile::tempdir().expect("tempdir");
    package(temp.path());
    git_init(temp.path());
    let version = "1.2.3 (debug)".to_string();
    assert_eq!(build(temp.path(), "dev"), (version.clone(), true));
    commit(temp.path());
    assert_eq!(build(temp.path(), "dev"), (version, false));
}

#[test]
fn a_release_without_git_shows_only_the_number() {
    let temp = tempfile::tempdir().expect("tempdir");
    // The sources were unpacked into some other repository.
    git_init(temp.path());
    let sources = temp.path().join("sources");
    package(&sources);
    assert_eq!(build(&sources, "release"), ("1.2.3".to_string(), true));
    assert_eq!(build(&sources, "release"), ("1.2.3".to_string(), false));
}
