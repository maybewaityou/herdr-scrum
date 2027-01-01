//! `agent-event`, which Herdr runs when the state of an agent changes: a sync of only the boards
//! that have to do with this agent.

use anyhow::Context;

use super::sync::{print_changes, print_notices, review_warnings};
use crate::config::Config;
use crate::herdr::{Herdr, PluginEvent};
use crate::service::auto_review;
use crate::service::{
    Undelivered, announce, boards_of_agent, queue, refresh_changed_badges,
    refresh_workspace_summary, sync_agents,
};
use crate::store::Store;

/// Event hook declared in `herdr-plugin.toml`.
///
/// Herdr starts it for every change of any agent, each time as a new process.
/// What it prints ends up in `herdr plugin log`.
pub fn run(config: &Config) -> anyhow::Result<()> {
    // The status in the event may be outdated by now, so only the pane counts.
    let pane_id = PluginEvent::from_env()
        .and_then(|event| event.data.pane_id)
        .context("HERDR_PLUGIN_EVENT_JSON names no pane; only Herdr runs this command")?;
    let herdr = Herdr::new();

    // Most agents have nothing to do with a board. Their events must not write
    // anything, and that includes creating or upgrading the database.
    let Some(store) = Store::open_default_read_only().context("look into scrum database")? else {
        return Ok(());
    };
    let boards = boards_of_agent(&store, &herdr, &pane_id)?;
    drop(store);
    if boards.is_empty() {
        return Ok(());
    }

    let mut store = Store::open_default().context("open scrum database")?;
    // A look without waiting is allowed once: if the next look still asks for one, nothing
    // has changed, and waiting for an event that may never come would spin on zero waits.
    // Leave the next look to the next sync.
    let mut looked_again = false;
    loop {
        let sync = sync_agents(&mut store, &herdr, config, &boards)?;
        // What was judged by the sync and what follows from it are judged at one moment, so
        // that a grace which ends in between is waited for and looked at again.
        let at = sync.at;
        let mut settles_in = None;
        for (board, changes) in boards.iter().zip(sync.boards) {
            let changes = changes?;
            let label = Some(board.slug.as_str());
            let mode = config.workspace_mode_for(&board.slug);
            print_changes(&changes, label);
            for warning in review_warnings(&store, board, &changes.items, mode) {
                eprintln!("warning: [{}] {warning}", board.slug);
            }
            if !changes.items.is_empty() {
                refresh_changed_badges(&herdr, &store, board, &changes.items, mode);
                refresh_workspace_summary(&herdr, &store, board, mode);
            }
            // The agent may have reported completion, or judged or merged an item, in a
            // sandbox that keeps it from Herdr.
            let mut progress =
                auto_review::advance_at(&mut store, &herdr, board, config, &sync.updates, at)?;
            progress.append(queue::advance(&mut store, &herdr, board, config));
            print_notices(&progress.notices, label, false);
            let undelivered = announce(&store, board, config, Undelivered::Drop);
            for warning in progress.warnings.iter().chain(&undelivered) {
                eprintln!("warning: [{}] {warning}", board.slug);
            }
            settles_in = settles_in
                .max(store.agent_settles_in(board.id, &pane_id, &sync.updates, at)?)
                .max(store.finalizer_settles_in(board.id, &pane_id, &sync.updates, at)?)
                .max(auto_review::reviewer_settles_in(
                    &store,
                    config,
                    board,
                    &pane_id,
                    &sync.updates,
                    at,
                )?);
        }

        // No event will follow for an agent that has stopped already, nor when the checks that it
        // waits for are through.
        let Some(wait) = settles_in else {
            return Ok(());
        };
        if wait.is_positive() {
            looked_again = false;
            std::thread::sleep(wait.unsigned_abs());
        } else if looked_again {
            return Ok(());
        } else {
            looked_again = true;
        }
    }
}
