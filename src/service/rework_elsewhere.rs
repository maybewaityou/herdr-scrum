//! Returning an item for Rework that is at another Machine (ADR 0005): the Main Machine gives
//! the reason to the Machine that has done the work, which goes on as it would do here, see
//! [`super::received_rework`].
//!
//! Nobody waits for the answer. The item is In Progress at once, also if the other Machine is
//! Offline: it gets the reason when it is back. If no agent can go on over there, the item is in
//! Review again and it is the human's turn, as after a Rework that has failed here.
//!
//! The branch of the item may have commits by now that the other Machine lacks, such as a merge
//! of the Base Branch. Those go along in a Bundle.
//!
//! After a merge that has failed, the agent has to merge the newest Base Branch. The commits of
//! that go to every Machine with a message of its own, which can be later than the Rework. So the
//! Rework says which commit it is, and does not begin over there without it. If the other Machine
//! says that something is lacking, it gets the Rework once more with all of that.

use std::path::Path;

use anyhow::Context;
use jiff::Timestamp;

use super::bundle::{Destination, Packed};
use super::dispatch::{commits_there, pack, pack_meanwhile, pack_with_base, repository};
use super::finalize::rev_parse;
use super::live_connection;
use super::messages::{Exchange, Files};
use super::moves::{MoveOptions, MoveOutcome, merge_next, settle_move};
use super::rework::ReworkOutcome;
use super::start::{default_agent_kind, worktree_branch};
use crate::config::Config;
use crate::domain::dispatch::{Base, Dispatch, ReturnedBy, ReworkPayload};
use crate::domain::{
    Board, Item, MESSAGE_FORMAT, Message, Presence, ReworkBy, ReworkKind, event_note,
};
use crate::store::{NewRework, OpenRework, Store, StoreError};

/// Return `before`, which is in Review, to the Machine that it was dispatched to. The caller has
/// checked that it may be returned.
pub(super) fn return_item(
    store: &mut Store,
    board: &Board,
    config: &Config,
    before: Item,
    dispatch: &Dispatch,
    rework: NewRework<'_>,
) -> anyhow::Result<ReworkOutcome> {
    let machine = dispatch.machine.as_str();
    let repo = repository(board, &before)?;
    let link = store.hub()?;
    // What it had when the item was dispatched, and what it has given back since.
    let mut theirs = commits_there(store, board, link.as_ref(), machine)?;
    theirs.push(dispatch.base.commit.clone());
    theirs.extend(rev_parse(repo, &Destination::Item(&before.key).reference()));
    let packed = pack_branch(store, board, &before, dispatch, repo, &theirs)
        .with_context(|| format!("return {} to {machine}", before.key))?;
    // If the last merge has failed and no agent has heard of that yet, it still has to be made up
    // for, whoever returns the item now.
    let unmerged = match rework.unmerged_base {
        Some(branch) => Some(branch.to_string()),
        None => store.base_still_to_merge(dispatch)?.map(|it| it.branch),
    };
    let base = unmerged.and_then(|branch| {
        let commit = rev_parse(repo, &format!("refs/heads/{branch}"))?;
        Some(Base { branch, commit })
    });

    let payload = ReworkPayload {
        format: MESSAGE_FORMAT,
        key: before.key.clone(),
        dispatch: dispatch.id.clone(),
        by: match rework.kind {
            Some(ReworkKind::Human) => ReturnedBy::Human,
            Some(ReworkKind::Merge) => ReturnedBy::Merge,
            Some(ReworkKind::Review | ReworkKind::Checks) => ReturnedBy::AutomaticReview,
            None => match (rework.by, rework.unmerged_base) {
                (ReworkBy::Human, _) => ReturnedBy::Human,
                (ReworkBy::AutomaticReview, None) => ReturnedBy::AutomaticReview,
                (ReworkBy::AutomaticReview, Some(_)) => ReturnedBy::Merge,
            },
        },
        reason: rework.reason.to_string(),
        head: packed.commit,
        base,
        repeats: None,
    };
    let file = packed.sha256.as_deref();
    store.in_one_transaction(|handling| {
        handling.return_to_machine(dispatch, rework, &payload, file)
    })?;
    live_connection::wake(store);

    let after = store
        .get_item(board.id, &before.key)?
        .ok_or_else(|| StoreError::ItemNotFound(before.key.clone()))?;
    let mut outcome = MoveOutcome::default();
    if let Some(link) = &link
        && let Presence::Offline(_) = link.presence(machine, Timestamp::now())
    {
        let warning = super::warnings::rework_offline(machine);
        outcome.warn([warning]);
    }
    let agent = after.agent_name.clone();
    let options = MoveOptions::default();
    settle_move(
        store,
        board,
        config,
        before,
        after.clone(),
        options,
        &mut outcome,
    );
    merge_next(store, board, config, &mut outcome);
    Ok(ReworkOutcome {
        item: after,
        agent: agent.unwrap_or_else(|| machine.to_string()),
        machine: Some(machine.to_string()),
        handed_over_from: None,
        started: None,
        warnings: outcome.warnings,
    })
}

/// Return `before`, which is in Review, although the Machine that it was dispatched to is away:
/// another one does the Rework. The item waits for that in the Start Queue, and whoever starts it
/// gives the reason to the agent, see [`super::dispatch`] and [`super::start`].
pub(super) fn return_to_another(
    store: &mut Store,
    board: &Board,
    config: &Config,
    before: Item,
    dispatch: &Dispatch,
    rework: NewRework<'_>,
) -> anyhow::Result<ReworkOutcome> {
    let agent = default_agent_kind(config, None);
    let handed_over =
        store.in_one_transaction(|handling| handling.hand_over_rework(dispatch, rework, &agent))?;
    live_connection::wake(store);

    let mut outcome = MoveOutcome::default();
    let (after, options) = (handed_over.item, MoveOptions::default());
    settle_move(
        store,
        board,
        config,
        before,
        after.clone(),
        options,
        &mut outcome,
    );
    merge_next(store, board, config, &mut outcome);
    let queued = store.queued_start(&after)?;
    Ok(ReworkOutcome {
        item: store.get_item(board.id, &after.key)?.unwrap_or(after),
        agent: queued.map_or(agent, |queued| queued.agent),
        machine: None,
        handed_over_from: Some(handed_over.machine),
        started: None,
        warnings: outcome.warnings,
    })
}

/// What the Machine lacks of the item's branch. Without a branch here, nothing of the work has
/// come back yet, and the Machine has all there is.
fn pack_branch(
    store: &Store,
    board: &Board,
    item: &Item,
    dispatch: &Dispatch,
    repo: &Path,
    theirs: &[String],
) -> anyhow::Result<Packed> {
    let branch = worktree_branch(board, item);
    if rev_parse(repo, &format!("refs/heads/{branch}")).is_none() {
        return Ok(Packed {
            commit: dispatch.base.commit.clone(),
            sha256: None,
        });
    }
    pack(&Files::of(store)?, repo, &branch, theirs, &dispatch.machine)
}

/// Look after the Reworks that the other Machines have not begun yet: send those once more whose
/// Bundle was not enough, and give up those that cannot get there. This is part of the step that
/// every Machine does. Returns whether there is something new to send.
///
/// As with a Dispatch, it is not tried a third time.
pub(super) fn look_after(store: &mut Store, exchange: &mut Exchange<'_>) -> anyhow::Result<bool> {
    let mut is_new = false;
    for open in store.open_reworks()? {
        let machine = open.dispatch.machine.clone();
        if let Some(why) = &open.refused {
            if open.rework.repeats.is_some() && open.has_file {
                // The Machine has the first one and still waits. This one has to get there.
                send_without_file(store, &open, why)?;
                is_new = true;
            } else {
                // Written when the Hub refused the message, with the Hub's own words; kept as it is.
                fail(store, &open, &Message::verbatim(why))?;
            }
        } else if open.lacks_commits && open.is_second_attempt {
            let note = match &open.problem {
                Some(why) => Message::verbatim(why),
                None => Message::new(event_note::STILL_LACKS_COMMITS, [machine]),
            };
            fail(store, &open, &note)?;
        } else if open.lacks_commits {
            // News of the agent may have come since. That does not say that it has the reason: an
            // earlier version tells how the agent is although it does not begin. If the Rework
            // has begun all the same, the second message changes nothing.
            match send_again(store, exchange, &open) {
                Ok(()) => is_new = true,
                Err(error) => fail(store, &open, &not_packed(&machine, &error))?,
            }
        }
    }
    Ok(is_new)
}

fn fail(store: &mut Store, open: &OpenRework, note: &Message) -> Result<(), StoreError> {
    store.in_one_transaction(|handling| handling.rework_has_failed(&open.dispatch, note))?;
    Ok(())
}

fn not_packed(machine: &str, error: &anyhow::Error) -> Message {
    let values = [machine.to_string(), format!("{error:#}")];
    Message::new(event_note::NOT_PACKED, values)
}

/// Send the same Rework with a Bundle that leaves out only what the Machine has just said that
/// it has.
///
/// A Machine that waits for a commit of the Base Branch goes on with the first message as soon as
/// it has that. So it gets a second one in any case, after which it does not wait any more. This
/// computer could not give the Rework up otherwise.
fn send_again(
    store: &mut Store,
    exchange: &mut Exchange<'_>,
    open: &OpenRework,
) -> anyhow::Result<()> {
    let OpenRework {
        dispatch, rework, ..
    } = open;
    let packed = match pack_again(store, exchange, open) {
        Ok(packed) => packed,
        Err(error) if rework.base.is_some() => PackedAgain {
            rework: rework.clone(),
            file: None,
            problem: Some(error),
        },
        Err(error) => return Err(error),
    };
    let rework = ReworkPayload {
        repeats: rework.base.as_ref().map(|_| open.message.clone()),
        ..packed.rework
    };
    let problem = packed.problem.as_ref();
    let problem = problem.map(|error| not_packed(&dispatch.machine, error).to_string());
    let file = packed.file.as_deref();
    store.in_one_transaction(|handling| {
        handling.send_rework_again(dispatch, &rework, file, problem.as_deref())
    })?;
    Ok(())
}

/// The second message was refused because of its Bundle, for the reason `why`.
fn send_without_file(store: &mut Store, open: &OpenRework, why: &str) -> Result<(), StoreError> {
    let OpenRework {
        dispatch, rework, ..
    } = open;
    store.in_one_transaction(|handling| {
        handling.send_rework_again(dispatch, rework, None, Some(why))
    })
}

/// What a Rework is sent with the second time.
struct PackedAgain {
    rework: ReworkPayload,
    file: Option<String>,
    /// Why a part of what the Machine lacks is not in the file.
    problem: Option<anyhow::Error>,
}

fn pack_again(
    store: &mut Store,
    exchange: &mut Exchange<'_>,
    open: &OpenRework,
) -> anyhow::Result<PackedAgain> {
    let OpenRework {
        dispatch, rework, ..
    } = open;
    let board = store.board_by_id(open.board_id)?;
    let board = board.context("its board does not exist any more")?;
    let item = store.get_item(board.id, &rework.key)?;
    let item = item.ok_or_else(|| StoreError::ItemNotFound(rework.key.clone()))?;
    let repo = repository(&board, &item)?;
    let branch = worktree_branch(&board, &item);
    let machine = dispatch.machine.as_str();
    // It can take a while in a large repository, and nothing else may wait for that long.
    pack_meanwhile(store, Some(exchange), &board, machine, |files, theirs| {
        let mut rework = rework.clone();
        let mut problem = None;
        let mut both = None;
        if let Some(base) = &mut rework.base {
            match pack_with_base(files, repo, (&branch, &base.branch), theirs, machine) {
                Ok((packed, commit)) => {
                    base.commit = commit;
                    both = Some(packed);
                }
                // The message `base` may still bring the rest.
                Err(error) => problem = Some(error),
            }
        }
        let packed = match both {
            Some(packed) => packed,
            None => pack(files, repo, &branch, theirs, machine)?,
        };
        rework.head = packed.commit;
        Ok(PackedAgain {
            rework,
            file: packed.sha256,
            problem,
        })
    })
}
