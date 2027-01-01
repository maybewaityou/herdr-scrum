//! Writing a file as a whole or not at all through a temporary file beside it, changing one that
//! others write as well, and deleting the temporary files that killed processes leave behind.

use std::fs::{self, File, Permissions, TryLockError};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, bail};

use super::file_lock::FileLock;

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
) -> io::Result<()> {
    write_whole_file_if(path, contents, permissions, || Ok(true)).map(|_| ())
}

/// A temporary file beside `path` that holds the whole of some contents and waits to take
/// `path`'s place. Dropping it without publishing deletes it; the directories that the caller
/// had to make for it are the caller's to clean up.
pub(super) struct PreparedFile {
    file: tempfile::NamedTempFile,
}

impl PreparedFile {
    /// Replace `path` with the prepared file.
    pub(super) fn persist(self, path: &Path) -> io::Result<()> {
        self.file
            .persist(path)
            .map(|_| ())
            .map_err(|error| error.error)
    }

    /// Replace `path` with the prepared file, but never one that appeared meanwhile. Returns
    /// whether it was written; `false` when `path` exists.
    pub(super) fn persist_new(self, path: &Path) -> io::Result<bool> {
        match self.file.persist_noclobber(path) {
            Ok(_) => Ok(true),
            Err(error) if error.error.kind() == ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(error.error),
        }
    }
}

/// Fill a temporary file beside `path` with all of `contents`, ready to take `path`'s place
/// with [`PreparedFile::persist`] or [`PreparedFile::persist_new`]. Nothing at `path` changes
/// until then.
pub(super) fn prepare_whole_file(
    path: &Path,
    contents: &str,
    permissions: Option<Permissions>,
) -> io::Result<PreparedFile> {
    let mut file = temporary_beside(path)?;
    if let Some(permissions) = permissions {
        file.as_file().set_permissions(permissions)?;
    }
    file.write_all(contents.as_bytes())?;
    file.as_file().sync_all()?;
    Ok(PreparedFile { file })
}

/// A temporary file beside `path` that takes its place when it is complete. It is deleted
/// again if anything fails, or if it is not wanted any more.
fn temporary_beside(path: &Path) -> io::Result<tempfile::NamedTempFile> {
    let dir = directory_of(path);
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    remove_abandoned_files(
        dir,
        |candidate| is_partial_of(candidate, &name),
        ABANDONED_AFTER,
    );
    tempfile::Builder::new()
        .prefix(&format!("{name}."))
        .suffix(PARTIAL)
        .rand_bytes(RANDOM_CHARS)
        // Like any other file, and not only for the user.
        .permissions(Permissions::from_mode(0o666))
        .tempfile_in(dir)
}

/// The same if `is_wanted` still says so right before the new file takes its place. Returns
/// whether it has.
fn write_whole_file_if(
    path: &Path,
    contents: &str,
    permissions: Option<Permissions>,
    is_wanted: impl FnOnce() -> io::Result<bool>,
) -> io::Result<bool> {
    let file = prepare_whole_file(path, contents, permissions)?;
    if !is_wanted()? {
        return Ok(false);
    }
    file.persist(path)?;
    Ok(true)
}

fn directory_of(path: &Path) -> &Path {
    path.parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

/// How often to begin again because somebody else has written the file meanwhile.
const ATTEMPTS: usize = 5;

/// How long to wait for another process that is changing a file in the same directory.
const OTHERS_TAKE: Duration = Duration::from_secs(5);

/// Change the text of the file at `path`, which the human edits as well: `change` makes the new
/// text out of the present one, or `None` if that is to stay. One that is not there is empty.
/// Returns whether it has changed.
///
/// What others write meanwhile is never lost: then `change` gets the new text. If `path` is a
/// symbolic link, that stays, and the file that it leads to changes.
pub(super) fn change_file(
    path: &Path,
    mut change: impl FnMut(&str) -> anyhow::Result<Option<String>>,
) -> anyhow::Result<bool> {
    let writing = || format!("write {}", path.display());
    let dir = directory_of(path);
    // Editors know nothing of the lock, but two of these would overwrite each other if both
    // looked at the file before the first of them has written it.
    let _lock = if dir.is_dir() {
        match File::open(dir)
            .map_err(TryLockError::Error)
            .and_then(|dir| FileLock::exclusive_within(dir, OTHERS_TAKE))
        {
            Ok(lock) => Some(lock),
            Err(TryLockError::WouldBlock) => {
                bail!("another process is changing {}; try again", path.display())
            }
            // Not every file system has locks.
            Err(TryLockError::Error(_)) => None,
        }
    } else {
        None
    };
    for _ in 0..ATTEMPTS {
        let file = behind_links(path).with_context(writing)?;
        let before = read_if_there(&file).with_context(|| format!("read {}", path.display()))?;
        let text = before.as_deref().unwrap_or_default();
        let Some(new) = change(text)?.filter(|new| new != text) else {
            return Ok(false);
        };
        let permissions = match &before {
            Some(_) => Some(fs::metadata(&file).with_context(writing)?.permissions()),
            None => None,
        };
        if permissions.as_ref().is_some_and(Permissions::readonly) {
            // A new file could take its place all the same, but nobody has asked for that.
            bail!("{} is read-only", file.display());
        }
        fs::create_dir_all(directory_of(&file)).with_context(writing)?;
        let is_as_before =
            || Ok(behind_links(path)? == file && read_if_there(&file).ok() == Some(before.clone()));
        if write_whole_file_if(&file, &new, permissions, is_as_before).with_context(writing)? {
            return Ok(true);
        }
    }
    bail!(
        "others keep changing {}, so nothing was written; try again",
        path.display()
    )
}

/// Where `path` leads to in the end. That file need not be there.
pub(super) fn behind_links(path: &Path) -> io::Result<PathBuf> {
    /// As many as Linux follows.
    const MOST: usize = 40;

    let mut path = path.to_path_buf();
    for _ in 0..MOST {
        path = match fs::read_link(&path) {
            Ok(to) => directory_of(&path).join(to),
            // It is no link, or there is nothing.
            Err(error) if matches!(error.kind(), ErrorKind::InvalidInput | ErrorKind::NotFound) => {
                return Ok(path);
            }
            Err(error) => return Err(error),
        };
    }
    Err(io::Error::other("too many symbolic links"))
}

fn read_if_there(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Whether `name` is that of a temporary file that [`write_whole_file`] writes for the target
/// named `target`: its name, a dot, [`RANDOM_CHARS`] alphanumeric characters and [`PARTIAL`].
fn is_partial_of(name: &str, target: &str) -> bool {
    is_partial_for(name, |it| it == target)
}

/// Whether `name` is that of a temporary file that [`write_whole_file`] writes in a directory
/// for a target whose name `is_target` accepts: that name, a dot, [`RANDOM_CHARS`] alphanumeric
/// characters and [`PARTIAL`].
pub(super) fn is_partial_for(name: &str, is_target: impl Fn(&str) -> bool) -> bool {
    let Some(unique) = name.strip_suffix(PARTIAL) else {
        return false;
    };
    let Some((target, random)) = unique.rsplit_once('.') else {
        return false;
    };
    !target.is_empty() && is_random(random) && is_target(target)
}

/// Whether `text` is what `tempfile` puts between the name of a file and [`PARTIAL`].
fn is_random(text: &str) -> bool {
    text.len() == RANDOM_CHARS && text.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Delete the files in `dir` whose names match that nobody has written to for `age`.
pub(super) fn remove_abandoned_files(dir: &Path, matches: impl Fn(&str) -> bool, age: Duration) {
    let partial = matching_files(dir, matches);
    for (path, modified) in partial.unwrap_or_default() {
        if modified.elapsed().is_ok_and(|elapsed| elapsed >= age) {
            let _ = fs::remove_file(path);
        }
    }
}

/// The files in `dir` whose names match, and when they were written.
pub(super) fn matching_files(
    dir: &Path,
    matches: impl Fn(&str) -> bool,
) -> io::Result<Vec<(PathBuf, SystemTime)>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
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

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn append(text: &'static str) -> impl FnMut(&str) -> anyhow::Result<Option<String>> {
        move |before| Ok(Some(format!("{before}{text}")))
    }

    fn names(dir: &Path) -> Vec<String> {
        let entries = fs::read_dir(dir)
            .expect("read")
            .map(|it| it.expect("entry"));
        let mut names: Vec<_> = entries
            .map(|it| it.file_name().into_string().expect("name"))
            .collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn a_change_keeps_the_permissions_and_leaves_nothing_else_behind() {
        let dir = tempfile::tempdir().expect("tempdir");
        // Its directory need not be there either.
        let path = dir.path().join("config/config.toml");
        assert!(change_file(&path, append("a")).expect("a new file"));
        fs::set_permissions(&path, Permissions::from_mode(0o600)).expect("permissions");
        assert!(change_file(&path, append("b")).expect("changed"));
        assert_eq!(fs::read_to_string(&path).expect("read"), "ab");
        let mode = fs::metadata(&path).expect("metadata").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        let written = || fs::metadata(&path).expect("metadata").modified().unwrap();
        let before = written();
        assert!(!change_file(&path, |_| Ok(None)).expect("as it is"));
        assert!(!change_file(&path, append("")).expect("the same"));
        change_file(&path, |_| bail!("no")).expect_err("refused");
        assert_eq!(written(), before);

        fs::set_permissions(&path, Permissions::from_mode(0o400)).expect("permissions");
        let error = change_file(&path, append("c")).expect_err("read-only");
        assert!(error.to_string().ends_with("is read-only"), "{error}");
        assert_eq!(fs::read_to_string(&path).expect("read"), "ab");
        assert_eq!(names(path.parent().unwrap()), ["config.toml"]);
    }

    #[test]
    fn a_link_stays_and_the_file_behind_it_changes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let at = |name: &str| dir.path().join(name);
        for name in ["dotfiles", "config"] {
            fs::create_dir(at(name)).expect("directory");
        }
        fs::write(at("dotfiles/herdr.toml"), "a").expect("write");
        // One link to another, both relative to where they are.
        symlink("herdr.toml", at("dotfiles/current.toml")).expect("link");
        symlink("../dotfiles/current.toml", at("config/config.toml")).expect("link");
        assert!(change_file(&at("config/config.toml"), append("b")).expect("changed"));
        assert_eq!(
            fs::read_to_string(at("dotfiles/herdr.toml")).expect("read"),
            "ab"
        );
        let to = |name: &str| fs::read_link(at(name)).expect("still a link");
        assert_eq!(
            to("config/config.toml"),
            Path::new("../dotfiles/current.toml")
        );
        assert_eq!(to("dotfiles/current.toml"), Path::new("herdr.toml"));
        assert_eq!(names(&at("config")), ["config.toml"]);

        // The file behind it need not be there yet.
        fs::remove_file(at("dotfiles/herdr.toml")).expect("remove");
        assert!(change_file(&at("config/config.toml"), append("c")).expect("written"));
        assert_eq!(
            fs::read_to_string(at("dotfiles/herdr.toml")).expect("read"),
            "c"
        );
        symlink("round.toml", at("round.toml")).expect("link");
        change_file(&at("round.toml"), append("d")).expect_err("leads nowhere");
    }

    #[test]
    fn what_others_write_meanwhile_is_kept() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        for start in [None, Some("a")] {
            let _ = fs::remove_file(&path);
            if let Some(start) = start {
                fs::write(&path, start).expect("write");
            }
            let mut seen = Vec::new();
            let changed = change_file(&path, |before| {
                seen.push(before.to_string());
                if seen.len() == 1 {
                    fs::write(&path, "theirs, ").expect("write");
                }
                Ok(Some(format!("{before}mine")))
            });
            assert!(changed.expect("changed"));
            assert_eq!(seen, [start.unwrap_or_default(), "theirs, "]);
            assert_eq!(fs::read_to_string(&path).expect("read"), "theirs, mine");
        }

        let mut times = 0;
        let error = change_file(&path, |_| {
            times += 1;
            fs::write(&path, format!("{times}")).expect("write");
            Ok(Some("mine".to_string()))
        });
        let error = error.expect_err("never still").to_string();
        assert!(error.contains("nothing was written"), "{error}");
        assert_eq!(fs::read_to_string(&path).expect("read"), "5");
        assert_eq!(names(dir.path()), ["config.toml"]);
    }

    #[test]
    fn two_changes_at_the_same_time_both_count() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| change_file(&path, append("x")).expect("changed"));
            }
        });
        assert_eq!(fs::read_to_string(&path).expect("read"), "xxxx");
    }
}
