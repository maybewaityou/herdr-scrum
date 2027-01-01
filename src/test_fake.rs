//! Scripts that stand for a program in the unit tests, such as `herdr` or `git`.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::test_script::write_script;

/// Write a script for `sh` to `path` that the test runs there. A link there is replaced, as
/// [`write_script`] does it.
///
/// macOS examines every file before it runs it for the first time, which takes a quarter of a
/// second, and most tests run theirs only once or twice. So there, all of them are the same
/// file, which goes on with what is in `NAME.body` next to it. It is read-only, because whoever
/// wrote to one of them would change them all: call this again for that.
pub fn write_fake(path: impl AsRef<Path>, script: impl AsRef<str>) {
    let (path, script) = (path.as_ref(), script.as_ref());
    assert!(script.starts_with("#!/bin/sh\n"), "for another shell");
    if !cfg!(target_os = "macos") {
        return write_script(path, script);
    }
    let _ = std::fs::remove_file(path);
    let mut body = path.as_os_str().to_owned();
    body.push(".body");
    std::fs::write(&body, script).expect("write the script");
    // Another file system cannot have a link to it.
    if std::fs::hard_link(only_file(), path).is_err() {
        write_script(path, script);
    }
}

/// The file that all of them are. It stays next to the program of the tests, so that macOS knows
/// it the next time as well.
fn only_file() -> &'static Path {
    static FILE: OnceLock<PathBuf> = OnceLock::new();
    FILE.get_or_init(|| {
        let tests = std::env::current_exe().expect("the program of the tests");
        let file = tests.with_file_name("fake-of-the-tests");
        if !file.exists() {
            let own = tests.with_file_name(format!("fake-of-{}", std::process::id()));
            write_script(&own, "#!/bin/sh\n. \"$0.body\"\n");
            let read_only = std::fs::Permissions::from_mode(0o555);
            std::fs::set_permissions(&own, read_only).expect("chmod");
            // Other tests that run now may have been faster, with the same file.
            let _ = std::fs::hard_link(&own, &file);
            std::fs::remove_file(&own).expect("remove");
        }
        file
    })
}
