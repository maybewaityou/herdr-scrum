//! Shell scripts that Herdr runs for the plugin.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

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
    let output = Command::new("sh")
        .arg("scripts/refresh-cli-link.sh")
        .current_dir(checkout)
        .env("HOME", home)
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
