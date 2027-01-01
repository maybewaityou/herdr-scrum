//! `agent-event`, which Herdr runs when the state of an agent changes: a sync of only the boards
//! that have to do with this agent.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::Context;
use jiff::{SignedDuration, Timestamp};

use super::sync::{print_changes, print_notices, review_warnings};
use crate::config::Config;
use crate::domain::SettlesIn;
use crate::herdr::{Herdr, PluginEvent};
use crate::service::auto_review;
use crate::service::{
    Undelivered, announce, boards_of_agent, queue, refresh_changed_badges,
    refresh_workspace_summary, sync_after, sync_agents,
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
    // The boards whose sync after checks was asked for, and when it is due. The same wait
    // is worked out again after a sleep, and must not ask for a second sync.
    let mut wakes: HashMap<i64, Timestamp> = HashMap::new();
    look_until_settled(
        || {
            let sync = sync_agents(&mut store, &herdr, config, &boards)?;
            // What was judged by the sync and what follows from it are judged at one moment, so
            // that a grace which ends in between is waited for and looked at again.
            let at = sync.at;
            let mut settles_in: Option<SignedDuration> = None;
            for (board, changes) in boards.iter().zip(sync.boards) {
                let changes = changes?;
                let label = Some(board.slug.as_str());
                let mode = config.workspace_mode_for(&board.slug);
                print_changes(&changes, label);
                for warning in review_warnings(&store, board, config, &changes.items) {
                    eprintln!("warning: [{}] {warning}", board.slug);
                }
                if !changes.items.is_empty() {
                    refresh_changed_badges(&herdr, &store, board, &changes.items, config);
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
                let mut waits = SettlesIn::default();
                for one in [
                    store.agent_settles_in(
                        board.id,
                        &pane_id,
                        &sync.updates,
                        at,
                        config.agent_test_limit(),
                    )?,
                    store.finalizer_settles_in(
                        board.id,
                        &pane_id,
                        &sync.updates,
                        at,
                        config.agent_test_limit(),
                    )?,
                    auto_review::reviewer_settles_in(
                        &store,
                        config,
                        board,
                        &pane_id,
                        &sync.updates,
                        at,
                    )?,
                ]
                .into_iter()
                .flatten()
                {
                    waits = waits.joined(one);
                }
                if let Some(wait) = waits.checks_ended {
                    if wait.is_positive() {
                        // No event comes when the grace after checks has ended. A sync of its
                        // own looks again then, so that this hook does not hold up Herdr's slots.
                        let due = at.checked_add(wait).ok().unwrap_or(at);
                        if wakes.insert(board.id, due) != Some(due) {
                            sync_after(&store, board, wait)?;
                        }
                    } else {
                        // The grace is over already: look again at once.
                        settles_in = settles_in.max(Some(wait));
                    }
                }
                // Checks that still run hold their agents back; the process that ends them asks
                // for the sync. Only the settle grace is left for this hook to wait out.
                if let Some(wait) = waits.settle {
                    settles_in = settles_in.max(Some(wait));
                }
            }
            Ok(settles_in)
        },
        std::thread::sleep,
    )
}

/// Look until nothing is left to wait for.
///
/// A look that asks for another one at once gets one more try: if that also asks for one,
/// nothing has changed, and waiting for an event that may never come would spin on zero
/// waits. Leave the next look to the next sync. A positive wait is slept through and allows
/// another look without waiting after it, should a grace have ended meanwhile.
fn look_until_settled(
    mut look: impl FnMut() -> anyhow::Result<Option<SignedDuration>>,
    mut sleep: impl FnMut(Duration),
) -> anyhow::Result<()> {
    let mut looked_again = false;
    loop {
        // No event will follow for an agent that has stopped already.
        let Some(wait) = look()? else {
            return Ok(());
        };
        if wait.is_positive() {
            looked_again = false;
            sleep(wait.unsigned_abs());
        } else if looked_again {
            return Ok(());
        } else {
            looked_again = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_without_waiting_is_allowed_once() {
        let mut looks = 0;
        let mut slept = 0;
        look_until_settled(
            || {
                looks += 1;
                Ok(Some(SignedDuration::ZERO))
            },
            |_| slept += 1,
        )
        .expect("the hook ends");
        assert_eq!(looks, 2, "one look at once, and no more");
        assert_eq!(slept, 0);
    }

    #[test]
    fn a_wait_that_is_over_is_looked_at_again_at_once() {
        let mut looks = 0;
        look_until_settled(
            || {
                looks += 1;
                Ok((looks == 1).then_some(SignedDuration::ZERO))
            },
            |_| panic!("there is nothing to wait for"),
        )
        .expect("the hook ends");
        assert_eq!(looks, 2);
    }

    #[test]
    fn a_positive_wait_is_slept_through_and_allows_another_look_at_once() {
        let mut looks = 0;
        let mut slept = Vec::new();
        look_until_settled(
            || {
                looks += 1;
                Ok(match looks {
                    1 => Some(SignedDuration::ZERO),
                    2 => Some(SignedDuration::from_secs(3)),
                    3 => Some(SignedDuration::ZERO),
                    4 => Some(SignedDuration::ZERO),
                    _ => panic!("looked too often"),
                })
            },
            |wait| slept.push(wait),
        )
        .expect("the hook ends");
        assert_eq!(looks, 4);
        assert_eq!(slept, [Duration::from_secs(3)]);
    }
}
