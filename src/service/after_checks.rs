//! Looking again after the checks or tests of an item have ended: a sync of its board at the time
//! when the agents that waited for them count as stopped, also when no event follows.

use std::time::Duration;

use jiff::{SignedDuration, Timestamp};

use super::auto_review;
use super::sync;
use crate::config::Config;
use crate::domain::{Board, FinalizeState, Item, SettlesIn, checks_grace, review_settle_grace};
use crate::herdr::Herdr;
use crate::process;
use crate::store::{AgentStateUpdate, Store};

/// Look again after the checks or tests of the item `item_id` have ended: sync `board` in a
/// process of its own at the time when the agents that waited for them count as stopped.
///
/// The process that ends them calls this, so that the board follows when no Herdr event comes
/// and no background timer or live connection runs.
pub fn checks_ended(
    store: &Store,
    board: &Board,
    config: &Config,
    item_id: i64,
) -> anyhow::Result<()> {
    if cfg!(test) || store.path().is_none() {
        // Unit tests and a database in memory have no other process to go on.
        return Ok(());
    }
    let Some(item) = store.get_item_by_id(board.id, item_id)? else {
        return Ok(());
    };
    let at = Timestamp::now();
    let agents = match Herdr::new().agents() {
        Ok(listing) => listing.agents,
        Err(_) => {
            // Without the agents, wait as long as any of them could take.
            let wait = checks_grace().max(review_settle_grace());
            return sync_after(store, board, wait);
        }
    };
    let live = sync::states(&agents);
    let wait =
        waits_of_item(store, config, board, &item, &live, at)?.and_then(|waits| waits.checks_ended);
    match wait {
        Some(wait) => sync_after(store, board, wait),
        None => Ok(()),
    }
}

/// Sync `board` after `wait`, in a process of its own. It ends when this one does, and when
/// Herdr closes the tab this one runs in.
pub fn sync_after(store: &Store, board: &Board, wait: SignedDuration) -> anyhow::Result<()> {
    if cfg!(test) || store.path().is_none() {
        return Ok(());
    }
    let wait: Duration = wait.try_into().unwrap_or_default();
    let millis = u64::try_from(wait.as_nanos().div_ceil(1_000_000)).unwrap_or(u64::MAX);
    process::begin_apart(&[
        "--board",
        &board.slug,
        "sync",
        "--after-ms",
        &millis.to_string(),
    ])?;
    Ok(())
}

/// How long the Developer Agent, Reviewer or Finalizer of `item` waits once its checks or tests
/// have ended, as of `now`, with the agents that Herdr lists in `live`.
fn waits_of_item(
    store: &Store,
    config: &Config,
    board: &Board,
    item: &Item,
    live: &[AgentStateUpdate],
    now: Timestamp,
) -> anyhow::Result<Option<SettlesIn>> {
    let mut longest: Option<SettlesIn> = None;
    for pane in panes_of_item(store, item, live)? {
        for wait in [
            store.agent_settles_in(board.id, &pane, live, now, config.agent_test_limit())?,
            store.finalizer_settles_in(board.id, &pane, live, now, config.agent_test_limit())?,
            auto_review::reviewer_settles_in(store, config, board, &pane, live, now)?,
        ]
        .into_iter()
        .flatten()
        {
            longest = Some(longest.map_or(wait, |it| it.joined(wait)));
        }
    }
    Ok(longest)
}

/// The panes of the agents that may wait for the checks or tests of `item`: its Developer
/// Agent, the Reviewer of its pending review and the Finalizer of its pending round.
fn panes_of_item(
    store: &Store,
    item: &Item,
    live: &[AgentStateUpdate],
) -> anyhow::Result<Vec<String>> {
    let mut panes = Vec::new();
    let mut add = |pane: Option<&str>, name: Option<&str>| {
        if let Some(pane) = pane {
            panes.push(pane.to_string());
        }
        if let Some(name) = name {
            for agent in live {
                if agent.agent_name.as_deref() == Some(name)
                    && let Some(pane) = &agent.pane_id
                {
                    panes.push(pane.clone());
                }
            }
        }
    };
    add(item.pane_id.as_deref(), item.agent_name.as_deref());
    if let Some(review) = store.current_review(item.id)?
        && review.is_pending()
    {
        add(
            review.reviewer_pane.as_deref(),
            Some(&review.reviewer_agent),
        );
    }
    if let Some(finalize) = store.current_finalize(item.id)?
        && finalize.state == FinalizeState::Pending
    {
        add(finalize.pane_id.as_deref(), Some(&finalize.agent));
    }
    panes.sort();
    panes.dedup();
    Ok(panes)
}
