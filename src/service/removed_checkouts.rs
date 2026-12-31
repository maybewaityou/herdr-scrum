//! Deleting the checkouts in which items of the Merge Queue were Prepared Ahead.
//!
//! A build leaves gigabytes there. Deleting them takes longer than the board on the screen may
//! stand still, and the tab in which it begins is often closed a moment later. So whoever removes
//! such a checkout only gives it another name, with [`set_aside`], and a process of its own
//! deletes the files. By that name everybody can see what is left to do: if the process is killed
//! or the computer goes off, the next sync starts another one.

use std::collections::BTreeSet;
use std::fs::{self, DirEntry};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use super::auto_review::tab::Alive;
use crate::process;
use crate::store::Store;

/// What the name of a directory ends in until its files are deleted.
const REMOVED: &str = ".removed";

/// The lock of the process that deletes. One does it for all boards.
const LOCK: &str = "removed-checkouts";

/// A file in a directory that could not be deleted, for example because another user has written
/// something there. Until it is this old, nobody tries again.
const NOT_DELETED: &str = ".herdr-scrum-not-deleted";
const AGAIN_AFTER: Duration = Duration::from_secs(60 * 60);

/// Take a checkout out of the way. [`begin`] sees to its files.
pub(super) fn set_aside(checkout: &Path) -> io::Result<()> {
    let mut removed = checkout.as_os_str().to_owned();
    removed.push(REMOVED);
    fs::rename(checkout, removed)
}

/// Start the process if there is something to delete, and do not wait for it.
pub(super) fn begin(store: &Store) {
    // In a unit test, this is not the program. The tests call `delete` themselves.
    if cfg!(test) || left_to_delete(store).is_empty() || Alive::is_held(store, LOCK) {
        return;
    }
    // The next sync tries again.
    let _ = process::begin_apart(&["item", "finalize", "clean-up"]);
}

/// Delete what is left of all boards, and say of each directory whether it is gone. Nothing
/// happens if another process is at it.
pub fn delete(store: &Store) -> anyhow::Result<Vec<(PathBuf, bool)>> {
    let mut seen: Vec<(PathBuf, bool)> = Vec::new();
    let Some(_alive) = Alive::hold(store, LOCK)? else {
        return Ok(seen);
    };
    loop {
        // More may have come meanwhile.
        let left = left_to_delete(store).into_iter();
        let next = { left }.find(|path| seen.iter().all(|(known, _)| known != path));
        let Some(path) = next else {
            return Ok(seen);
        };
        // Unlike the standard library, it goes on after a file that it cannot delete.
        let mut rm = Command::new("rm");
        rm.args(["-rf", "--"]).arg(&path).stdin(Stdio::null());
        let _ = process::status(&mut rm);
        let is_gone = !path.is_dir();
        if !is_gone {
            let _ = fs::write(path.join(NOT_DELETED), "");
        }
        seen.push((path, is_gone));
    }
}

/// The directories to delete next to all checkouts that the database knows of, also of those that
/// are gone. With a board, its checkouts are deleted from there. What is left of them is only found
/// if another board has had a checkout in the same place.
fn left_to_delete(store: &Store) -> Vec<PathBuf> {
    let checkouts = store.ahead_checkouts().unwrap_or_default();
    let places: BTreeSet<&Path> = { checkouts.iter() }
        .filter_map(|checkout| Path::new(checkout).parent())
        .collect();
    let entries = places.into_iter().flat_map(fs::read_dir).flatten();
    entries
        .flatten()
        .filter(is_removed)
        .map(|entry| entry.path())
        .filter(|path| !has_just_failed(path))
        .collect()
}

/// Whether [`set_aside`] has named it: `<worktree>-ahead-<id>.removed`.
fn is_removed(entry: &DirEntry) -> bool {
    let name = entry.file_name();
    let ahead = { name.to_str() }
        .and_then(|name| name.strip_suffix(REMOVED))
        .and_then(|name| name.rsplit_once("-ahead-"));
    ahead.is_some_and(|(_, id)| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
        && entry.file_type().is_ok_and(|kind| kind.is_dir())
}

fn has_just_failed(path: &Path) -> bool {
    let failed_at = fs::metadata(path.join(NOT_DELETED)).and_then(|file| file.modified());
    // A time in the future is from before somebody has set the clock.
    failed_at.is_ok_and(|at| at.elapsed().is_ok_and(|since| since < AGAIN_AFTER))
}
