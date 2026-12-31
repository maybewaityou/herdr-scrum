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
use super::messages::stop::{herdr_of, stop_agent};
use super::notify::{notification_title, notify};
use super::received_rework;
use super::start::worktree_branch;
use super::worktree::item_worktree_path;
use crate::config::Config;
use crate::domain::dispatch::ReceivedDispatch;
use crate::domain::{Board, Item, Message, event_note};
use crate::process;
use crate::store::Store;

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

fn hold(store: &Store) -> io::Result<Option<Alive>> {
    Alive::hold(store, LOCK)
}

fn finish(
    store: &mut Store,
    config: &Config,
    item: &Item,
    received: &ReceivedDispatch,
) -> anyhow::Result<CleanedUp> {
    // The agent that a Rework starts needs the worktree. Its item is not in Review any more, so
    // it is closed again at the end of that, and the next step finds nobody.
    if received_rework::is_at_it(store, received) {
        return Ok(CleanedUp::NotYet(
            "an agent is just being started for its Rework".to_string(),
        ));
    }
    // It would go on writing to what is removed here.
    if let Err(error) = stop_agent(store, item) {
        return Ok(CleanedUp::NotYet(format!("{error:#}")));
    }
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
            let what = format!("its worktree {}", path.display());
            Ok(Some(Kept { what, why }))
        };
        if path.is_dir() && !changes(&path)?.is_empty() {
            return keep("it has changes that are not committed".to_string());
        }
        let herdr = herdr_of(store, item)?;
        let place = path.to_string_lossy();
        let (place, on) = (Some(&*place), Some(branch.as_str()));
        match remove_worktree(store, &herdr, board, place, on, &mut Vec::new()) {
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
