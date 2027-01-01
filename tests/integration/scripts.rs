//! Shell scripts that Herdr runs for the plugin.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use crate::common::{start, with_git};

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
    start("/bin/sh")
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
    let output = start(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/show-diff.sh"))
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

/// `scripts/integration-shard.sh` with a fake `cargo` from `bin` on `PATH`. The fake takes its
/// `--list` output from `list`.
fn shard_command(bin: &Path, list: &Path) -> Command {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/integration-shard.sh");
    let mut command = start(script);
    let path = std::env::var("PATH").unwrap_or_default();
    command
        .env("PATH", format!("{}:{path}", bin.display()))
        .env("FAKE_CARGO_LIST", list)
        .env_remove("FAKE_CARGO_FAIL");
    command
}

/// A `cargo` in `bin` that answers `--list` with the file named by `FAKE_CARGO_LIST` and
/// otherwise prints each argument on a line. With `FAKE_CARGO_FAIL=1` it fails as a build does.
fn fake_cargo(bin: &Path) {
    fs::create_dir_all(bin).expect("bin dir");
    let path = bin.join("cargo");
    fs::write(
        &path,
        r#"#!/bin/sh
if [ "${FAKE_CARGO_FAIL:-}" = 1 ]; then
  echo "fake cargo: failed" >&2
  exit 101
fi
for arg in "$@"; do
  if [ "$arg" = "--list" ]; then
    cat "$FAKE_CARGO_LIST"
    exit 0
  fi
done
printf '%s\n' "$@"
"#,
    )
    .expect("fake cargo");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("executable");
}

/// What `cargo test --test integration -- --list` prints for these tests.
fn write_list(path: &Path, names: &[&str]) {
    let mut text = String::new();
    for name in names {
        text.push_str(name);
        text.push_str(": test\n");
    }
    text.push('\n');
    text.push_str(&names.len().to_string());
    text.push_str(" tests, 0 benchmarks\n");
    fs::write(path, text).expect("write list");
}

#[test]
fn the_shards_hold_every_listed_test_once() {
    let temp = tempfile::tempdir().expect("tempdir");
    let bin = temp.path().join("bin");
    fake_cargo(&bin);
    let list = temp.path().join("list");
    let names = [
        "agent::a",
        "agent::a_more",
        "agent::b",
        "docs::pages",
        "items::create",
        "items::create_long",
        "start::queue",
        "start::run",
    ];
    write_list(&list, &names);

    let mut dealt = Vec::new();
    for shard in 1..=3 {
        let output = shard_command(&bin, &list)
            .arg(shard.to_string())
            .args(["3", "--print"])
            .output()
            .expect("run the script");
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let text = String::from_utf8(output.stdout).expect("utf-8");
        let tests: Vec<String> = text.lines().map(str::to_string).collect();
        assert!(!tests.is_empty(), "shard {shard} is empty");
        dealt.extend(tests);
    }

    let mut expected: Vec<String> = names.iter().map(|name| name.to_string()).collect();
    expected.sort();
    assert_eq!(
        dealt.len(),
        expected.len(),
        "duplicates or missing: {dealt:?}"
    );
    dealt.sort();
    assert_eq!(dealt, expected);
}

#[test]
fn a_shard_fails_without_a_list_or_when_a_shard_is_empty() {
    let temp = tempfile::tempdir().expect("tempdir");
    let bin = temp.path().join("bin");
    fake_cargo(&bin);
    let list = temp.path().join("list");

    let failed = shard_command(&bin, &list)
        .args(["1", "3", "--print"])
        .env("FAKE_CARGO_FAIL", "1")
        .output()
        .expect("run the script");
    assert!(!failed.status.success(), "{failed:?}");
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(
        stderr.contains("cannot list the integration tests"),
        "{stderr}"
    );

    write_list(&list, &[]);
    let empty = shard_command(&bin, &list)
        .args(["1", "3", "--print"])
        .output()
        .expect("run the script");
    assert!(!empty.status.success(), "{empty:?}");
    let stderr = String::from_utf8_lossy(&empty.stderr);
    assert!(
        stderr.contains("the list of integration tests is empty"),
        "{stderr}"
    );

    write_list(&list, &["a::one", "a::two"]);
    let incomplete = shard_command(&bin, &list)
        .args(["1", "3", "--print"])
        .output()
        .expect("run the script");
    assert!(!incomplete.status.success(), "{incomplete:?}");
    assert!(incomplete.stdout.is_empty(), "{incomplete:?}");
    let stderr = String::from_utf8_lossy(&incomplete.stderr);
    assert!(stderr.contains("shard 3 of 3 is empty"), "{stderr}");
}

#[test]
fn a_shard_passes_its_tests_and_arguments_to_cargo() {
    let temp = tempfile::tempdir().expect("tempdir");
    let bin = temp.path().join("bin");
    fake_cargo(&bin);
    let list = temp.path().join("list");
    write_list(&list, &["a::one", "a::two", "b::one", "b::two", "c::one"]);

    let printed = shard_command(&bin, &list)
        .args(["2", "3", "--print"])
        .output()
        .expect("print shard");
    assert!(printed.status.success(), "{printed:?}");
    let chosen = String::from_utf8(printed.stdout).expect("utf-8");
    let chosen: Vec<String> = chosen.lines().map(str::to_string).collect();
    assert!(!chosen.is_empty());

    let output = shard_command(&bin, &list)
        .args(["2", "3", "--test-threads=2"])
        .output()
        .expect("run the shard");
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let text = String::from_utf8(output.stdout).expect("utf-8");
    let arguments: Vec<String> = text.lines().map(str::to_string).collect();

    let mut expected = vec!["test", "--test", "integration", "--locked", "--", "--exact"];
    expected.extend(chosen.iter().map(String::as_str));
    expected.push("--test-threads=2");
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    assert_eq!(arguments, expected);
}
