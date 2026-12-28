//! What the Merge Queue and the Start Queue of a board have in common.
//!
//! Both are in the database, and no process watches over them. Whoever may have changed
//! something calls [`advance`], and so does every sync. A process that sets out to do the
//! next thing takes that down first, so that no two of them do the same. Doing it takes a
//! while, and the process that comes across it often runs in a tab that is about to be
//! closed, so a tab of its own does it.

use std::io::ErrorKind;
use std::os::unix::net::UnixStream;

use super::auto_review::Progress;
use super::auto_review::tab::{self, Alive};
use super::notify::{Undelivered, announce};
use super::{merge_queue, start_queue};
use crate::config::Config;
use crate::domain::Board;
use crate::herdr::Herdr;
use crate::store::{Store, StoreError};

/// Have the next item of a board merged, and the next ones started, if it is anybody's
/// turn. Everything calls this that may have ended a merge or a dependency, or made room
/// in In Progress, and so does every sync, after it has taken down which agents have
/// stopped.
pub fn advance(store: &mut Store, herdr: &Herdr, board: &Board, config: &Config) -> Progress {
    let mut progress = merge_queue::advance(store, herdr, board, config);
    progress.append(start_queue::advance(store, herdr, board, config));
    progress
}

/// What follows from something that others in a queue may have waited for: they get their
/// turn, and the human hears of those that will not. The caller may be an agent whose
/// sandbox does not allow that; then it is up to the next sync.
pub fn go_on(store: &mut Store, board: &Board, config: &Config) -> Progress {
    let mut progress = advance(store, &Herdr::new(), board, config);
    let undelivered = announce(store, board, config, Undelivered::LeaveToSync);
    progress.warnings.extend(undelivered);
    progress
}

/// Whether the process is gone that was to do something since `opened_at`, and showed
/// with the lock `name` that it exists.
pub(super) fn is_gone(store: &Store, name: &str, opened_at: Option<&str>) -> bool {
    Alive::was_killed(store, name) || (tab::is_overdue(opened_at) && !Alive::is_held(store, name))
}

/// Whether the others wait for something that is up to another Herdr session. It does that
/// with its next sync. That may take long if nothing happens over there, so it does not
/// keep them waiting forever: `due_at` is since when they do, and `is_due` takes that down.
pub(super) fn is_awaited(
    due_at: Option<&str>,
    is_due: impl FnOnce() -> Result<(), StoreError>,
) -> Result<bool, StoreError> {
    if due_at.is_none() {
        is_due()?;
        return Ok(true);
    }
    Ok(!tab::is_overdue(due_at))
}

/// Whether nothing listens on `socket` any more, so that the agents of that Herdr session
/// are gone. A sandbox may hide the socket; it also hides the one of this session then.
pub(super) fn has_ended(herdr: &Herdr, socket: &str) -> bool {
    let refused = UnixStream::connect(socket).err().is_some_and(|error| {
        matches!(
            error.kind(),
            ErrorKind::NotFound | ErrorKind::ConnectionRefused
        )
    });
    refused && herdr.workspaces().is_ok()
}
