//! The index of a checkout that no other Git process can change for a while.
//!
//! Git locks it by itself while it writes files, with an empty file `index.lock`. If it is killed,
//! that stays there, and from then on Git refuses to do anything in the checkout. Nobody can tell
//! whose lock it was, so nobody can remove it for the human either. The lock here is a second
//! name of a file that is only there for this attempt, and that tells it from any other.

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow};

/// It is unlocked when this is dropped. Until [`HeldIndex::install`], it is as it was.
#[derive(Debug)]
pub(super) struct HeldIndex {
    index: PathBuf,
    lock: PathBuf,
    own: PathBuf,
}

impl HeldIndex {
    /// Lock the index next to `mark`, a file in the directory that Git keeps for the checkout.
    /// Its content must not be that of any other file. Fails if somebody else is using the index.
    pub fn take(mark: &Path) -> anyhow::Result<Self> {
        let lock = lock_of(mark);
        lock_with(mark, &lock).map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => in_use(&lock),
            _ => anyhow!(error).context(format!("create {}", lock.display())),
        })?;
        let held = Self {
            index: mark.with_file_name("index"),
            lock,
            own: Self::own_of(mark),
        };
        // An earlier Git may have left it.
        let _ = fs::remove_file(lock_file(&held.own));
        copy_index(&held.index, &held.own)
            .with_context(|| format!("copy {}", held.index.display()))?;
        Ok(held)
    }

    /// Fails if somebody is using the index in `git_dir` now.
    pub fn check_free(git_dir: &Path) -> anyhow::Result<()> {
        let lock = git_dir.join("index.lock");
        if lock.symlink_metadata().is_ok() {
            return Err(in_use(&lock));
        }
        Ok(())
    }

    /// A copy of the index, for `GIT_INDEX_FILE`. Only whoever has this uses it.
    pub fn own(&self) -> &Path {
        &self.own
    }

    /// Have the copy take the place of the index, and unlock it.
    pub fn install(self) -> anyhow::Result<()> {
        let context = || format!("write {}", self.index.display());
        fs::rename(&self.own, &self.index).with_context(context)
    }

    /// Where the copy of a [`HeldIndex`] with this `mark` is, see [`Self::own`].
    pub fn own_of(mark: &Path) -> PathBuf {
        mark.with_extension("index")
    }

    /// Remove what is left of a [`HeldIndex`] with this `mark` if its process was killed.
    pub fn tidy_up(mark: &Path) -> anyhow::Result<()> {
        let lock = lock_of(mark);
        if is_locked_with(mark, &lock) {
            fs::remove_file(&lock).with_context(|| format!("remove {}", lock.display()))?;
        }
        remove_own(&Self::own_of(mark));
        Ok(())
    }
}

impl Drop for HeldIndex {
    fn drop(&mut self) {
        remove_own(&self.own);
        let _ = fs::remove_file(&self.lock);
    }
}

fn in_use(lock: &Path) -> anyhow::Error {
    anyhow!(
        "another Git process is using the index: {} exists. If none is running, one was killed \
         there, and the file can be removed",
        lock.display()
    )
}

fn lock_of(mark: &Path) -> PathBuf {
    mark.with_file_name("index.lock")
}

/// What Git creates while it writes the `index`.
fn lock_file(index: &Path) -> PathBuf {
    let mut lock = index.as_os_str().to_os_string();
    lock.push(".lock");
    lock.into()
}

fn remove_own(own: &Path) {
    let _ = fs::remove_file(own);
    let _ = fs::remove_file(lock_file(own));
}

fn lock_with(mark: &Path, lock: &Path) -> io::Result<()> {
    match fs::hard_link(mark, lock) {
        // Some disks do not have that.
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => copy_mark(mark, lock),
        outcome => outcome,
    }
}

fn copy_mark(mark: &Path, lock: &Path) -> io::Result<()> {
    let mut copy = File::create_new(lock)?;
    let copied = File::open(mark).and_then(|mut mark| io::copy(&mut mark, &mut copy));
    copied.map(|_| ()).inspect_err(|_| {
        let _ = fs::remove_file(lock);
    })
}

/// Whether `lock` is there because of [`lock_with`].
fn is_locked_with(mark: &Path, lock: &Path) -> bool {
    let place = |file: &Path| {
        let found = file.symlink_metadata().ok()?;
        Some((found.dev(), found.ino()))
    };
    let Some(locked) = place(lock) else {
        return false;
    };
    let is_copy = || {
        // More may have been added to the mark since. The lock of Git is empty at first.
        let [mark, lock] = [mark, lock].map(|file| fs::read(file).unwrap_or_default());
        !lock.is_empty() && mark.starts_with(&lock)
    };
    place(mark) == Some(locked) || is_copy()
}

/// Copy an index, with its date.
///
/// Git takes a file as unchanged if it has the size and the date that the index says, and most
/// builds of Git only compare whole seconds. So it looks at the content as well unless the index
/// is newer than that date. A copy with a date of its own is newer, and Git would miss a change
/// from the same second.
///
/// This is not `fs::copy`, which keeps the date on macOS but not on Linux. The error is
/// [`io::ErrorKind::NotFound`] if there is no index.
pub(super) fn copy_index(index: &Path, to: &Path) -> io::Result<()> {
    // Git replaces the file. The date has to be that of the one that is copied.
    let mut index = File::open(index)?;
    let metadata = index.metadata()?;
    let mut copy = File::create(to)?;
    io::copy(&mut index, &mut copy)?;
    copy.set_permissions(metadata.permissions())?;
    copy.set_modified(metadata.modified()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::UNIX_EPOCH;

    fn git_dir() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let index = dir.path().join("index");
        fs::write(&index, "old").expect("write");
        let file = File::options().write(true).open(&index).expect("open");
        file.set_modified(UNIX_EPOCH).expect("set the date");
        let mark = dir.path().join("mark");
        fs::write(&mark, "only here").expect("write");
        (dir, mark)
    }

    fn names(dir: &Path) -> Vec<String> {
        let names = fs::read_dir(dir).expect("directory");
        let names = names.map(|it| it.expect("entry").file_name().into_string().expect("utf8"));
        let mut names: Vec<String> = names.collect();
        names.sort();
        names
    }

    #[test]
    fn the_index_changes_only_when_the_copy_is_installed() {
        let (dir, mark) = git_dir();
        let index = dir.path().join("index");
        for installs in [false, true] {
            let held = HeldIndex::take(&mark).expect("take it");
            assert!(dir.path().join("index.lock").exists());
            HeldIndex::take(&mark).expect_err("it is taken");
            HeldIndex::check_free(dir.path()).expect_err("it is taken");
            assert!(dir.path().join("index.lock").exists());
            let date = held.own().metadata().expect("metadata").modified();
            assert_eq!(date.expect("a date"), UNIX_EPOCH);
            fs::write(held.own(), "new").expect("write");
            assert_eq!(fs::read_to_string(&index).expect("read"), "old");
            if installs {
                held.install().expect("install it");
            } else {
                drop(held);
            }
            let expected = if installs { "new" } else { "old" };
            assert_eq!(fs::read_to_string(&index).expect("read"), expected);
            assert_eq!(names(dir.path()), ["index", "mark"]);
            HeldIndex::check_free(dir.path()).expect("it is free");
        }
    }

    #[test]
    fn only_an_own_lock_is_removed() {
        let (dir, mark) = git_dir();
        let lock = dir.path().join("index.lock");
        // Nobody has it, Git has just begun, and Git has written some of the new index.
        HeldIndex::tidy_up(&mark).expect("tidy up");
        for content in ["", "DIRC"] {
            fs::write(&lock, content).expect("write");
            HeldIndex::take(&mark).expect_err("it is taken");
            HeldIndex::tidy_up(&mark).expect("tidy up");
            assert_eq!(fs::read_to_string(&lock).expect("read"), content);
        }
        // Also if the mark is damaged.
        fs::write(&mark, "").expect("write");
        fs::write(&lock, "").expect("write");
        HeldIndex::tidy_up(&mark).expect("tidy up");
        assert!(lock.exists());
        fs::remove_file(&lock).expect("remove");

        fs::write(&mark, "only here").expect("write");
        for lock_it in [lock_with, copy_mark] {
            lock_it(&mark, &lock).expect("lock");
            let more = File::options().append(true).open(&mark).expect("open");
            io::Write::write_all(&mut &more, b", and more").expect("write");
            for left in ["mark.index", "mark.index.lock"] {
                fs::write(dir.path().join(left), "").expect("write");
            }
            HeldIndex::tidy_up(&mark).expect("tidy up");
            assert_eq!(names(dir.path()), ["index", "mark"]);
        }
    }
}
