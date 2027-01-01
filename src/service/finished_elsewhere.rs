//! Removing what an item has left on this computer, once its Main Machine says that it is Done
//! or cancelled (ADR 0005).
//!
//! It goes as after a merge here, see [`super::finalize`]: the worktree and the branch are
//! removed, and what Herdr has open for them is closed. But nobody here has looked at the item,
//! so whatever only this computer has stays, and the human is told: changes that are not
//! committed, and commits that were never reported.
//!
//! A large worktree takes long to remove, and nothing else must wait for that. So the step only
//! starts a process of its own, [`clean_up`]. If that is interrupted, the next step starts
//! another one.

use std::io;
use std::path::Path;

use super::auto_review::tab::Alive;
use super::board_pane::close_workspace;
use super::bundle::Destination;
use super::dod::changes;
use super::finalize::{branch_is_merged, delete_branch, git, remove_worktree, rev_parse};
use super::live_connection;
use super::messages::stop::{board_slug, herdr_of, stop_agent};
use super::notify::{notification_title, notify};
use super::received_rework;
use super::start::worktree_branch;
use super::worktree::item_worktree_path;
use crate::config::Config;
use crate::domain::dispatch::ReceivedDispatch;
use crate::domain::{Board, Item, Message, event_note};
use crate::process;
use crate::store::{Store, StoreError};

/// The lock of the process that cleans up. One does it for all items.
const LOCK: &str = "hub-clean-up";

/// Start the process if there is something to do, and do not wait for it.
pub(super) fn begin(store: &Store) {
    let finished = store.finished_elsewhere().unwrap_or_default();
    // In a unit test, this is not the program. The tests call `clean_up` themselves.
    if cfg!(test) || finished.is_empty() || Alive::is_held(store, LOCK) {
        return;
    }
    // The next step tries again.
    let _ = process::begin_apart(&["hub", "clean-up"]);
}

/// What has become of an item here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanedUp {
    /// Nothing of it is left.
    Removed,
    /// Something stays, because only this computer has it.
    Kept(Kept),
    /// Its agent could not be stopped, for this reason. The next step tries again.
    NotYet(String),
}

/// What stays of an item, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub what: String,
    pub why: String,
}

/// An item that is Done or cancelled at its Main Machine, and what became of it here when this
/// computer cleaned up before leaving or disconnecting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cleaned {
    /// The slug of its board, as its Main Machine calls it.
    pub board: String,
    pub key: String,
    pub outcome: CleanedUp,
}

/// The items that are Done or cancelled at their Main Machines and still have something to do
/// here, on all boards or only on the board `board_id`.
pub(super) fn due(
    store: &Store,
    board_id: Option<i64>,
) -> Result<Vec<(Item, ReceivedDispatch)>, StoreError> {
    let mut due = store.finished_elsewhere()?;
    if let Some(board_id) = board_id {
        due.retain(|(item, _)| item.board_id == board_id);
    }
    Ok(due)
}

/// Take the lock that the process which cleans up holds. `None` when another process is at it,
/// so that this one must not touch an agent or a worktree of an item that is finished elsewhere.
pub(super) fn hold(store: &Store) -> io::Result<Option<Alive>> {
    Alive::hold(store, LOCK)
}

/// Stop the agent of an item that is finished elsewhere, if there still is one. Returns why it
/// could not be stopped yet.
pub(super) fn stop_agent_of(
    store: &mut Store,
    item: &Item,
    received: &ReceivedDispatch,
) -> Result<(), String> {
    // The agent that a Rework starts needs the worktree. Its item is not in Review any more, so
    // it is closed again at the end of that, and the next step finds nobody.
    if received_rework::is_at_it(store, received) {
        return Err("an agent is just being started for its Rework".to_string());
    }
    // It would go on writing to what is removed here.
    stop_agent(store, item).map_err(|error| format!("{error:#}"))
}

/// Why the agent of an item could not be stopped, with where its worktree and its branch stay.
pub(super) fn why_with_place(store: &Store, item: &Item, why: &str) -> Result<String, StoreError> {
    let Some(board) = store.board_by_id(item.board_id)? else {
        return Ok(why.to_string());
    };
    let branch = worktree_branch(&board, item);
    Ok(match item_worktree_path(&board, item) {
        Some(path) => format!(
            "{why}; its worktree {} and its branch {branch} stay here",
            path.display()
        ),
        None => format!("{why}; its branch {branch} stays here"),
    })
}

/// Clean up after an item whose agent has stopped: remove what only this computer has no need
/// for, keep what only it has, mark the item as finished here, and tell the human if something
/// stays.
pub(super) fn after_stopping(
    store: &mut Store,
    config: &Config,
    item: &Item,
    received: &ReceivedDispatch,
) -> anyhow::Result<CleanedUp> {
    let board = store.board_by_id(item.board_id)?;
    let kept = match &board {
        Some(board) => remove(store, board, item, received)?,
        None => None,
    };
    let note = match &kept {
        None => Message::new(event_note::ENDED_BY, []),
        Some(Kept { what, why }) => {
            Message::new(event_note::ENDED_BUT_KEPT, [what.clone(), why.clone()])
        }
    };
    store.is_finished_here(received, &note)?;
    let Some(kept) = kept else {
        return Ok(CleanedUp::Removed);
    };
    if config.notifications.enabled {
        let title = notification_title(board.as_ref().map(|board| board.slug.as_str()));
        let body = format!(
            "{} is finished, but {} stays here: {}",
            item.key, kept.what, kept.why
        );
        // The history of the item says so as well.
        let _ = notify(&config.notifications, &title, &body);
    }
    Ok(CleanedUp::Kept(kept))
}

/// The items that were handled here for a forced disconnect, where each is cleaned up on its own
/// as far as that works. An item whose agent cannot be stopped stays as it is.
pub(super) fn give_up(store: &mut Store, config: &Config) -> anyhow::Result<Vec<Cleaned>> {
    let finished = due(store, None)?;
    if finished.is_empty() {
        return Ok(Vec::new());
    }
    let Some(_alive) = hold(store)? else {
        // Another process is cleaning up. Do not touch what it has in its hands; tell the human
        // where each item is.
        let mut all = Vec::with_capacity(finished.len());
        for (item, _) in finished {
            let why = why_with_place(store, &item, "another `hub clean-up` is still running")?;
            all.push(Cleaned {
                board: board_slug(store, item.board_id)?,
                key: item.key.clone(),
                outcome: CleanedUp::NotYet(why),
            });
        }
        return Ok(all);
    };
    // Another process may have finished some of them between the first look and the lock.
    let finished = due(store, None)?;
    let mut all = Vec::with_capacity(finished.len());
    for (item, received) in finished {
        let board = board_slug(store, item.board_id)?;
        let outcome = match stop_agent_of(store, &item, &received) {
            Ok(()) => after_stopping(store, config, &item, &received)?,
            Err(why) => CleanedUp::NotYet(why_with_place(store, &item, &why)?),
        };
        all.push(Cleaned {
            board,
            key: item.key.clone(),
            outcome,
        });
    }
    if !all.is_empty() {
        // An item may have been dispatched again, which waits for this.
        live_connection::wake(store);
    }
    Ok(all)
}

/// Clean up after the items that are Done or cancelled at their Main Machines, and say what has
/// become of each. Nothing happens if another process is at it.
pub fn clean_up(store: &mut Store, config: &Config) -> anyhow::Result<Vec<(String, CleanedUp)>> {
    let mut all = Vec::new();
    let Some(_alive) = hold(store)? else {
        return Ok(all);
    };
    let mut seen: Vec<String> = Vec::new();
    loop {
        // Others may have arrived meanwhile.
        let finished = store.finished_elsewhere()?.into_iter();
        let next = { finished }.find(|(_, received)| !seen.contains(&received.id));
        let Some((item, received)) = next else {
            break;
        };
        seen.push(received.id.clone());
        let outcome = finish(store, config, &item, &received)?;
        all.push((item.key, outcome));
    }
    if !all.is_empty() {
        // An item may have been dispatched again, which waits for this.
        live_connection::wake(store);
    }
    Ok(all)
}

fn finish(
    store: &mut Store,
    config: &Config,
    item: &Item,
    received: &ReceivedDispatch,
) -> anyhow::Result<CleanedUp> {
    if let Err(why) = stop_agent_of(store, item, received) {
        return Ok(CleanedUp::NotYet(why));
    }
    after_stopping(store, config, item, received)
}

/// Remove the worktree and the branch, and close the workspace.
fn remove(
    store: &Store,
    board: &Board,
    item: &Item,
    received: &ReceivedDispatch,
) -> anyhow::Result<Option<Kept>> {
    let Some(repo) = board.repo_root.as_deref().map(Path::new) else {
        return Ok(None);
    };
    if !repo.is_dir() {
        return Ok(None);
    }
    let branch = worktree_branch(board, item);
    if let Some(path) = item_worktree_path(board, item) {
        let keep = |why: String| {
            let what = format!("its worktree {} on branch {branch}", path.display());
            Ok(Some(Kept { what, why }))
        };
        if path.is_dir() && !changes(&path)?.is_empty() {
            return keep("it has changes that are not committed".to_string());
        }
        let herdr = herdr_of(store, item)?;
        let place = path.to_string_lossy();
        let (place, on) = (Some(&*place), Some(branch.as_str()));
        match remove_worktree(store, &herdr, board, item, place, on, &mut Vec::new()) {
            Ok(Some(workspace)) => {
                // At worst it stays open, without a directory.
                let _ = close_workspace(&herdr, &workspace, Some(repo));
            }
            Ok(None) => {}
            Err(error) => return keep(format!("{error:#}")),
        }
    }
    let Some(tip) = rev_parse(repo, &format!("refs/heads/{branch}")) else {
        return Ok(None);
    };
    let why = if is_at_main_machine(repo, received, &tip) {
        match delete_branch(repo, &branch, &tip) {
            Ok(()) => {
                // What the Main Machine has sent of it.
                let sent = Destination::Item(&received.start.key).reference();
                let _ = git(repo, &["update-ref", "-d", &sent]);
                return Ok(None);
            }
            Err(error) => format!("{error:#}"),
        }
    } else {
        "it has commits that were not reported".to_string()
    };
    let what = format!("its branch {branch}");
    Ok(Some(Kept { what, why }))
}

/// Whether the Main Machine has everything up to `tip`, as far as this computer knows.
fn is_at_main_machine(repo: &Path, received: &ReceivedDispatch, tip: &str) -> bool {
    let base = &received.start.base;
    let arrived = Destination::Branch(&base.branch).reference();
    let returned = Destination::Item(&received.start.key).reference();
    let theirs = [
        received.reported.as_deref(),
        Some(base.commit.as_str()),
        Some(arrived.as_str()),
        Some(returned.as_str()),
    ];
    let mut theirs = theirs
        .into_iter()
        .flatten()
        .filter_map(|commit| rev_parse(repo, commit));
    theirs.any(|commit| branch_is_merged(repo, tip, &commit).unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::Status;
    use crate::domain::dispatch::{ReceivedStep, StopReason};
    use crate::store::received_from_mac;

    #[test]
    fn nothing_is_removed_while_an_agent_is_being_started() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = Store::open(&dir.path().join("scrum.db")).expect("store");
        let board = store.get_or_create_board("demo", "Demo", None);
        let board = board.expect("board");
        let key = received_from_mac(&mut store, &board).key;
        let item = store.get_item(board.id, &key).unwrap().expect("the item");
        store.unlink_item(board.id, &key).expect("unlink");
        let received = store.received_dispatch(item.id).unwrap();
        let received = received.expect("a dispatch");
        let step = ReceivedStep::Ended(StopReason::Done);
        store
            .in_one_transaction(|handling| handling.set_received_step(&received.id, step))
            .expect("stop");

        let config = Config::default();
        let starting = received_rework::hold(&store, &received).expect("lock");
        let [(_, CleanedUp::NotYet(why))] = &clean_up(&mut store, &config).unwrap()[..] else {
            panic!("it has to wait");
        };
        assert!(why.contains("Rework"), "{why}");
        drop(starting);
        let all = clean_up(&mut store, &config).expect("clean up");
        assert_eq!(all, [(key.clone(), CleanedUp::Removed)]);
        let item = store.get_item(board.id, &key).unwrap().expect("the item");
        assert_eq!(item.status, Status::Done);
        assert!(clean_up(&mut store, &config).expect("clean up").is_empty());
    }
}
