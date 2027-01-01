//! `base`: the Main Machine tells every Machine that has joined a board where its Base Branch
//! is, with the commits that they lack. What a Machine does with that is in
//! [`crate::service::base_branches`].
//!
//! It does not matter how the commits got there, so nobody has to say that there are some:
//! each step compares where the branch is with what was sent last.

use std::fs;
use std::time::Duration;

use anyhow::Context;
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use serde_json::json;

use super::{Exchange, LIMIT};
use crate::domain::{
    Incoming, MESSAGE_FORMAT, NewMessage, Outcome, ReceivedBase, SentBase, SharedBoard,
};
use crate::hub::{LARGEST_FILE, ListedBoard, Withdrawn};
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
///
/// Without readable settings it reports nothing: which branch is the Base Branch is a setting,
/// and the built-in default or the previous one may be another branch.
pub(in crate::service) fn send_base_branches(
    store: &mut Store,
    exchange: &mut Exchange<'_>,
) -> anyhow::Result<Option<Duration>> {
    if !exchange.settings_known {
        return Ok(None);
    }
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
    let mut packed: Option<(Vec<String>, Result<Packed, u64>)> = None;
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
        let (commit, file) = match &bundle {
            Ok(packed) => (packed.commit.clone(), packed.sha256.clone()),
            Err(_) => (base.commit.clone(), None),
        };
        let message = NewMessage {
            board: &board.hub_id,
            to: &machine,
            kind: BASE,
            payload: json!({
                "format": MESSAGE_FORMAT,
                "branch": base.branch,
                "commit": commit.clone(),
            }),
            file: file.as_deref(),
        };
        let id = store.send_base(&message, &base.branch, &commit, &commits)?;
        match bundle {
            Ok(bundle) => {
                has_written = true;
                packed = Some((commits, Ok(bundle)));
            }
            Err(size) => {
                let name = store
                    .machine_name(&machine)?
                    .unwrap_or_else(|| machine.clone());
                let text = not_sent_text(&base.branch, &name, size);
                store.message_is_refused(&id, text)?;
                exchange.tell(&not_sent_text(
                    &base.branch,
                    exchange.config.display_name(&name),
                    size,
                ));
                packed = Some((commits, Err(size)));
            }
        }
    }
    Ok(has_written)
}

/// Why a Bundle was not sent, and what the human can do on that Machine.
fn not_sent_text(branch: &str, machine: &str, size: u64) -> String {
    const MB: u64 = 1024 * 1024;
    let limit = largest_bundle();
    format!(
        "the message `base` to {machine} was not sent: the commits of {branch} that {machine} \
         lacks are {} MB, and the hub takes {} MB at most; fetch them on {machine} with Git and \
         run `herdr-scrum boards join` there again",
        size.div_ceil(MB),
        limit.div_ceil(MB)
    )
}

/// The largest Bundle that the Hub takes. Tests of a debug build can make it smaller with
/// `HERDR_SCRUM_TEST_BASE_BUNDLE_BYTES`.
fn largest_bundle() -> u64 {
    #[cfg(debug_assertions)]
    if let Ok(bytes) = std::env::var("HERDR_SCRUM_TEST_BASE_BUNDLE_BYTES")
        && let Ok(bytes) = bytes.parse::<u64>()
        && bytes > 0
    {
        return bytes;
    }
    LARGEST_FILE as u64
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
) -> anyhow::Result<Result<Packed, u64>> {
    let limit = largest_bundle();
    let (result, _) = exchange.files.keep(|to| {
        let packed = pack(&base.repo, &base.branch, commits, to)?;
        let sha256 = packed.sha256.clone();
        if sha256.is_some() {
            let size = fs::metadata(to).context("look at the bundle")?.len();
            if size > limit {
                return Ok((Err(size), None));
            }
        }
        Ok((Ok(packed), sha256))
    })?;
    Ok(result)
}
