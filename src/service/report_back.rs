//! Completion Reports about items that the Main Machine has dispatched to this computer.
//!
//! The report goes to the Main Machine in one message with everything that belongs to it: the
//! commits, the results of the checks and the Follow-ups. It is written together with the
//! change here, so the agent can end as soon as that is done. Whenever the Hub can be reached,
//! the message is sent.

use std::path::Path;

use anyhow::anyhow;

use super::bundle::pack;
use super::live_connection;
use super::messages::files::Files;
use super::refusal::Refusal;
use super::steps_back::open_checks;
use super::worktree::branch_worktree;
use crate::config::Config;
use crate::domain::dispatch::{ReceivedDispatch, ReceivedStep};
use crate::domain::{
    Board, DodCheckResult, Item, MESSAGE_FORMAT, NewMessage, REPORT, ReportPayload, ReportedCheck,
    same_text,
};
use crate::hub::LARGEST_FILE;
use crate::store::{NewReport, Store};

/// Report the work on `item`, which this computer has got with the Dispatch `received`. The item
/// is in Review here afterwards, and the Main Machine has it reviewed, accepted and merged.
///
/// What it gets is a commit, so nothing may be left that is not committed.
pub(super) fn report_back(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
    received: &ReceivedDispatch,
    report: NewReport<'_>,
    caller_pane: Option<&str>,
) -> anyhow::Result<Item> {
    let start = &received.start;
    let key = || item.key.clone();
    match received.step {
        ReceivedStep::Started | ReceivedStep::Reported => {}
        ReceivedStep::Waiting => return Err(Refusal::NotStartedYet { key: key() }.into()),
        ReceivedStep::NotStarted | ReceivedStep::Ended(_) => {
            return Err(Refusal::NotWaitedFor { key: key() }.into());
        }
    }
    let repo = board.repo_root.as_deref().map(Path::new);
    let repo = repo.ok_or_else(|| Refusal::NoRepository {
        board: board.slug.clone(),
    })?;
    let worktree = branch_worktree(repo, &start.branch);
    let worktree = worktree.ok_or_else(|| Refusal::NoWorktree { key: key() })?;
    if let Some(warning) = worktree.uncommitted(&item.key)? {
        return Err(anyhow!("{warning}"));
    }

    // Everything since the work began, however often it was reported before: the Main Machine
    // may have lost what it got.
    let theirs = [start.base.commit.clone()];
    let (commit, file) = Files::of(store)?.keep(|to| {
        let packed = pack(repo, &start.branch, &theirs, to)?;
        if packed.sha256.is_some() {
            guard_size(&item.key, to)?;
        }
        Ok((packed.commit, packed.sha256))
    })?;
    let checks = checks_on(store, item, received, &commit)?;
    let payload = ReportPayload {
        format: MESSAGE_FORMAT,
        key: start.key.clone(),
        dispatch: received.id.clone(),
        summary: report.summary.to_string(),
        commit,
        checks: checks.into_iter().map(ReportedCheck::new).collect(),
        follow_ups: report.follow_ups.to_vec(),
    };
    let message = NewMessage {
        board: &received.board,
        to: &received.main_machine,
        kind: REPORT,
        payload: serde_json::to_value(payload)?,
        file: file.as_deref(),
    };
    let summary = report.summary;
    let check = open_checks(store, config)?.get(&item.id).copied();
    let reported =
        store.report_to_main_machine(board.id, &item.key, summary, &message, check, caller_pane)?;
    live_connection::wake(store);
    Ok(reported)
}

/// The Hub refuses a file that is larger, and by then the agent is gone.
fn guard_size(key: &str, file: &Path) -> anyhow::Result<()> {
    const MB: u64 = 1024 * 1024;
    let size = file.metadata()?.len();
    let largest = u64::try_from(LARGEST_FILE)?;
    if size <= largest {
        return Ok(());
    }
    Err(anyhow!(
        "the commits of {key} are {} MB, and no more than {} MB can go to another machine; is \
         there a file in them that does not belong into the repository?",
        size.div_ceil(MB),
        largest / MB
    ))
}

/// The last results of the checks that the Main Machine wants, on `commit`. One that has passed
/// stays passed.
fn checks_on(
    store: &Store,
    item: &Item,
    received: &ReceivedDispatch,
    commit: &str,
) -> anyhow::Result<Vec<DodCheckResult>> {
    let results = store.checks_on(item.id, commit)?;
    let entries = received.start.definition_of_done.iter();
    let wanted = entries.filter_map(|entry| {
        let command = entry.check()?;
        let mut of_entry = results
            .iter()
            .filter(|result| result.command == command && same_text(&result.text, &entry.text));
        let last = of_entry.clone().next_back()?;
        let result = of_entry.find(|result| result.passed).unwrap_or(last);
        Some(DodCheckResult {
            // Spelled as the Main Machine has it.
            text: entry.text.clone(),
            ..result.clone()
        })
    });
    Ok(wanted.collect())
}
