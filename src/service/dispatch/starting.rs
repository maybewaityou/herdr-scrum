//! What the Main Machine has to look after until the agent of a dispatched item has started at
//! the other Machine. All of it is part of the step that every Machine does at least once a
//! minute, see [`super::super::hub::check_in`], so only one process at a time does it, and it
//! goes on wherever another one was interrupted.
//!
//! What the other Machine answers is handled with the other messages:
//! [`started`](super::super::messages::started) and
//! [`not_started`](super::super::messages::not_started). Nothing is tried again because of a
//! failure. As with the Start Queue (ADR 0004), the item stays Ready and the human hears why.

use std::time::Duration;

use anyhow::Context;
use jiff::{SignedDuration, Timestamp};

use super::{NewDispatch, Parcel, pack_earlier_work, pack_missing, repository, start_payload};
use crate::config::Config;
use crate::domain::dispatch::{Base, DispatchEnd};
use crate::domain::{Item, Message, event_note};
use crate::hub::{Hub, HubError, Withdrawn};
use crate::service::earlier_work::EarlierWork;
use crate::service::finalize::rev_parse;
use crate::service::hub::limit;
use crate::service::messages::Exchange;
use crate::service::start::default_agent_kind;
use crate::service::worktree::base_branch_for_start;
use crate::store::{Starting, Store, StoreError};

/// For how long the Hub may have a `start` message without anybody picking it up. The protocol
/// says so.
const PICKED_UP_WITHIN: SignedDuration = SignedDuration::from_mins(2);

/// How long it may take until the Hub has the file that goes with one. Only a slow connection
/// needs that long. A message without a file has as long as the Hub may have it.
const FILE_SENT_WITHIN: SignedDuration = SignedDuration::from_mins(15);

/// End every Dispatch that the Hub does not take. This goes after the messages are sent, so that
/// the human hears of it right away.
pub fn end_refused(store: &mut Store) -> Result<(), StoreError> {
    for starting in store.starting_dispatches()? {
        if let Some(why) = &starting.refused {
            let end = DispatchEnd::NotStarted(why.clone());
            // Written when the Hub refused the message, with the Hub's own words; kept as it is.
            fail(store, &starting, &end, &Message::verbatim(why))?;
        }
    }
    Ok(())
}

/// End every Dispatch that nobody has picked up in time. Returns how soon the next one is due.
///
/// This goes before the messages are sent: after an hour without a connection, an item must not
/// be started all of a sudden.
pub fn end_overdue(store: &mut Store, hub: &Hub) -> anyhow::Result<Option<Duration>> {
    // The last step may have been interrupted.
    end_refused(store)?;
    let now = Timestamp::now();
    let mut next: Option<Duration> = None;
    let mut problem = None;
    for starting in store.starting_dispatches()? {
        let machine = || starting.dispatch.machine.clone();
        let left = time_left(&starting, now);
        if !left.is_zero() {
            next = Some(next.map_or(left, |next| next.min(left)));
            continue;
        }
        // Ending an earlier Dispatch may have written to the database here. The Hub gets its
        // own time again, so that it is not said to have not answered although it was not
        // asked.
        let (end, note) = match hub.within(limit()).withdraw_message(&starting.dispatch.id) {
            // It will answer.
            Ok(Withdrawn::No) => continue,
            Ok(Withdrawn::Yes) => {
                let note = Message::new(event_note::NOT_PICKED_UP, [machine()]);
                (DispatchEnd::Withdrawn, note)
            }
            Ok(Withdrawn::Unknown) if starting.sent_at.is_none() => {
                let note = Message::new(event_note::NOT_SENT, [machine()]);
                (DispatchEnd::Withdrawn, note)
            }
            // The Hub throws away the messages of a Machine that leaves.
            Ok(Withdrawn::Unknown) => not_started(event_note::HAS_LEFT, [machine()]),
            Err(error) => {
                // The next step asks again. The others may still be fine.
                problem.get_or_insert(error);
                continue;
            }
        };
        fail(store, &starting, &end, &note)?;
    }
    match problem {
        Some(problem) => Err::<_, HubError>(problem).context("take back what was dispatched"),
        None => Ok(next),
    }
}

fn not_started<const N: usize>(
    template: &'static str,
    values: [String; N],
) -> (DispatchEnd, Message) {
    let note = Message::new(template, values);
    (DispatchEnd::NotStarted(note.to_string()), note)
}

/// How long a Dispatch may still wait to be picked up.
fn time_left(starting: &Starting, now: Timestamp) -> Duration {
    let (since, limit) = match starting.sent_at {
        Some(sent_at) => (sent_at, PICKED_UP_WITHIN),
        None if starting.has_file_to_send => (starting.dispatch.dispatched_at, FILE_SENT_WITHIN),
        None => (starting.dispatch.dispatched_at, PICKED_UP_WITHIN),
    };
    // The clock may have been set back since. Asking too early does no harm to one that was
    // picked up.
    let waited = now.duration_since(since).abs();
    Duration::try_from(limit - waited).unwrap_or_default()
}

/// The item is up to the human again, who hears of it once. If the Dispatch is over already,
/// there is nothing to say.
fn fail(
    store: &mut Store,
    starting: &Starting,
    end: &DispatchEnd,
    note: &Message,
) -> Result<(), StoreError> {
    let failed = store
        .in_one_transaction(|handling| handling.dispatch_has_failed(&starting.dispatch, end, note));
    unless_over(failed)
}

fn unless_over(result: Result<(), StoreError>) -> Result<(), StoreError> {
    match result {
        // A human has cancelled the item, or taken it back.
        Err(StoreError::DispatchOver(_) | StoreError::Dispatched { .. }) => Ok(()),
        result => result,
    }
}

/// Dispatch those items once more whose Machine could not use the Bundle, now with what it has
/// said that it lacks. Returns whether there is something new to send.
///
/// A second time it is not tried: a Machine that still lacks something then would go on like
/// that forever. Without readable settings it does nothing, because the Base Branch and the
/// agent come from them.
pub fn dispatch_again(
    store: &mut Store,
    exchange: &mut Exchange<'_>,
    config: &Config,
) -> anyhow::Result<bool> {
    if !exchange.settings_known {
        return Ok(false);
    }
    let mut is_new = false;
    for starting in store.starting_dispatches()? {
        if !starting.lacks_commits {
            continue;
        }
        let machine = starting.dispatch.machine.clone();
        if starting.is_second_attempt {
            let (end, note) = not_started(event_note::STILL_LACKS_COMMITS, [machine]);
            fail(store, &starting, &end, &note)?;
            continue;
        }
        match replace(store, exchange, config, &starting) {
            Ok(()) => is_new = true,
            Err(error) => {
                let why = format!("{error:#}");
                let (end, note) = not_started(event_note::NOT_PACKED, [machine, why]);
                fail(store, &starting, &end, &note)?;
            }
        }
    }
    Ok(is_new)
}

/// Dispatch an item with a new Bundle, instead of what it was dispatched with before.
fn replace(
    store: &mut Store,
    exchange: &mut Exchange<'_>,
    config: &Config,
    starting: &Starting,
) -> anyhow::Result<()> {
    let (dispatch, key) = (&starting.dispatch, &starting.key);
    let board = store.board_by_id(starting.board_id)?;
    let board = board.context("its board does not exist any more")?;
    let item = |store: &Store| -> anyhow::Result<Item> {
        let item = store.get_item(board.id, key)?;
        Ok(item.ok_or_else(|| StoreError::ItemNotFound(key.clone()))?)
    };
    let before = item(store)?;
    let repo = repository(&board, &before)?;
    let branch = super::worktree_branch(&board, &before);
    let configured = config.base_branch_for(&board.slug);
    let base_branch = base_branch_for_start(repo, &before, &branch, configured.as_deref())?;
    let machine = dispatch.machine.as_str();
    let commit = rev_parse(repo, &format!("refs/heads/{base_branch}"));
    let mut base = Base {
        commit: commit.with_context(|| format!("look up the branch {base_branch}"))?,
        branch: base_branch,
    };
    let exchange = Some(exchange);
    let earlier_work = EarlierWork::find(store, &board, &before, repo, &base.commit)?;
    let parcel = if let Some(work) = earlier_work {
        pack_earlier_work(store, exchange, &board, &before, &work, base, machine)?
    } else {
        let packed = pack_missing(store, exchange, &board, repo, &base.branch, machine)?;
        base.commit = packed.commit;
        Parcel {
            base,
            continues: None,
            file: packed.sha256,
        }
    };
    let file = parcel.file.clone();
    let agent = default_agent_kind(config, starting.agent.clone());
    let start = start_payload(store, &board, config, &item(store)?, parcel, &agent)?;
    let new = NewDispatch {
        board_id: board.id,
        machine,
        start: &start,
        file: file.as_deref(),
        replaces: Some(&dispatch.id),
        turn: None,
    };
    let dispatched = store.in_one_transaction(|handling| {
        let dispatched = handling.dispatch(new)?;
        handling.record_dispatch_again(&dispatched, &agent)
    });
    Ok(unless_over(dispatched)?)
}
