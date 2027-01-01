//! Whether the disk has room for the files of the new commit, before Git touches the checkout.
//!
//! They have been tried out next to the objects by then, and those copies stay until the end. So
//! for a while the files need room twice. If it is not there, Git would fail in the middle, and
//! everything would have to be put back.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use anyhow::anyhow;
use rustix::fs::FallocateFlags;

use super::Step;
use crate::service::bundle::Temporary;
use crate::service::old_files::WRITTEN;

/// If that does not fit any more, a disk is full: Git writes in pieces of 8 MB at most, until one
/// of them fails.
const PIECE: u64 = 16_000_000;

/// Fails if the files that [`Step::rehearse`] has written certainly do not fit into the checkouts
/// as well. The reason is the same each time, as long as the files are.
pub(super) fn check(step: &Step, directories: &[Temporary]) -> anyhow::Result<()> {
    // Several checkouts can be on the same disk.
    let mut needed: HashMap<u64, u64> = HashMap::new();
    for (checkout, directory) in step.checkouts.iter().zip(directories) {
        let Ok(disk) = checkout.metadata().map(|found| found.dev()) else {
            continue;
        };
        let needs = needs(step, checkout, &directory.path().join(WRITTEN));
        if needs == 0 {
            continue;
        }
        let needed = needed.entry(disk).or_default();
        *needed += needs;
        let is_same_disk = directory
            .path()
            .metadata()
            .is_ok_and(|found| found.dev() == disk);
        // Nothing is tried in the checkout, where the human would see it.
        let fits = is_same_disk.then(|| fits(directory.path(), *needed));
        let fits = fits
            .flatten()
            .or_else(|| Some(free_on(checkout)? >= *needed));
        if fits == Some(false) {
            return Err(anyhow!(
                "the disk of {} is too full for the new files: they need {} more there while they \
                 are written, and less is free; nothing in the checkout has changed",
                checkout.display(),
                size(*needed)
            ));
        }
    }
    Ok(())
}

/// Say so if the `error` of [`Step::rehearse`] is that the disk is full: Git does not.
pub(super) fn explain(
    error: anyhow::Error,
    step: &Step,
    directories: &[Temporary],
) -> anyhow::Error {
    let full = step
        .checkouts
        .iter()
        .zip(directories)
        .find(|(_, directory)| fits(directory.path(), PIECE) == Some(false));
    let Some((checkout, directory)) = full else {
        return error;
    };
    let objects = directory.path().parent().unwrap_or(directory.path());
    error.context(format!(
        "the disk of {} is full, where the new files are tried out first; nothing in {} has changed",
        objects.display(),
        checkout.display()
    ))
}

/// How much more of the disk is in use at most while Git replaces the files of `checkout` with
/// those in `written`. It removes what the new commit has not, and then replaces the others in
/// the order of their paths, one after the other.
///
/// This is never too much: a disk can compress the files, and may not give back what is removed.
fn needs(step: &Step, checkout: &Path, written: &Path) -> u64 {
    let file = |directory: &Path, path: &Path| {
        let found = directory.join(path).symlink_metadata().ok();
        found.filter(|found| !found.is_dir())
    };
    let old = |path: &Path| file(checkout, path).map_or(0, |found| found.blocks() * 512);
    let mut now: i128 = 0;
    let mut replaced = BTreeMap::new();
    for path in step.changed.iter().chain(&step.added) {
        match file(written, path) {
            None => now -= i128::from(old(path)),
            Some(new) => {
                let new = new.len().min(new.blocks() * 512);
                replaced.insert(path.as_os_str().as_bytes(), (old(path), new));
            }
        }
    }
    let mut most = 0;
    for (old, new) in replaced.into_values() {
        now += i128::from(new) - i128::from(old);
        most = most.max(now);
    }
    u64::try_from(most).unwrap_or(u64::MAX)
}

/// Whether a file with this many bytes fits into the `directory`. It is only reserved and then
/// removed again, which takes no time. This is more exact than [`free_on`]: APFS says that there is
/// more room than it gives, and there can be a quota. `None` if the disk cannot do that.
fn fits(directory: &Path, bytes: u64) -> Option<bool> {
    #[cfg(test)]
    if let Some(free) = tests::free() {
        return Some(bytes <= free);
    }
    if bytes == 0 {
        return Some(true);
    }
    let path = directory.join("room");
    let file = File::create(&path).map_err(|error| error.kind());
    let reserved = file.and_then(|file| {
        let reserved = rustix::fs::fallocate(&file, FallocateFlags::empty(), 0, bytes);
        reserved.map_err(|error| io::Error::from(error).kind())
    });
    let _ = fs::remove_file(&path);
    match reserved {
        Ok(()) => Some(true),
        Err(ErrorKind::StorageFull | ErrorKind::QuotaExceeded) => Some(false),
        Err(_) => None,
    }
}

/// How many bytes this user can still write there. `None` if that is unknown.
fn free_on(place: &Path) -> Option<u64> {
    // Some disks that are not on this computer say nothing about their size.
    let (size, blocks, each) = free_blocks(place).ok()?;
    (size > 0).then(|| blocks.saturating_mul(each))
}

/// The number of all blocks, of those that are free, and the size of one. In `statvfs`, macOS has
/// too few bits for a large disk.
#[cfg(target_os = "macos")]
fn free_blocks(place: &Path) -> io::Result<(u64, u64, u64)> {
    let found = rustix::fs::statfs(place)?;
    Ok((found.f_blocks, found.f_bavail, found.f_bsize.into()))
}

#[cfg(not(target_os = "macos"))]
fn free_blocks(place: &Path) -> io::Result<(u64, u64, u64)> {
    let found = rustix::fs::statvfs(place)?;
    Ok((found.f_blocks, found.f_bavail, found.f_frsize))
}

/// Rounded up, as the disks are labelled.
fn size(bytes: u64) -> String {
    let (unit, name) = match bytes {
        1_000_000_000.. => (1_000_000_000, "GB"),
        1_000_000.. => (1_000_000, "MB"),
        _ => (1_000, "kB"),
    };
    let tenths = bytes.div_ceil(unit / 10);
    format!("{}.{} {name}", tenths / 10, tenths % 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::cell::Cell;

    use super::super::tests::{Machines, at, state, status};
    use super::super::{FastForward, WriteFailed, fast_forward};
    use crate::service::bundle::tests::{git, path};

    thread_local! {
        /// What this thread takes for the free room of every disk.
        static FREE: Cell<Option<u64>> = const { Cell::new(None) };
    }

    pub(super) fn free() -> Option<u64> {
        FREE.get()
    }

    /// What it comes to with this much room.
    fn follow_with(machines: &Machines, free: u64) -> anyhow::Result<FastForward> {
        FREE.set(Some(free));
        let outcome = fast_forward(&machines.here, "main");
        FREE.set(None);
        outcome
    }

    /// Have the Main Machine commit a file with 3 MB, which are this `byte`, and send it.
    fn send_large(machines: &Machines, byte: u8) -> String {
        let there = &machines.main_machine;
        fs::write(there.join("large"), vec![byte; 3_000_000]).expect("write");
        git(there, &["add", "large"]);
        git(there, &["commit", "-q", "-m", "a large file"]);
        machines.send()
    }

    #[test]
    fn too_little_room_is_said_before_a_file_changes() {
        let machines = Machines::new();
        let here = &machines.here;
        let second = machines.file("second");
        let add = ["worktree", "add", "-q", "--force", path(&second), "main"];
        git(here, &add);
        let new = send_large(&machines, 7);
        let before = [here, &second].map(|checkout| state(checkout));

        // It is enough for one of them. The second time, the reason is the same.
        for free in [4_000_000, 5_000_000] {
            let error = follow_with(&machines, free).expect_err("there is no room");
            assert!(error.is::<WriteFailed>(), "{error:#}");
            let text = error.to_string();
            let expected = format!(
                "the disk of {} is too full for the new files: they need 6.0 MB more there",
                second.display()
            );
            assert!(text.starts_with(&expected), "{text}");
            assert_eq!([here, &second].map(|checkout| state(checkout)), before);
            assert!(!here.join(".git/scrum-follow").exists());
        }

        let outcome = follow_with(&machines, 7_000_000).expect("there is enough");
        assert_eq!(outcome, FastForward::Advanced(1));
        assert_eq!([here, &second].map(|it| at(it, "HEAD")), [&*new; 2]);
        assert_eq!([here, &second].map(|it| status(it)), ["", ""]);
    }

    /// Git removes the old file first.
    #[test]
    fn a_large_file_that_changes_needs_no_room_twice() {
        let machines = Machines::new();
        for (byte, free) in [(7, 4_000_000), (8, 100_000)] {
            send_large(&machines, byte);
            let outcome = follow_with(&machines, free).expect("there is enough");
            assert_eq!(outcome, FastForward::Advanced(1));
        }
    }

    #[test]
    fn a_full_disk_is_named_when_the_files_are_tried_out() {
        let machines = Machines::new();
        let here = &machines.here;
        machines.merge_there();
        git(here, &["config", "filter.fetch.smudge", "false"]);
        git(here, &["config", "filter.fetch.required", "true"]);
        fs::write(here.join(".git/info/attributes"), "third filter=fetch\n").expect("write");
        let before = state(here);

        let full = follow_with(&machines, 0).expect_err("the filter fails");
        let other = follow_with(&machines, PIECE).expect_err("the filter fails");

        let expected = format!(
            "the disk of {} is full",
            here.join(".git/objects").display()
        );
        for (error, is_full) in [(full, true), (other, false)] {
            assert!(error.is::<WriteFailed>(), "{error:#}");
            let text = error.to_string();
            assert_eq!(text.starts_with(&expected), is_full, "{text}");
            assert!(text.contains("read-tree"), "{text}");
        }
        assert_eq!(state(here), before);
    }

    #[test]
    fn the_room_on_a_real_disk_is_known() {
        let dir = tempfile::tempdir().expect("tempdir");
        let free = free_on(dir.path()).expect("it is known");
        assert!(free > 0);
        assert_eq!(free_on(&dir.path().join("nothing")), None);

        // Not every disk can tell. No disk has room for that much, and nothing is left behind.
        for (bytes, expected) in [(0, true), (1, true), (u64::MAX / 4, false)] {
            let fits = fits(dir.path(), bytes);
            assert!(fits.is_none_or(|fits| fits == expected), "{bytes}");
        }
        assert_eq!(fs::read_dir(dir.path()).expect("directory").count(), 0);
    }

    #[test]
    fn a_size_is_rounded_up() {
        let sizes = [0, 1, 1_000, 999_999, 1_000_000, 2_050_000_000];
        let expected = [
            "0.0 kB",
            "0.1 kB",
            "1.0 kB",
            "1000.0 kB",
            "1.0 MB",
            "2.1 GB",
        ];
        assert_eq!(sizes.map(size), expected);
    }
}
