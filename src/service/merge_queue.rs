//! The Merge Queue: a board merges one item at a time (ADR 0003).
//!
//! An item that was accepted while another one is merged waits in the database
//! ([`Store::queue_finalize`]). [`advance`] finds out whose turn it is, see
//! [`queue`](super::queue). A tab then starts the Finalizer, by `item finalize continue`
//! ([`run_turn`]). As with Automatic Review, an agent's sandbox may keep it from Herdr, and
//! the next sync goes on then.

use std::io::Write;
use std::path::Path;

use anyhow::anyhow;

use super::auto_review::tab::{self, Alive};
use super::auto_review::{self, Notice, Progress};
use super::badges::{refresh_item_badges, refresh_workspace_summary};
use super::finalize::{FinalizeFinish, FinalizeOptions, start_queued};
use super::notify::{Undelivered, announce};
use super::prepare_ahead::{self, Taken, take_over};
use super::queue::{self, is_awaited, is_gone};
use super::refusal::{Refusal, is_cancelled_merge};
use super::removed_checkouts;
use super::sessions::has_ended;
use super::start::{create_side_tab, item_label};
use super::worktree::mode_of_the_work_in;
use crate::config::Config;
use crate::domain::{AutoReview, Board, Item, ItemFinalize, Waiting};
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

/// Have the next item merged, if it is anybody's turn.
pub(super) fn advance(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
) -> Progress {
    let mut progress = Progress::default();
    if let Err(error) = try_advance(store, herdr, board, config, &mut progress) {
        let warning = super::warnings::merge_queue_failed(&format!("{error:#}"));
        progress.warnings.push(warning);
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
    // First: an item whose turn it is may go on with what was prepared for it. If something
    // cannot be tidied up, it is still merged.
    if let Err(error) = prepare_ahead::settle(store, herdr, board) {
        let warning = super::warnings::merge_queue_failed(&format!("{error:#}"));
        progress.warnings.push(warning);
    }
    // Also what is left from before, if somebody did not get to the end with it.
    removed_checkouts::begin(store);
    let queue = store.merge_queue(board.id)?;
    if queue.is_empty() {
        return Ok(());
    }
    for (key, round) in &queue {
        end_interrupted(store, board, key, round)?;
    }
    for (key, round) in &queue {
        if round.is_starting() {
            continue;
        }
        if store.is_merging(board.id)? {
            let prepared = prepare_ahead::prepare_next(store, herdr, board, config)?;
            progress.notices.extend(prepared);
            return Ok(());
        }
        // Nobody else merges an item whose session is gone.
        if let Some(socket) = store.other_session_of_item(round.item_id)?
            && !has_ended(herdr, &socket)
        {
            let is_due = || store.merge_is_due(round.id);
            if is_awaited(round.due_at.as_deref(), is_due)? {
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
            .extend(launch(store, herdr, board, config, &item, round)?);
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
    let is_gone = round.is_starting() && is_gone(store, &lock, round.opened_at.as_deref());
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

/// Open a tab that starts the Finalizer of an item whose turn it is. `None` when another
/// process does that.
fn launch(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    item: &Item,
    round: &ItemFinalize,
) -> anyhow::Result<Option<Notice>> {
    if !store.claim_merge(round.id)? {
        return Ok(None);
    }
    let key = item.key.clone();
    Ok(Some(
        match open_tab(store, herdr, board, config, item, round) {
            Ok(tab) => Notice::Merging { key, tab },
            Err(error) => {
                store.release_merge(round.id)?;
                let (what, reason) = ("starts its Finalizer", format!("{error:#}"));
                Notice::Waiting { key, what, reason }
            }
        },
    ))
}

fn open_tab(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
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
    let mode = config.workspace_mode_for(&board.slug);
    let target = create_side_tab(store, herdr, board, item, mode, dir, &label)?;
    store.set_start_tab(round.id, &target.workspace_id, target.tab_id.as_deref())?;
    let round_id = round.id.to_string();
    tab::run(
        herdr,
        board,
        &target,
        &["item", "finalize", "continue", &item.key, "--id", &round_id],
    )?;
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
    if config.settings_unreadable {
        let item = store.get_item(board.id, key)?;
        if let Some(round) = store
            .finalize_by_id(id)?
            .filter(|round| round.is_starting())
            && item.is_some_and(|item| item.id == round.item_id)
        {
            store.unclaim_merge(round.id)?;
            let _ = writeln!(
                out,
                "{key} is not being merged: config.toml cannot be read; it stays in the Merge \
                 Queue and merges once the file is corrected"
            );
            return Ok(());
        }
    }
    // What goes wrong is in the history; the transcript is for whoever watches.
    let finished = take_turn(store, board, config, key, id, out).unwrap_or_else(|error| {
        let why = Waiting::commands_in(&format!("{error:#}"), key);
        let _ = writeln!(out, "{key} is not being merged: {why}");
        None
    });
    go_on_from_tab(store, board, config, out);
    // Nothing may follow this: Herdr ends this process as well if it runs in there.
    if let Some(warning) = finished.and_then(|finished| finished.close(board)) {
        let _ = writeln!(out, "warning: {warning}");
    }
    Ok(())
}

/// What follows once the step is done that a tab was opened for: others in the queues may have
/// their turn, and the human hears of what they have to know.
pub(super) fn go_on_from_tab(
    store: &mut Store,
    board: &Board,
    config: &Config,
    out: &mut dyn Write,
) {
    let next = queue::advance(store, &Herdr::new(), board, config);
    for notice in &next.notices {
        let _ = writeln!(out, "{}", notice.command_text());
    }
    let undelivered = announce(store, board, config, Undelivered::Drop);
    for warning in next.warnings.iter().chain(&undelivered) {
        let _ = writeln!(out, "warning: {warning}");
    }
}

/// Returns what is left to close if the item is merged already.
fn take_turn(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    id: i64,
    out: &mut dyn Write,
) -> anyhow::Result<Option<Box<FinalizeFinish>>> {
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
    let options = FinalizeOptions::from_config(config, board, round.chosen_agent.clone());
    let started = options
        .ok_or_else(|| anyhow!("finalize is disabled: [finalize] agent is not set any more"))
        .and_then(|options| {
            let options = FinalizeOptions {
                auto_review: review.as_ref().map(|review| review.id),
                ..options
            };
            let herdr = Herdr::new();
            let taken = take_over(store, &herdr, board, config, &item, &round, &options, out)?;
            if let Some(taken) = taken {
                return Ok(Err(taken));
            }
            let _ = writeln!(out, "\nstarting a Finalizer for {key}…");
            let settings = config.finalize_for(&board.slug);
            start_queued(store, board, &item, &round, &settings, &options).map(Ok)
        });
    let started = match started {
        Ok(Ok(started)) => started,
        Ok(Err(taken)) => return Ok(say_taken(store, board, config, &item, taken, out)),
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
    Ok(None)
}

/// Say what came of an item that was Prepared Ahead. Returns what is left to close if it is merged.
fn say_taken(
    store: &Store,
    board: &Board,
    config: &Config,
    item: &Item,
    taken: Taken,
    out: &mut dyn Write,
) -> Option<Box<FinalizeFinish>> {
    let key = &item.key;
    match taken {
        Taken::GoesOn(round) => {
            let _ = writeln!(
                out,
                "{} has prepared {key} ahead, and merges it",
                round.agent
            );
            None
        }
        Taken::Failed(round) => {
            let why = round.note.unwrap_or_default();
            let why = Waiting::commands_in(&why, key);
            let _ = writeln!(out, "{key} could not be merged: {why}");
            None
        }
        Taken::Merged(finished) => {
            let _ = writeln!(out, "{key} was prepared ahead: merged and moved to Done");
            for extra in &finished.extra_changes {
                let _ = writeln!(out, "{}", extra.note());
            }
            for warning in &finished.warnings {
                let _ = writeln!(out, "warning: {warning}");
            }
            let herdr = Herdr::new();
            let mode = mode_of_the_work_in(store, board, config, &finished.item);
            refresh_item_badges(&herdr, store, &finished.item, mode);
            let mode = config.workspace_mode_for(&board.slug);
            refresh_workspace_summary(&herdr, store, board, mode);
            Some(finished)
        }
    }
}
