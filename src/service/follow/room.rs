//! Whether the disk has room for the files of the new commit, before Git touches the checkout.
//!
//! They have been tried out next to the objects by then, and those copies stay until the end. So
//! for a while the files need room twice. If it is not there, Git would fail in the middle, and
//! everything would have to be put back.
//!
//! To try them out is a lot to write when they are large, and it is tried again every minute. So
//! [`Needed`] says how much room there has to be first.
//!
//! Should writing the checkout fail because the disk is full after all, [`explain_write`] notes
//! how much the files need there as well, and a little more for the error of the estimate.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::bail;
use rustix::fs::FallocateFlags;
use serde::{Deserialize, Serialize};

use super::Step;
use crate::service::bundle::Temporary;
use crate::service::old_files::WRITTEN;

/// If that does not fit any more, a disk is full: Git writes in pieces of 8 MB at most, until one
/// of them fails.
const PIECE: u64 = 16_000_000;

/// More than the files need is required after a write has failed: APFS says there is about 2%
/// more room free than it gives. A twentieth more leaves room for that error.
const MARGIN: u64 = 20;

/// After this time, the files are tried out again in any case. The human may have changed what a
/// filter writes, such as with `git lfs install --skip-smudge`.
const VALID_FOR: Duration = Duration::from_secs(60 * 60);

/// What is known about the room for one step after there was too little: a file in the directory
/// that Git keeps for the first checkout.
#[derive(Debug, Serialize, Deserialize)]
struct Needed {
    old: String,
    new: String,
    checkouts: Vec<PathBuf>,
    /// A directory on the disk that was too full.
    place: PathBuf,
    /// How much has to be free there before anything is written.
    bytes: u64,
    /// What to say as long as it is not.
    reason: String,
}

fn note_in(git_dir: &Path) -> PathBuf {
    git_dir.join("scrum-follow-room")
}

/// Nobody needs the note any more.
pub(super) fn forget(git_dir: &Path) {
    let _ = fs::remove_file(note_in(git_dir));
}

impl Needed {
    /// Without it, or if that fails, the files are tried out again the next time.
    fn note(step: &Step, place: &Path, bytes: u64, reason: &str) {
        let Some(git_dir) = step.git_dirs.first() else {
            return;
        };
        let needed = Self {
            old: step.old.clone(),
            new: step.new.clone(),
            checkouts: step.checkouts.clone(),
            place: place.to_path_buf(),
            bytes,
            reason: reason.to_string(),
        };
        let _ = serde_json::to_vec(&needed).map(|text| fs::write(note_in(git_dir), text));
    }

    /// `None` if there is none for this step.
    fn of(step: &Step) -> Option<Self> {
        let path = note_in(step.git_dirs.first()?);
        let written = path.metadata().ok()?.modified().ok()?;
        let needed: Self = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        let is_valid = written.elapsed().is_ok_and(|age| age < VALID_FOR);
        let is_for_step = (&needed.old, &needed.new, &needed.checkouts)
            == (&step.old, &step.new, &step.checkouts);
        (is_valid && is_for_step).then_some(needed)
    }
}

/// Fails if an earlier attempt has found that there is too little room, and that is still so.
/// Nothing is in the `directories` yet.
pub(super) fn check_again(step: &Step, directories: &[Temporary]) -> anyhow::Result<()> {
    if let (Some(needed), Some(directory)) = (Needed::of(step), directories.first())
        && has_room(&needed.place, directory.path(), needed.bytes) == Some(false)
    {
        bail!(needed.reason);
    }
    step.git_dirs.iter().for_each(|git_dir| forget(git_dir));
    Ok(())
}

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
        if has_room(checkout, directory.path(), *needed) == Some(false) {
            let copies = if is_same_disk(checkout, directory.path()) {
                written(step, directories)
            } else {
                0
            };
            let all = *needed + copies;
            let reason = full_reason(checkout, all);
            Needed::note(step, checkout, all, &reason);
            bail!(reason);
        }
    }
    Ok(())
}

fn is_same_disk(one: &Path, other: &Path) -> bool {
    #[cfg(test)]
    if tests::apart() {
        return false;
    }
    let disk = |path: &Path| path.metadata().map(|found| found.dev()).ok();
    disk(one).is_some_and(|it| disk(other) == Some(it))
}

/// Whether this much more fits on the disk of `place`. `directory` is a temporary one, and `None`
/// says that it is unknown.
fn has_room(place: &Path, directory: &Path, bytes: u64) -> Option<bool> {
    // Nothing is tried in the checkout, where the human would see it.
    let fits = is_same_disk(place, directory).then(|| fits(directory, bytes));
    fits.flatten().or_else(|| Some(free_on(place)? >= bytes))
}

/// How much of the disk is in use for what [`Step::rehearse`] has written.
fn written(step: &Step, directories: &[Temporary]) -> u64 {
    let paths = || step.changed.iter().chain(&step.added);
    let files = directories.iter().flat_map(|directory| {
        let written = directory.path().join(WRITTEN);
        paths().filter_map(move |path| written.join(path).symlink_metadata().ok())
    });
    files.map(|found| found.blocks() * 512).sum()
}

/// What to say while the disk of `checkout` has no room for `all` bytes.
fn full_reason(checkout: &Path, all: u64) -> String {
    format!(
        "the disk of {} is too full for the new files: they need {} there while they are \
         written, and less is free; nothing in the checkout has changed",
        checkout.display(),
        size(all)
    )
}

/// `bytes` and a twentieth more, so that the error of [`free_on`] can do no harm.
fn with_margin(bytes: u64) -> u64 {
    bytes + bytes.div_ceil(MARGIN)
}

/// How much room the new files need on each disk, by its number, when the checkouts are still as
/// they were before any of them was written. Several checkouts can be on the same disk.
pub(super) fn needed_by_disk(step: &Step, directories: &[Temporary]) -> HashMap<u64, u64> {
    let mut needed: HashMap<u64, u64> = HashMap::new();
    for (checkout, directory) in step.checkouts.iter().zip(directories) {
        let Ok(disk) = checkout.metadata().map(|found| found.dev()) else {
            continue;
        };
        let needs = needs(step, checkout, &directory.path().join(WRITTEN));
        *needed.entry(disk).or_default() += needs;
    }
    needed
}

/// Note how much room the new files need if the `error` of writing `checkout` is because the disk
/// is full, and say so in the error. Other failures are returned as they are.
///
/// `needed` is from [`needed_by_disk`], before Git wrote any file: what is in the checkout now
/// can be only a part of the new file. Git does not say that the disk is full, so it is asked how
/// much fits any more. [`with_margin`] leaves room for the error of [`free_on`], as [`check`] can
/// be a little too sure.
pub(super) fn explain_write(
    error: anyhow::Error,
    step: &Step,
    checkout: &Path,
    directory: &Temporary,
    directories: &[Temporary],
    needed: &HashMap<u64, u64>,
) -> anyhow::Error {
    let Ok(disk) = checkout.metadata().map(|found| found.dev()) else {
        return error;
    };
    let needed = needed.get(&disk).copied().unwrap_or(0);
    if needed == 0 || has_room(checkout, directory.path(), with_margin(needed)) != Some(false) {
        return error;
    }
    let copies = if is_same_disk(checkout, directory.path()) {
        written(step, directories)
    } else {
        0
    };
    let all = needed + copies;
    let bytes = with_margin(all);
    let reason = full_reason(checkout, bytes);
    let error = error.context(reason);
    Needed::note(step, checkout, bytes, &format!("{error:#}"));
    error
}

/// Say so if the `error` of [`Step::rehearse`] is that the disk is full: Git does not.
///
/// Nobody knows then how much all files need, but it is more than what was written until then. If
/// that is little, it can be tried again every minute.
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
    let error = error.context(format!(
        "the disk of {} is full, where the new files are tried out first; nothing in {} has changed",
        objects.display(),
        checkout.display()
    ));
    let written = written(step, directories);
    if written >= PIECE {
        Needed::note(step, objects, written + PIECE, &format!("{error:#}"));
    }
    error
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
    if let Some(free) = tests::free(directory) {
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
    #[cfg(test)]
    if let Some(free) = tests::apart_free() {
        return Some(free);
    }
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
pub(super) mod tests {
    use super::*;

    use std::cell::Cell;

    use super::super::tests::{Machines, at, state, status};
    use super::super::{FastForward, WriteFailed, fast_forward};
    use crate::service::bundle::tests::{git, path};
    use crate::test_fake::write_fake;

    thread_local! {
        /// What this thread takes for the free room of every disk before an attempt.
        static FREE: Cell<Option<u64>> = const { Cell::new(None) };
        /// What this thread takes for the free room of the disk that the checkouts are on, when
        /// they are on another disk than the objects.
        static APART: Cell<Option<u64>> = const { Cell::new(None) };
    }

    /// Whether this thread puts the checkouts on another disk than the objects.
    pub(super) fn apart() -> bool {
        APART.get().is_some()
    }

    /// What this thread takes for the free room of that disk.
    pub(super) fn apart_free() -> Option<u64> {
        APART.get()
    }

    /// What is left of it now. `directory` is a temporary one, and there can be others.
    pub(super) fn free(directory: &Path) -> Option<u64> {
        let free = FREE.get()?;
        let objects = directory.parent().expect("the objects");
        let others = fs::read_dir(objects).expect("directory");
        let written = others.map(|it| blocks_in(&it.expect("entry").path().join(WRITTEN)));
        Some(free.saturating_sub(written.sum()))
    }

    fn blocks_in(directory: &Path) -> u64 {
        let entries = fs::read_dir(directory).into_iter().flatten();
        let blocks = entries.map(|entry| {
            let path = entry.expect("entry").path();
            let found = path.symlink_metadata().expect("metadata");
            if found.is_dir() {
                blocks_in(&path)
            } else {
                found.blocks() * 512
            }
        });
        blocks.sum()
    }

    /// What it comes to with this much room.
    pub(in super::super) fn follow_with(
        machines: &Machines,
        free: u64,
    ) -> anyhow::Result<FastForward> {
        FREE.set(Some(free));
        let outcome = fast_forward(&machines.here, "main");
        FREE.set(None);
        outcome
    }

    /// What it comes to when the checkouts are on another disk than the objects, which reports
    /// that this much is free, while the objects have plenty of room.
    pub(in super::super) fn follow_apart(
        machines: &Machines,
        free: u64,
    ) -> anyhow::Result<FastForward> {
        FREE.set(Some(u64::MAX / 4));
        APART.set(Some(free));
        let outcome = fast_forward(&machines.here, "main");
        APART.set(None);
        FREE.set(None);
        outcome
    }

    /// Have Git write 17 MB for `first`, which is noted in the file that this returns, and then
    /// fail at `third`.
    pub(in super::super) fn write_a_lot_and_fail(machines: &Machines) -> PathBuf {
        let here = &machines.here;
        let log = machines.file("log");
        let write = format!(
            "echo tried >>'{}'; cat >/dev/null; head -c 17000000 /dev/zero",
            log.display()
        );
        git(here, &["config", "filter.large.smudge", &write]);
        git(here, &["config", "filter.fetch.smudge", "false"]);
        git(here, &["config", "filter.fetch.required", "true"]);
        let filters = "first filter=large\nthird filter=fetch\n";
        fs::write(here.join(".git/info/attributes"), filters).expect("write");
        log
    }

    pub(in super::super) fn times_in(log: &Path) -> usize {
        let log = fs::read_to_string(log).unwrap_or_default();
        log.lines().count()
    }

    /// Have the Main Machine commit a file with 3 MB, which are this `byte`, and send it.
    fn send_large(machines: &Machines, byte: u8) -> String {
        let there = &machines.main_machine;
        // The blocks of a disk are full then, so that it takes up as much.
        fs::write(there.join("large"), vec![byte; 750 * 4096]).expect("write");
        git(there, &["add", "large"]);
        git(there, &["commit", "-q", "-m", "a large file"]);
        machines.send()
    }

    /// Have the Main Machine make `first`, which is there already, 3 MB of zeroes, and send it.
    fn send_large_change(machines: &Machines) -> String {
        let there = &machines.main_machine;
        fs::write(there.join("first"), vec![0u8; 750 * 4096]).expect("write");
        git(there, &["add", "first"]);
        git(there, &["commit", "-q", "-m", "a large change"]);
        machines.send()
    }

    /// How much room the new files need in `here` before anything is written, without the copies
    /// in the objects, and with them.
    fn room_needed(machines: &Machines) -> (u64, u64) {
        let step = Step::find(&machines.here, "main")
            .expect("look")
            .expect("a step");
        let directories = step.directories().expect("directories");
        step.rehearse(&directories).expect("rehearse");
        let needed: u64 = step
            .checkouts
            .iter()
            .zip(&directories)
            .map(|(checkout, directory)| needs(&step, checkout, &directory.path().join(WRITTEN)))
            .sum();
        let copies = written(&step, &directories);
        (needed, needed + copies)
    }

    /// A filter for `first` that writes this many bytes of the new file into the checkout while
    /// `full` exists, and then fails; the disk is full then. Every run is noted in the file that
    /// this returns. Elsewhere it only copies.
    fn fail_first_in_checkout(
        machines: &Machines,
        checkout: &Path,
        full: &Path,
        partial: u64,
    ) -> PathBuf {
        let here = &machines.here;
        let log = machines.file("log");
        let filter = machines.file("filter");
        write_fake(
            &filter,
            format!(
                "#!/bin/sh\ncase \"$(pwd -P)\" in */old) exec cat ;; esac\n\
                 echo tried >>'{}'\n\
                 if [ \"$(pwd -P)\" = '{}' ] && [ -e '{}' ]; then\n\
                 cat >/dev/null\nhead -c {partial} /dev/zero >first\nexit 1\nfi\nexec cat\n",
                log.display(),
                checkout.display(),
                full.display(),
            ),
        );
        git(here, &["config", "filter.count.smudge", path(&filter)]);
        git(here, &["config", "filter.count.clean", "cat"]);
        git(here, &["config", "filter.count.required", "true"]);
        fs::write(here.join(".git/info/attributes"), "first filter=count\n").expect("write");
        log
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
        for free in [10_000_000, 12_000_000] {
            let error = follow_with(&machines, free).expect_err("there is no room");
            assert!(error.is::<WriteFailed>(), "{error:#}");
            let text = error.to_string();
            let expected = format!(
                "the disk of {} is too full for the new files: they need 12.3 MB there",
                second.display()
            );
            assert!(text.starts_with(&expected), "{text}");
            assert_eq!([here, &second].map(|checkout| state(checkout)), before);
            assert!(!here.join(".git/scrum-follow").exists());
        }

        let outcome = follow_with(&machines, 13_000_000).expect("there is enough");
        assert_eq!(outcome, FastForward::Advanced(1));
        assert_eq!([here, &second].map(|it| at(it, "HEAD")), [&*new; 2]);
        assert_eq!([here, &second].map(|it| status(it)), ["", ""]);
    }

    /// They can be very large, and the next attempt is a minute later.
    #[test]
    fn what_did_not_fit_is_tried_out_again_only_if_something_has_changed() {
        let machines = Machines::new();
        let here = &machines.here;
        let log = machines.file("log");
        let note = note_in(&here.join(".git"));
        let count = format!("echo tried >>'{}'; cat", log.display());
        git(here, &["config", "filter.count.smudge", &count]);
        fs::write(here.join(".git/info/attributes"), "large filter=count\n").expect("write");
        let fails = |free| {
            let error = follow_with(&machines, free).expect_err("there is no room");
            assert!(error.is::<WriteFailed>(), "{error:#}");
            format!("{error:#}")
        };
        send_large(&machines, 7);

        let reason = fails(5_000_000);
        assert_eq!(fails(6_000_000), reason);
        assert_eq!(times_in(&log), 1);

        send_large(&machines, 8);
        fails(5_000_000);
        fails(5_000_000);
        assert_eq!(times_in(&log), 2, "another commit");

        let written = File::options().write(true).open(&note).expect("a note");
        let an_hour_ago = std::time::SystemTime::now() - VALID_FOR;
        written.set_modified(an_hour_ago).expect("set the date");
        fails(5_000_000);
        assert_eq!(times_in(&log), 3, "after an hour");

        let outcome = follow_with(&machines, 6_500_000).expect("there is enough");
        assert_eq!(outcome, FastForward::Advanced(2));
        assert!(!note.exists());
    }

    /// Nobody knows then how much all of them need.
    #[test]
    fn what_did_not_even_fit_once_is_not_tried_out_again_either() {
        let machines = Machines::new();
        machines.merge_there();
        let log = write_a_lot_and_fail(&machines);

        let errors = [20_000_000, 20_000_000, 33_000_000].map(|free| {
            let error = follow_with(&machines, free).expect_err("the disk is full");
            format!("{error:#}")
        });

        assert!(errors[0].contains("is full"), "{}", errors[0]);
        assert!(errors.iter().all(|error| *error == errors[0]));
        assert_eq!(times_in(&log), 1);
        let other = follow_with(&machines, 40_000_000).expect_err("the filter fails");
        assert!(!other.to_string().contains("is full"), "{other:#}");
        assert_eq!(times_in(&log), 2);
    }

    /// Git fails in the middle because the disk is full. How much is needed is noted with a
    /// margin, and the files are not written again until there is that much.
    #[test]
    fn a_write_that_ran_out_of_room_waits_until_there_is_enough() {
        let machines = Machines::new();
        let here = &machines.here;
        let new = send_large_change(&machines);
        let before = state(here);
        let full = machines.file("full");
        fs::write(&full, "").expect("write");
        let log = fail_first_in_checkout(&machines, here, &full, 2_000_000);
        let (needed, all) = room_needed(&machines);
        fs::remove_file(&log).expect("remove the log");
        // The estimate thinks there is enough by a hair, but the write does not fit.
        let low = all + (with_margin(needed) - needed) / 2;
        let high = with_margin(all) * 2;
        let note = note_in(&here.join(".git"));
        let expected = format!(
            "the disk of {} is too full for the new files: they need {} there",
            here.display(),
            size(with_margin(all))
        );

        let error = follow_with(&machines, low).expect_err("the disk is full");
        assert!(error.is::<WriteFailed>(), "{error:#}");
        let reason = format!("{error:#}");
        assert!(reason.starts_with(&expected), "{reason}");
        assert_eq!(times_in(&log), 2);
        assert_eq!(state(here), before);
        assert!(note.exists());

        // While there is no more room, nothing is written again.
        for _ in 0..2 {
            let error = follow_with(&machines, low).expect_err("there is too little room");
            assert!(error.is::<WriteFailed>(), "{error:#}");
            assert_eq!(format!("{error:#}"), reason);
            assert_eq!(times_in(&log), 2);
            assert_eq!(state(here), before);
        }

        // The filter works again, but the disk still has too little room.
        fs::remove_file(&full).expect("remove");
        let error = follow_with(&machines, low).expect_err("there is too little room");
        assert_eq!(format!("{error:#}"), reason);
        assert_eq!(times_in(&log), 2);

        // With room, the branch follows by itself.
        let outcome = follow_with(&machines, high).expect("there is room");
        assert_eq!(outcome, FastForward::Advanced(1));
        assert_eq!(at(here, "HEAD"), new);
        assert_eq!(status(here), "");
        assert!(!note.exists());
        assert_eq!(times_in(&log), 4);
    }

    /// The checkouts are on another disk than the objects, so there are no copies there that
    /// could hide what the checkout needs. Git writes 2 MB of the new file and then the disk is
    /// full; `put_back` puts the old file back, and the room it reports is still not what was
    /// noted.
    #[test]
    fn a_write_that_ran_out_of_room_apart_from_the_objects_waits_until_there_is_enough() {
        let machines = Machines::new();
        let here = &machines.here;
        let new = send_large_change(&machines);
        let before = state(here);
        let full = machines.file("full");
        fs::write(&full, "").expect("write");
        let log = fail_first_in_checkout(&machines, here, &full, 2_000_000);
        let (needed, _) = room_needed(&machines);
        fs::remove_file(&log).expect("remove the log");
        // The disk says there is enough by a hair, but not with the margin.
        let low = needed + (with_margin(needed) - needed) / 2;
        let high = with_margin(needed) * 2;
        let note = note_in(&here.join(".git"));
        let expected = format!(
            "the disk of {} is too full for the new files: they need {} there",
            here.display(),
            size(with_margin(needed))
        );

        let error = follow_apart(&machines, low).expect_err("the disk is full");
        assert!(error.is::<WriteFailed>(), "{error:#}");
        let reason = format!("{error:#}");
        assert!(reason.starts_with(&expected), "{reason}");
        assert_eq!(times_in(&log), 2);
        assert_eq!(state(here), before);
        assert!(note.exists());

        // After `put_back` there is room for the old state again, which is still too little.
        for _ in 0..2 {
            let error = follow_apart(&machines, low).expect_err("there is too little room");
            assert!(error.is::<WriteFailed>(), "{error:#}");
            assert_eq!(format!("{error:#}"), reason);
            assert_eq!(times_in(&log), 2);
            assert_eq!(state(here), before);
        }

        fs::remove_file(&full).expect("remove");
        let error = follow_apart(&machines, low).expect_err("there is too little room");
        assert_eq!(format!("{error:#}"), reason);
        assert_eq!(times_in(&log), 2);

        let outcome = follow_apart(&machines, high).expect("there is room");
        assert_eq!(outcome, FastForward::Advanced(1));
        assert_eq!(at(here, "HEAD"), new);
        assert_eq!(status(here), "");
        assert!(!note.exists());
        assert_eq!(times_in(&log), 4);
    }

    /// A write that fails for another reason, such as a filter that cannot get a file, is tried
    /// again as before and notes nothing.
    #[test]
    fn a_write_that_failed_for_another_reason_is_tried_again() {
        let machines = Machines::new();
        let here = &machines.here;
        let new = send_large_change(&machines);
        let full = machines.file("full");
        fs::write(&full, "").expect("write");
        let log = fail_first_in_checkout(&machines, here, &full, 1000);
        let (_, all) = room_needed(&machines);
        fs::remove_file(&log).expect("remove the log");
        let room = with_margin(all) * 10;

        for times in [2, 4] {
            let error = follow_with(&machines, room).expect_err("the filter fails");
            assert!(error.is::<WriteFailed>(), "{error:#}");
            let text = format!("{error:#}");
            assert!(!text.contains("too full"), "{text}");
            assert_eq!(times_in(&log), times);
            assert!(!note_in(&here.join(".git")).exists());
        }

        fs::remove_file(&full).expect("remove");
        let outcome = follow_with(&machines, room).expect("the filter works");
        assert_eq!(outcome, FastForward::Advanced(1));
        assert_eq!(at(here, "HEAD"), new);
        assert_eq!(status(here), "");
    }

    /// Whoever follows by hand does not need it any more.
    #[test]
    fn the_note_goes_once_the_branch_has_the_commit() {
        let machines = Machines::new();
        let here = &machines.here;
        send_large(&machines, 7);
        follow_with(&machines, 1_000_000).expect_err("there is no room");
        assert!(note_in(&here.join(".git")).exists());

        git(here, &["merge", "-q", "--ff-only", "hub/main"]);

        assert_eq!(machines.follow(), FastForward::Unchanged);
        assert!(!note_in(&here.join(".git")).exists());
    }

    /// Git removes the old file first.
    #[test]
    fn a_large_file_that_changes_needs_no_room_twice() {
        let machines = Machines::new();
        for (byte, free) in [(7, 6_500_000), (8, 3_500_000)] {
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
        let other = follow_with(&machines, 2 * PIECE).expect_err("the filter fails");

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
        // To write so little again makes no difference.
        assert!(!note_in(&here.join(".git")).exists());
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
