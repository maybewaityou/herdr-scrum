//! How far the work on an item has come at another Machine.
//!
//! It is only recorded here. Taking the commits out of the file and keeping them is up to
//! another process, see [`crate::service::saved_progress`].

use super::handlers::earlier_dispatch;
use crate::domain::dispatch::ProgressPayload;
use crate::domain::{Incoming, Outcome};
use crate::service::bundle::is_commit_id;
use crate::store::{Handling, StoreError};

pub(super) fn progress(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    let progress: Option<ProgressPayload> = serde_json::from_value(message.payload.clone()).ok();
    let is_right = |progress: &ProgressPayload| {
        let commits = [Some(&progress.commit), progress.changes.as_ref()];
        commits
            .into_iter()
            .flatten()
            .all(|commit| is_commit_id(commit))
    };
    let Some(progress) = progress.filter(is_right) else {
        return Ok(Outcome::NotUnderstood);
    };
    Ok(match handling.progress_has_come(message, &progress)? {
        true => Outcome::Done,
        false => earlier_dispatch(),
    })
}
