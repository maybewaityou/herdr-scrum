//! The Merge Queue: a board merges one item at a time (ADR 0003).
//!
//! An item that was accepted while another one is merged waits in the database
//! ([`Store::queue_finalize`]). No process watches over the queue. Whoever ends a merge,
//! moves an item or syncs calls [`advance`], which finds out whose turn it is. Starting a
//! Finalizer takes a while, and the process that has ended the last merge often runs in a
//! tab that is about to be closed, so a tab of its own does that, by `item finalize
//! continue` ([`run_turn`]). As with Automatic Review, an agent's sandbox may keep it from
//! Herdr, and the next sync goes on then.

use std::io::{ErrorKind, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;

use anyhow::anyhow;

use super::auto_review::tab::{self, Alive};
use super::auto_review::{self, Notice, Progress};
use super::finalize::{FinalizeOptions, start_queued};
use super::notify::{Undelivered, announce};
use super::refusal::{Refusal, is_cancelled_merge};
use super::start::{create_side_tab, item_label};
use crate::config::Config;
use crate::domain::{AutoReview, Board, Item, ItemFinalize};
use crate::herdr::Herdr;
use crate::store::Store;

/// Name of the lock that shows that some process starts the Finalizer of a round.
pub(super) fn lock_name(round: i64) -> String {
    format!("merge-{round}")
}

/// Whether the process that starts the Finalizer of a round exists.
pub(super) fn is_starting(store: &Store, round: i64) -> bool {
    Alive::is_held(store, &lock_name(round))
}

/// Have the next item merged, if it is anybody's turn. Everything that may have ended a
/// merge calls this, and so does every sync, after it has taken down which Finalizers
/// have stopped.
pub fn advance(store: &mut Store, herdr: &Herdr, board: &Board, config: &Config) -> Progress {
    let mut progress = Progress::default();
    if let Err(error) = try_advance(store, herdr, board, config, &mut progress) {
        progress.warnings.push(format!("Merge Queue: {error:#}"));
    }
    progress
}

fn try_advance(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    progress: &mut Progress,
) -> anyhow::Result<()> {
    let queue = store.merge_queue(board.id)?;
    if queue.is_empty() {
        return Ok(());
    }
    for (key, round) in &queue {
        end_interrupted(store, board, key, round)?;
    }
    for (round, socket) in store.merges_elsewhere(board.id)? {
        if has_ended(herdr, &socket) {
            store.finalizer_stops(&round)?;
        }
    }
    for (key, round) in &queue {
        if round.is_starting() {
            continue;
        }
        if store.is_merging(board.id)? {
            return Ok(());
        }
        if let Some(socket) = store.other_session_of_item(round.item_id)? {
            if is_left_to(store, herdr, round, &socket)? {
                return Ok(());
            }
            continue;
        }
        let Some(item) = store.get_item(board.id, key)? else {
            continue;
        };
        // This saves a tab. The process in there looks once more.
        if let Some(review) = auto_review::accepted_by(store, &item)?
            && !auto_review::may_merge(store, board, config, &item, &review)?
        {
            continue;
        }
        progress
            .notices
            .extend(launch(store, herdr, board, &item, round)?);
        return Ok(());
    }
    Ok(())
}

/// Leave an item to the human if the process that was starting its Finalizer is gone.
fn end_interrupted(
    store: &mut Store,
    board: &Board,
    key: &str,
    round: &ItemFinalize,
) -> anyhow::Result<()> {
    let lock = lock_name(round.id);
    let is_gone = round.is_starting()
        && (Alive::was_killed(store, &lock)
            || (tab::is_overdue(round.opened_at.as_deref()) && !Alive::is_held(store, &lock)));
    // It may have ended just now, and well: the Finalizer is at work then.
    let round = store.finalize_by_id(round.id)?;
    let Some(round) = round.filter(|round| is_gone && round.is_starting()) else {
        return Ok(());
    };
    Alive::forget(store, &lock);
    let item = store.get_item(board.id, key)?;
    let review = match &item {
        Some(item) => auto_review::accepted_by(store, item)?,
        None => None,
    };
    match review {
        Some(review) => {
            let why = AutoReview::ACCEPTING_INTERRUPTED;
            auto_review::merge_did_not_start(store, &review, why)?;
        }
        None => store.fail_to_start(round.id, ItemFinalize::NOT_STARTED)?,
    }
    Ok(())
}

/// Whether to wait until the Herdr session on `socket` starts the Finalizer of one of its
/// items, whose turn it is. It does so with its next sync. That may take long if nothing
/// happens over there, so it does not keep the others waiting forever.
fn is_left_to(
    store: &Store,
    herdr: &Herdr,
    round: &ItemFinalize,
    socket: &str,
) -> anyhow::Result<bool> {
    if has_ended(herdr, socket) {
        return Ok(false);
    }
    if round.due_at.is_none() {
        store.merge_is_due(round.id)?;
        return Ok(true);
    }
    Ok(!tab::is_overdue(round.due_at.as_deref()))
}

/// Whether nothing listens on `socket` any more, so that the agents of that Herdr session
/// are gone. A sandbox may hide the socket; it also hides the one of this session then.
fn has_ended(herdr: &Herdr, socket: &str) -> bool {
    let refused = UnixStream::connect(socket).err().is_some_and(|error| {
        matches!(
            error.kind(),
            ErrorKind::NotFound | ErrorKind::ConnectionRefused
        )
    });
    refused && herdr.workspaces().is_ok()
}

/// Open a tab that starts the Finalizer of an item whose turn it is. `None` when another
/// process does that.
fn launch(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    item: &Item,
    round: &ItemFinalize,
) -> anyhow::Result<Option<Notice>> {
    if !store.claim_merge(round.id)? {
        return Ok(None);
    }
    let key = item.key.clone();
    Ok(Some(match open_tab(store, herdr, board, item, round) {
        Ok(tab) => Notice::Merging { key, tab },
        Err(error) => {
            store.release_merge(round.id)?;
            let (what, reason) = ("starts its Finalizer", format!("{error:#}"));
            Notice::Waiting { key, what, reason }
        }
    }))
}

fn open_tab(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    item: &Item,
    round: &ItemFinalize,
) -> anyhow::Result<String> {
    let dirs = [
        &round.worktree_path,
        &round.source_checkout,
        &board.repo_root,
    ];
    let mut dirs = dirs.into_iter().flatten().map(Path::new);
    let dir = dirs
        .find(|dir| dir.is_dir())
        .ok_or_else(|| anyhow!("the board has no repository checkout"))?;
    let label = format!("{} · start merge", item_label(item));
    let target = create_side_tab(store, herdr, board, item, dir, &label)?;
    store.set_start_tab(round.id, &target.workspace_id, target.tab_id.as_deref())?;
    let command = format!("item finalize continue {} --id {}", item.key, round.id);
    tab::run(herdr, board, &target, &command)?;
    Ok(target.tab_id.unwrap_or(target.pane_id))
}

/// Start the Finalizer of an item whose turn it is: `item finalize continue`, which a tab
/// was opened for. If that fails, the next item gets its turn.
pub fn run_turn(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    id: i64,
    out: &mut dyn Write,
) -> anyhow::Result<()> {
    // To the end: once it is released, the next sync closes this tab.
    let Some(_alive) = Alive::hold_in_turn(store, &lock_name(id))? else {
        return Err(anyhow!("another process already starts the merge of {key}"));
    };
    // What goes wrong is in the history; the transcript is for whoever watches.
    if let Err(error) = take_turn(store, board, config, key, id, out) {
        let _ = writeln!(out, "{key} is not being merged: {error:#}");
    }
    let next = advance(store, &Herdr::new(), board, config);
    for notice in &next.notices {
        let _ = writeln!(out, "{notice}");
    }
    let undelivered = announce(store, board, config, Undelivered::Drop);
    for warning in next.warnings.iter().chain(&undelivered) {
        let _ = writeln!(out, "warning: {warning}");
    }
    Ok(())
}

fn take_turn(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    id: i64,
    out: &mut dyn Write,
) -> anyhow::Result<()> {
    let cancelled = || Refusal::MergeCancelled {
        key: key.to_string(),
    };
    let item = store.get_item(board.id, key)?.ok_or_else(cancelled)?;
    let round = store
        .finalize_by_id(id)?
        .filter(|round| round.is_starting() && round.item_id == item.id)
        .ok_or_else(cancelled)?;
    let review = auto_review::accepted_by(store, &item)?;
    // Nobody may take the acceptance for one that was interrupted.
    let _accepting = match &review {
        Some(review) => {
            if !auto_review::may_merge(store, board, config, &item, review)? {
                return Err(anyhow!("it is not accepted any more"));
            }
            Alive::hold_in_turn(store, &auto_review::lock_name(review.id))?
        }
        None => None,
    };
    let _ = writeln!(out, "\nstarting a Finalizer for {key}…");
    let options = FinalizeOptions::from_config(config, board, round.chosen_agent.clone());
    let started = options
        .ok_or_else(|| anyhow!("finalize is disabled: [finalize] agent is not set any more"))
        .and_then(|options| {
            let options = FinalizeOptions {
                auto_review: review.as_ref().map(|review| review.id),
                ..options
            };
            let settings = config.finalize_for(&board.slug);
            start_queued(store, board, &item, &round, &settings, &options)
        });
    let started = match started {
        Ok(started) => started,
        Err(error) if is_cancelled_merge(&error) => return Err(error),
        Err(error) => {
            let why = format!("{error:#}");
            match &review {
                Some(review) => auto_review::merge_did_not_start(store, review, &why)?,
                None => store.fail_to_start(round.id, &why)?,
            }
            return Err(error);
        }
    };
    if let Some(review) = &review {
        // The Finalizer goes on from here.
        store.end_auto_review(review.id)?;
    }
    let _ = writeln!(out, "{} merges {key}", started.agent_name);
    for message in started.left_open.messages() {
        let _ = writeln!(out, "warning: {message}");
    }
    Ok(())
}
