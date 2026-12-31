//! Scripts that tests write and then run. The integration tests include this
//! file as well.

use std::path::Path;
use std::process::Command;

/// Write an executable script to `path`. A link there is replaced: the file that it
/// points to may be in use by other tests.
///
/// A child process writes it, because Linux refuses to run a file that is open
/// for writing ("Text file busy"). If this process opened the file, a child that
/// another test starts at the same time would inherit the handle, and could
/// still hold it when the script is run.
pub fn write_script(path: impl AsRef<Path>, body: impl AsRef<str>) {
    let path = path.as_ref();
    let _ = std::fs::remove_file(path);
    // Not through a pipe: on macOS, other children can inherit that, and the
    // shell would then wait for them.
    let status = Command::new("/bin/sh")
        .args(["-c", r#"printf '%s' "$2" > "$1" && chmod 755 "$1""#, "sh"])
        .arg(path)
        .arg(body.as_ref())
        .status()
        .expect("run sh");
    assert!(status.success(), "write {}: {status}", path.display());
}

/// The condition of a shell loop that goes on until the test ends: that has removed its
/// directory `dir` then, or the process of the tests is gone.
///
/// A script that is to stand still waits like this. Otherwise it stays forever, and whoever waits
/// for it as well, when a test fails or is killed before it has ended what it started.
pub fn while_test_runs(dir: &Path) -> String {
    let tests = std::process::id();
    format!("[ -d '{}' ] && kill -0 {tests} 2>/dev/null", dir.display())
}

/// A shell loop that waits for at most `secs` seconds, and ends at once if the test does: its
/// directory `dir` is gone then, or the process of the tests is not there any more.
///
/// A script that tests a timeout has to end by itself while the test runs as well. Otherwise a
/// program that waited for it instead of stopping it would make the test wait forever, instead of
/// failing after `secs` seconds, as it did when the script was `sleep`.
pub fn for_at_most(secs: u32, dir: &Path) -> String {
    let test_runs = while_test_runs(dir);
    format!(
        "for _ in $(seq {}); do {test_runs} || exit 1; sleep 0.05; done",
        u64::from(secs) * 20
    )
}
