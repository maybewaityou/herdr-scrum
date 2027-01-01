//! The Rework of an item that the Main Machine has dispatched to this computer.
//!
//! The `rework` message is only recorded, see [`super::messages`]. A process of its own then
//! does what [`rework_item`] does with an item of this computer: the agent that has done the
//! work gets the reason if it is still there, or else a new one starts in the same worktree.
//! Before that, the branch gets what the Main Machine has added to it.
//!
//! After a merge that has failed, the agent has to merge the newest Base Branch, whose commits
//! come with a message of their own. If they are not here yet, the Rework waits, and so does one
//! whose Bundle builds on them: every step looks whether they have come, however that was. The
//! Main Machine is told as well, and sends the Rework once more with all that is lacking. If that
//! is not enough either, this computer waits no longer, and the Main Machine tells the human.
//!
//! Whatever keeps an agent from going on is told to the Main Machine, where the item is up to
//! the human then. That includes an interruption: nobody knows whether the agent has got the
//! reason already, and it must not get it twice.

use std::io;
use std::path::Path;

use anyhow::{Context, anyhow, bail};

use super::auto_review::tab::Alive;
use super::bundle::{self, Bundle, BundleError, Destination, Keep};
use super::finalize::{branch_is_merged, rev_parse, shell_word};
use super::incoming::move_branch;
use super::live_connection;
use super::messages::Files;
use super::messages::commits::{commits_of, has};
use super::messages::stop::stop_agent;
use super::queue::is_gone;
use super::received::{config_for, learn_difficulty};
use super::refusal::Refusal;
use super::rework::{ReworkOutcome, rework_item};
use super::start::{StartOptions, worktree_branch};
use super::start_queue::repository;
use super::worktree::{CREATION_LIMIT, hold_worktrees};
use crate::config::{AgentLanguage, Config};
use crate::domain::dispatch::{Base, ReceivedDispatch, ReturnedBy, ReworkPayload};
use crate::domain::{Board, Item, ReworkBy, ReworkKind, Status};
use crate::process;
use crate::store::{Handling, NewRework, ReceivedRework, Store, StoreError};

/// What the Main Machine hears if the process is gone that was to begin a Rework.
const INTERRUPTED: &str = "beginning the Rework was interrupted";

/// Name of the lock that shows that some process begins the Rework of a Dispatch.
fn lock_name(received: &ReceivedDispatch) -> String {
    // Its number has come from elsewhere.
    let id = received.id.chars().filter(char::is_ascii_alphanumeric);
    format!("rework-{}", id.collect::<String>())
}

/// Get to be the only process that begins the Rework of a Dispatch.
pub(super) fn hold(store: &Store, received: &ReceivedDispatch) -> io::Result<Option<Alive>> {
    Alive::hold(store, &lock_name(received))
}

/// Whether some process does that at the moment.
pub(super) fn is_at_it(store: &Store, received: &ReceivedDispatch) -> bool {
    Alive::is_held(store, &lock_name(received))
}

/// Start a process for every Rework that has arrived, and end those that were interrupted.
/// Every step calls this. It does not wait for them. One that waits for commits begins once these
/// are here, which takes Git a moment to find out.
///
/// What cannot be read or written now can be at the next step.
pub(super) fn begin(store: &mut Store) {
    for rework in store.reworks_to_begin().unwrap_or_default() {
        let ReceivedRework {
            received, begun_at, ..
        } = &rework;
        let lock = lock_name(received);
        let failed = if begun_at.is_some() {
            is_gone(store, &lock, begun_at.as_deref()).then(|| {
                Alive::forget(store, &lock);
                INTERRUPTED.to_string()
            })
        } else if !still_lacks(store, &rework) && store.claim_rework(received).unwrap_or(false) {
            // In a unit test, this is not the program. The tests call `go_on` themselves.
            let started = match cfg!(test) {
                true => Ok(()),
                false => process::begin_apart(&["hub", "rework", "--", &received.id]),
            };
            started.err().map(|error| error.to_string())
        } else {
            None
        };
        if let Some(why) = failed {
            let _ =
                store.in_one_transaction(|handling| handling.rework_is_not_begun(received, &why));
        }
    }
}

/// Whether any of the commits is still not here that the Rework waits for.
fn still_lacks(store: &Store, rework: &ReceivedRework) -> bool {
    if rework.lacks.is_empty() {
        return false;
    }
    // If that cannot be told now, the next step looks again.
    let has_all = || -> anyhow::Result<bool> {
        let board = board_of(store, &rework.item)?;
        let repo = repository(&board)?;
        for commit in &rework.lacks {
            if !bundle::has(repo, commit)? {
                return Ok(false);
            }
        }
        Ok(true)
    };
    !has_all().unwrap_or(false)
}

/// Begin the Rework that has come for the Dispatch `id`, and tell the Main Machine how that
/// went. `None` if there is nothing to do any more, or if another process does it. If commits are
/// lacking, that is an error, also if the Rework waits for them.
pub fn go_on(
    store: &mut Store,
    config: &Config,
    id: &str,
) -> anyhow::Result<Option<ReworkOutcome>> {
    let mut reworks = store.reworks_to_begin()?.into_iter();
    let Some(rework) = reworks.find(|rework| rework.received.id == id) else {
        return Ok(None);
    };
    let received = &rework.received;
    let Some(_alive) = hold(store, received)? else {
        return Ok(None);
    };
    if config.settings_unreadable {
        store.release_rework(received)?;
        return Ok(None);
    }
    // Without that, another message could take its place meanwhile.
    if rework.begun_at.is_none() && !store.claim_rework(received)? {
        return Ok(None);
    }
    let result = give_to_agent(store, config, &rework);
    let answer = |store: &mut Store, answer: &dyn Fn(&Handling<'_>) -> Result<(), StoreError>| {
        store.in_one_transaction(|handling| answer(handling))
    };
    match &result {
        Ok(outcome) => {
            let new = outcome.started.as_ref().map(|it| it.agent_name.as_str());
            answer(store, &|handling| handling.rework_is_begun(received, new))?;
        }
        Err(error) => {
            let lacking = match error.downcast_ref() {
                Some(BundleError::MissingCommits(lacks)) => {
                    let here = commits_here(store, &rework).ok();
                    here.map(|here| (lacks, here))
                }
                _ => None,
            };
            let why = format!("{error:#}");
            answer(store, &|handling| match &lacking {
                Some((lacks, (commits, not_followed))) => {
                    let main_machine = (received.board.as_str(), received.main_machine.as_str());
                    let has = has(
                        main_machine,
                        commits,
                        Some(&received.id),
                        not_followed.as_ref(),
                    );
                    match rework.rework.may_wait() {
                        true => handling.rework_waits(received, lacks, &has),
                        false => handling.rework_lacks_commits(received, &has),
                    }
                }
                None => handling.rework_is_not_begun(received, &why),
            })?;
        }
    }
    live_connection::wake(store);
    result.map(Some)
}

fn commits_here(
    store: &Store,
    rework: &ReceivedRework,
) -> anyhow::Result<(Vec<String>, Option<crate::domain::NotFollowed>)> {
    let board = board_of(store, &rework.item)?;
    let repo = repository(&board)?;
    let commits = commits_of(repo, &rework.received.start.base.branch)?;
    let not_followed =
        crate::service::base_branches::not_followed_now(store, &rework.received.board, repo);
    Ok((commits, not_followed))
}

/// The board of this computer that the item is on.
fn board_of(store: &Store, item: &Item) -> anyhow::Result<Board> {
    let board = store.board_by_id(item.board_id)?;
    board.context("the board is not here any more")
}

fn give_to_agent(
    store: &mut Store,
    config: &Config,
    received: &ReceivedRework,
) -> anyhow::Result<ReworkOutcome> {
    let ReceivedRework {
        received,
        item,
        rework,
        file,
        ..
    } = received;
    let board = board_of(store, item)?;
    let config = config_for(store, config, &board, &received.start)?;
    let mut options =
        StartOptions::from_config(&config, &board, Some(received.start.agent.clone()))?;
    options.from_commit = Some(rework.head.clone());
    options.hub_base = Some(received.start.base.branch.clone());
    learn_difficulty(store, &board, item, &options)?;

    let repo = repository(&board)?;
    let to_merge = take_in(store, repo, &board, item, received, rework, file.as_deref())?;
    let reason = match &to_merge {
        Some(reference) => {
            let merge = merge_first(reference, &options.language);
            format!("{}\n\n{merge}", rework.reason.trim())
        }
        None => rework.reason.clone(),
    };
    into_review(store, &board, item)?;
    // An earlier version of the Main Machine does not say which commit it has to be.
    let is_unmerged = rework.base.is_some() || rework.by == ReturnedBy::Merge;
    let base = rework.base.as_ref().unwrap_or(&received.start.base);
    let base = Destination::Branch(&base.branch).reference();
    let base = base.strip_prefix("refs/remotes/").unwrap_or(&base);
    let by = match rework.by {
        ReturnedBy::Human => ReworkBy::Human,
        ReturnedBy::AutomaticReview | ReturnedBy::Merge => ReworkBy::AutomaticReview,
    };
    // The Hub message does not tell a rejected review from failed checks, so
    // neither is guessed here.
    let kind = match rework.by {
        ReturnedBy::Human => Some(ReworkKind::Human),
        ReturnedBy::Merge => Some(ReworkKind::Merge),
        ReturnedBy::AutomaticReview if is_unmerged => Some(ReworkKind::Merge),
        ReturnedBy::AutomaticReview => None,
    };
    let new = NewRework {
        by,
        kind,
        agent_kind: None,
        reason: &reason,
        commit: None,
        unmerged_base: is_unmerged.then_some(base),
    };
    rework_item(
        store,
        &board,
        &config,
        &item.key,
        new,
        &options,
        &mut |_| {},
    )
}

/// Have the commits of the Main Machine here, and the branch of the item where it should be.
/// Returns what is left for the agent to merge into it. Nothing changes as long as something is
/// lacking.
///
/// The branch only moves if nothing is lost by that. Its agent may have gone on after the last
/// report, or have rewritten what it reported.
fn take_in(
    store: &Store,
    repo: &Path,
    board: &Board,
    item: &Item,
    received: &ReceivedDispatch,
    rework: &ReworkPayload,
    file: Option<&str>,
) -> anyhow::Result<Option<String>> {
    let head = rework.head.as_str();
    let to = Destination::Item(&rework.key);
    let file = match file {
        Some(name) => Some((Files::of(store)?.path(name), name)),
        None => None,
    };
    let bundle = file.as_ref().map(|(file, sha256)| Bundle { file, sha256 });
    let base = rework.base.as_ref();
    let mut needed = vec![head];
    needed.extend(base.map(|base| base.commit.as_str()));
    bundle::take_out_all(repo, bundle, &needed, Keep::AsPack)?;
    bundle::point(repo, to, head)?;
    if let Some(base) = base {
        have_base_branch(repo, base)?;
    }

    let branch = worktree_branch(board, item);
    let Some(tip) = rev_parse(repo, &format!("refs/heads/{branch}")) else {
        // The new agent begins at `head`.
        return Ok(None);
    };
    let reported = received.reported.as_deref();
    let reported = reported.and_then(|commit| rev_parse(repo, commit));
    for own in [Some(tip.clone()), reported].into_iter().flatten() {
        if branch_is_merged(repo, head, &own)? {
            return Ok(None);
        }
    }
    if branch_is_merged(repo, &tip, head)? {
        match move_branch(store, board, item, repo, head) {
            Ok(_) => return Ok(None),
            Err(error)
                if matches!(
                    error.downcast_ref(),
                    Some(Refusal::UncommittedChanges { .. })
                ) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(Some(to.reference()))
}

/// Have what the agent merges contain the commit of `base`, which is here. The own branch of the
/// human with that name stays where it is.
fn have_base_branch(repo: &Path, base: &Base) -> anyhow::Result<()> {
    let to = Destination::Branch(&base.branch);
    // The message `base` may be dealt with at the same time.
    let _alone = hold_worktrees(repo, CREATION_LIMIT)?;
    // A newer one may have been here first, and what is there must not go back.
    if let Some(newest) = rev_parse(repo, &to.reference())
        && branch_is_merged(repo, &base.commit, &newest)?
    {
        return Ok(());
    }
    bundle::point(repo, to, &base.commit)?;
    Ok(())
}

/// What the agent has to do before anything else if the branch could not be moved.
fn merge_first(reference: &str, language: &AgentLanguage) -> String {
    let reference = shell_word(reference);
    if language.is_chinese() {
        format!(
            "主机上这个工作项的分支还有这里没有的提交，例如合并过基础分支。先提交手头的改动，\
             再运行 `git merge {reference}` 合入它们；有冲突时保留双方改动的意图。\
             这一步最先做，不算合入基础分支的那一次合并。"
        )
    } else {
        format!(
            "On the main machine, the branch of this item has commits that are not here, such as \
             a merge of the Base Branch. First commit what you have, then run \
             `git merge {reference}` to bring them in. Resolve conflicts so that both sides keep \
             doing what they were meant to. Do this before everything else; it does not count as \
             the one merge of the Base Branch."
        )
    }
}

/// The Main Machine returns the item from Review. Here, its agent may still be taken to be at
/// work, for example because it has stopped without a report.
fn into_review(store: &mut Store, board: &Board, item: &Item) -> anyhow::Result<()> {
    match item.status {
        Status::Review => {}
        Status::InProgress | Status::Blocked => {
            store.move_item(board.id, &item.key, Status::Review)?;
        }
        status => bail!("{} is {} there", item.key, status.label()),
    }
    // In another session, nobody can tell the agent anything, and a second one next to it would
    // work on the same files.
    if store.other_session_of_item(item.id)?.is_some() {
        stop_agent(store, item).map_err(|error| anyhow!("stop its earlier agent: {error:#}"))?;
        store.unlink_item(board.id, &item.key)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::bundle::tests::{branches, shell};

    /// A reference with shell characters still reaches Git as one word.
    #[test]
    fn a_reference_with_shell_characters_is_quoted_when_it_is_merged() {
        for reference in ["fix\"x", "a$b", "a;b", "it's"] {
            let (_dir, repo) = branches(&[reference]);
            for language in [AgentLanguage::English, AgentLanguage::Chinese] {
                let text = merge_first(reference, &language);
                let command = text
                    .split('`')
                    .skip(1)
                    .step_by(2)
                    .find(|part| part.starts_with("git merge "))
                    .unwrap_or_else(|| panic!("no merge command in {text}"));
                shell(&repo, command);
            }
        }
        let ordinary = merge_first("refs/scrum/incoming/s-1", &AgentLanguage::English);
        assert!(
            ordinary.contains("`git merge refs/scrum/incoming/s-1`"),
            "{ordinary}"
        );
        assert!(!ordinary.contains("'refs/"), "{ordinary}");
    }
}
