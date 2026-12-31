//! What this computer tells the Main Machines about the Steps and the checks of the items that it has
//! got from them. How the agents are is told as soon as a sync sees it, see `sync`, and all that is
//! known goes with it. A change of the rest alone is told by the step that exchanges messages: it
//! happens often and can wait, and while the Hub cannot be reached nothing is written.

use std::collections::HashMap;
use std::time::Duration;

use super::check_queue::CheckQueue;
use super::{auto_review, live_connection};
use crate::config::Config;
use crate::domain::{CheckRound, OpenCheck};
use crate::store::Store;

/// The checks that are under way of the items whose Main Machines want to hear of them, by the id of
/// the item. One whose process is gone is over, although the database does not know that yet.
pub(super) fn open_checks(
    store: &Store,
    config: &Config,
) -> anyhow::Result<HashMap<i64, OpenCheck>> {
    let mut rounds = Vec::new();
    for item_id in store.heard_items()? {
        let round = store.current_check(item_id)?;
        let is_open =
            |round: &CheckRound| round.is_under_way() && auto_review::is_running(store, round.id);
        rounds.extend(round.filter(is_open));
    }
    if rounds.is_empty() {
        return Ok(HashMap::new());
    }
    CheckQueue::read(store, config)?.note_in(&mut rounds);
    let open = rounds
        .iter()
        .filter_map(|it| Some((it.item_id, it.open()?)));
    Ok(open.collect())
}

/// Write what the Main Machines do not know yet. Returns how soon to come back for what has to wait.
pub(super) fn tell(store: &mut Store, config: &Config) -> anyhow::Result<Option<Duration>> {
    let checks = open_checks(store, config)?;
    let wait = store.tell_progress_of_agents(&checks)?;
    Ok(wait.map(|wait| wait.try_into().unwrap_or_default()))
}

/// Something about the Steps or the checks of an item has changed, which may interest its Main
/// Machine. This cannot fail: at worst, that one hears of it a minute later.
pub(super) fn wake(store: &Store, item_id: i64) {
    if store.is_received(item_id).unwrap_or(false) {
        live_connection::wake(store);
    }
}
