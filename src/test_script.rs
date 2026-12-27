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
