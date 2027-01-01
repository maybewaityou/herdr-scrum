//! Writing a file as a whole or not at all through a temporary file beside it, and deleting the
//! temporary files that killed processes leave behind.

use std::fs::Permissions;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The end of the name of a file that is still being written. What is between the name that it
/// will have and this tells two processes apart that write at the same time.
pub(super) const PARTIAL: &str = ".tmp";

/// How many random alphanumeric characters `tempfile` puts between the name of a file and
/// `.tmp`.
const RANDOM_CHARS: usize = 6;

/// How old one is that nobody writes any more. Writing takes seconds at most.
pub(super) const ABANDONED_AFTER: Duration = Duration::from_secs(10 * 60);

/// Write `contents` to `path` as a whole or not at all: the text goes into a temporary file
/// beside it, which is renamed over it. A temporary file that a killed write of the same target
/// left is deleted first, once nobody has written it for [`ABANDONED_AFTER`]. A file that
/// `path` replaces keeps `permissions` when given.
pub(super) fn write_whole_file(
    path: &Path,
    contents: &str,
    permissions: Option<Permissions>,
) -> std::io::Result<()> {
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    remove_abandoned_files(
        dir,
        |candidate| is_partial_of(candidate, &name),
        ABANDONED_AFTER,
    );
    // It is deleted again if anything fails from here on.
    let mut file = tempfile::Builder::new()
        .prefix(&format!("{name}."))
        .suffix(PARTIAL)
        .rand_bytes(RANDOM_CHARS)
        // Like any other file, and not only for the user.
        .permissions(Permissions::from_mode(0o666))
        .tempfile_in(dir)?;
    if let Some(permissions) = permissions {
        file.as_file().set_permissions(permissions)?;
    }
    file.write_all(contents.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// Whether `name` is that of a temporary file that [`write_whole_file`] writes for the target
/// named `target`: its name, a dot, [`RANDOM_CHARS`] alphanumeric characters and [`PARTIAL`].
fn is_partial_of(name: &str, target: &str) -> bool {
    let Some(rest) = name.strip_prefix(&format!("{target}.")) else {
        return false;
    };
    let Some(random) = rest.strip_suffix(PARTIAL) else {
        return false;
    };
    random.len() == RANDOM_CHARS && random.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Delete the files in `dir` whose names match that nobody has written to for `age`.
pub(super) fn remove_abandoned_files(dir: &Path, matches: impl Fn(&str) -> bool, age: Duration) {
    let partial = matching_files(dir, matches);
    for (path, modified) in partial.unwrap_or_default() {
        if modified.elapsed().is_ok_and(|elapsed| elapsed >= age) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The files in `dir` whose names match, and when they were written.
pub(super) fn matching_files(
    dir: &Path,
    matches: impl Fn(&str) -> bool,
) -> std::io::Result<Vec<(PathBuf, SystemTime)>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !path.is_file() || !matches(name) {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        files.push((path, modified));
    }
    Ok(files)
}
