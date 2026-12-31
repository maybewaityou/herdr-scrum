//! `base`: the Main Machine tells every Machine that has joined a board where its Base Branch
//! is, with the commits that they lack. What a Machine does with that is in
//! [`crate::service::base_branches`].
//!
//! It does not matter how the commits got there, so nobody has to say that there are some:
//! each step compares where the branch is with what was sent last.

use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use serde_json::json;

use super::{Exchange, LIMIT};
use crate::domain::{
    Incoming, MESSAGE_FORMAT, NewMessage, Outcome, ReceivedBase, SentBase, SharedBoard,
};
use crate::hub::{ListedBoard, Withdrawn};
use crate::service::base_branches::{BaseBranch, base_branch};
use crate::service::bundle::{Packed, pack};
use crate::store::{Handling, Store, StoreError};

pub(super) const BASE: &str = "base";

/// The Hub forgets a message that nobody has got after 30 days, and it has no effect any more
/// then. A Machine that was off for this long finds a new one in its place.
const LASTS: SignedDuration = SignedDuration::from_hours(20 * 24);

/// The Main Machine says where its Base Branch is.
pub(super) fn handle(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    #[derive(Deserialize)]
    struct Payload {
        branch: String,
        commit: String,
    }

    let Ok(Payload { branch, commit }) = Payload::deserialize(&message.payload) else {
        return Ok(Outcome::NotUnderstood);
    };
    if !handling.has_joined(&message.board, &message.from)? {
        let why = "this computer has not joined the board of that machine";
        return Ok(Outcome::Ignored(why.to_string()));
    }
    let base = ReceivedBase {
        branch,
        commit,
        file: message.file.clone(),
        message: message.id.clone(),
        told: None,
        told_not_followed: None,
        problem: None,
    };
    handling.record_received_base(&message.board, &base)?;
    Ok(Outcome::Done)
}

/// Send the Base Branch of each Shared Board to the Machines that do not have it as it is now.
/// Returns how soon the step has to be done again, `None` for as usual.
///
/// This is a part of the step, so only one process at a time does it. Nothing is read for a
/// board that nobody has joined. What goes wrong with one board does not keep the others.
pub(in crate::service) fn send_base_branches(
    store: &mut Store,
    exchange: &mut Exchange<'_>,
) -> anyhow::Result<Option<Duration>> {
    let mut listed: Option<Vec<ListedBoard>> = None;
    let mut has_written = false;
    let mut problem = None;
    for board in store.shared_boards()? {
        match send_base_branch(store, exchange, &board, &mut listed) {
            Ok(written) => has_written |= written,
            Err(error) => {
                let context = format!("send the base branch of {}", board.slug);
                problem.get_or_insert(error.context(context));
            }
        }
    }
    // The others have it within seconds, and not only after the next step.
    let again = if has_written {
        exchange.run(store)?
    } else {
        None
    };
    problem.map_or(Ok(again), Err)
}

/// Returns whether there is a message to send now. `listed` is what the Hub says about all
/// boards, once it was asked.
fn send_base_branch(
    store: &mut Store,
    exchange: &Exchange<'_>,
    board: &SharedBoard,
    listed: &mut Option<Vec<ListedBoard>>,
) -> anyhow::Result<bool> {
    let machines = store.commits_of_machines(&board.hub_id)?;
    if machines.is_empty() {
        return Ok(false);
    }
    // `hub status` says why there is none.
    let Ok(base) = base_branch(store, board, exchange.config) else {
        return Ok(false);
    };
    let mut due = Vec::new();
    for told in machines {
        let (machine, commits) = (told.machine_id, told.commits);
        let sent = store.sent_base(&board.hub_id, &machine)?;
        if is_due(sent.as_ref(), &base, &commits) {
            due.push((machine, commits, sent));
        }
    }
    if due.is_empty() {
        return Ok(false);
    }

    let listed = match listed {
        Some(listed) => listed,
        None => listed.insert(exchange.hub.within(LIMIT).boards()?),
    };
    let is_it = |it: &&ListedBoard| it.id == board.hub_id && it.main_machine_id == exchange.me;
    let Some(on_hub) = listed.iter().find(is_it) else {
        return Ok(false);
    };
    store.keep_machines(&board.hub_id, &on_hub.machine_ids)?;
    due.retain(|(machine, ..)| on_hub.machine_ids.contains(machine));

    let mut has_written = false;
    // Most of them lack the same.
    let mut packed: Option<(Vec<String>, Packed)> = None;
    for (machine, commits, sent) in due {
        if let Some(sent) = sent
            && !replaces(store, exchange, &sent, &base, &commits)?
        {
            continue;
        }
        let bundle = match packed.take() {
            Some((theirs, bundle)) if theirs == commits => bundle,
            _ => pack_for(exchange, &base, &commits)?,
        };
        let Packed { commit, sha256 } = &bundle;
        let message = NewMessage {
            board: &board.hub_id,
            to: &machine,
            kind: BASE,
            payload: json!({
                "format": MESSAGE_FORMAT,
                "branch": base.branch,
                "commit": commit,
            }),
            file: sha256.as_deref(),
        };
        store.send_base(&message, &base.branch, commit, &commits)?;
        has_written = true;
        packed = Some((commits, bundle));
    }
    Ok(has_written)
}

fn is_about(sent: &SentBase, base: &BaseBranch) -> bool {
    (&sent.branch, &sent.commit) == (&base.branch, &base.commit)
}

/// Whether a Machine that has said it has these `commits` may need another message than the
/// one that it was sent last.
fn is_due(sent: Option<&SentBase>, base: &BaseBranch, commits: &[String]) -> bool {
    let Some(sent) = sent else {
        return true;
    };
    let age = sent.at.map(|at| Timestamp::now().duration_since(at));
    let is_old = age.is_none_or(|age| age > LASTS) && !commits.contains(&sent.commit);
    !is_about(sent, base) || sent.is_unsure || is_old
}

/// Whether a new message has to take the place of the last one, which is taken back then
/// unless the other Machine has it already. So they never pile up for one that is off.
fn replaces(
    store: &mut Store,
    exchange: &Exchange<'_>,
    sent: &SentBase,
    base: &BaseBranch,
    commits: &[String],
) -> anyhow::Result<bool> {
    let says_the_same = is_about(sent, base) && sent.built_on == commits;
    let mut waiting = store.outgoing_messages()?.into_iter();
    if says_the_same && waiting.any(|message| message.id == sent.message) {
        store.trust_sent_base(&sent.message)?;
        return Ok(false);
    }
    // If this process ends before there is a new one, the next step has to look again.
    store.doubt_sent_base(&sent.message)?;
    let withdrawn = exchange.hub.within(LIMIT).withdraw_message(&sent.message)?;
    if says_the_same && withdrawn == Withdrawn::No {
        // It has it, and has not got any further with it. The same once more would not help.
        store.trust_sent_base(&sent.message)?;
        return Ok(false);
    }
    Ok(true)
}

fn pack_for(
    exchange: &Exchange<'_>,
    base: &BaseBranch,
    commits: &[String],
) -> anyhow::Result<Packed> {
    let (commit, sha256) = exchange.files.keep(|to| {
        let packed = pack(&base.repo, &base.branch, commits, to)?;
        Ok((packed.commit, packed.sha256))
    })?;
    Ok(Packed { commit, sha256 })
}
