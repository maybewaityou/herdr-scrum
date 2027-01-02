//! Rework: one operation that returns an item from Review to In Progress and
//! tells the Developer Agent why.
//!
//! The CLI and the TUI both call [`rework_item`], so the status, the message to
//! the agent and the record in the history cannot come apart.

use std::path::Path;
use std::slice;

use anyhow::{Context, anyhow};
use serde::Serialize;

use crate::config::{AgentLanguage, Config};
use crate::domain::{
    AgentStatus, Board, CheckState, DodCheckResult, FinalizeState, Item, ItemFinalize, ItemReview,
    Message, NextStep, ReviewState, Rework, ReworkBy, ShownItem, Status, hanging,
};
use crate::herdr::Herdr;
use crate::store::{NewRework, Store, StoreError};

use super::away;
use super::completion::report_instructions;
use super::dod::work_commit;
use super::finalize::{own_command, shell_word};
use super::finish_steps::FinishSteps;
use super::moves::{
    Begun, MoveOptions, MoveOutcome, guard_blockers, merge_next, push_flow_warnings, settle_move,
};
use super::prepare::PreparationStep;
use super::refusal::Refusal;
use super::rework_elsewhere;
use super::start::{
    StartOptions, StartOutcome, finish_steps, guard_assignment, start_rework, worktree_branch,
};
use super::steps::{Round, steps_instructions};
use super::sync::HandBack;
use super::worktree::{mode_of_the_work, started_base_branch};

/// Who will do the Rework of an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recipient {
    /// The linked agent is still running; this is what Herdr calls it.
    Linked(String),
    /// There is no agent to send anything to, so a new one has to start.
    New,
    /// Another agent has the name or pane of the linked one, which cannot be taken for it. A
    /// new one starts.
    Replaced(String),
    /// The Machine with this name, where the item is. It finds out by itself which of the two
    /// it is over there.
    Elsewhere(String),
    /// Another one than the Machine with this name, where the item is: the human has sent that
    /// away. The Start Queue chooses it.
    InsteadOf(String),
    /// The agent of the item or a new one, as this Main Machine finds out: only the copy of its
    /// board is here.
    AsFoundOn(String),
}

#[derive(Debug, Clone, Serialize)]
pub struct ReworkOutcome {
    #[serde(serialize_with = "ShownItem::of")]
    pub item: Item,
    /// The agent that has the reason now, or soon has it on another machine. If its name is not
    /// known there, that of the machine.
    pub agent: String,
    /// The other machine that the reason goes to.
    pub machine: Option<String>,
    /// The machine that had the item and is away. The item waits in the start queue for another
    /// one, whose agent gets the reason.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handed_over_from: Option<String>,
    /// Set when a new agent had to be started.
    pub started: Option<StartOutcome>,
    /// Non-fatal notices, such as an exceeded WIP limit.
    pub warnings: Vec<Message>,
}

/// Whether `item` can be returned for Rework as it is now.
pub(super) fn guard_rework(
    store: &Store,
    board: &Board,
    item: &Item,
    force: bool,
) -> anyhow::Result<()> {
    store.ensure_reworkable(item)?;
    guard_blockers(store, board, &item.key, Status::InProgress, force)
}

/// Who would do the Rework of an `item` in the copy of a board, as far as that says it. `main` is
/// the Main Machine, which decides, also whether the item can be returned at all.
pub fn rework_recipient_there(
    copy: &Store,
    board: &Board,
    config: &Config,
    item: &Item,
    main: String,
) -> anyhow::Result<Recipient> {
    guard_rework(copy, board, item, false)?;
    if let Some(recipient) = elsewhere(copy, board, config, item)? {
        return Ok(recipient);
    }
    let has_agent = item.pane_id.is_some() || item.agent_name.is_some();
    Ok(if has_agent {
        Recipient::AsFoundOn(main)
    } else {
        Recipient::New
    })
}

/// Who would do it if the item is with another Machine than the one of this board.
fn elsewhere(
    store: &Store,
    board: &Board,
    config: &Config,
    item: &Item,
) -> anyhow::Result<Option<Recipient>> {
    let Some(dispatch) = store.open_dispatch(item.id)? else {
        return Ok(None);
    };
    let machine = dispatch.machine;
    let is_elsewhere = away::is_done_elsewhere(store, board, config, item, &machine)?;
    Ok(Some(if is_elsewhere {
        Recipient::InsteadOf(machine)
    } else {
        Recipient::Elsewhere(machine)
    }))
}

/// Who would do the Rework of `item`; the error says why it cannot be returned.
///
/// An agent that is Waiting for Approval cannot take a message, and a second
/// agent next to it would work on the same files. Only a human can answer it.
pub fn rework_recipient(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
    force: bool,
) -> anyhow::Result<Recipient> {
    guard_rework(store, board, item, force)?;
    // Its agent is not here, even if one here has the same name.
    if let Some(recipient) = elsewhere(store, board, config, item)? {
        return Ok(recipient);
    }
    let new = |store: &Store, recipient| guard_assignment(store, item).map(|()| recipient);
    if item.pane_id.is_none() && item.agent_name.is_none() {
        return new(store, Recipient::New);
    }
    // Here, its pane is somebody else's. The human takes the item to this session.
    if !store.is_in_this_session(item.id)? {
        return new(store, Recipient::New);
    }

    let herdr = Herdr::new();
    let unknown = || Refusal::AgentUnknown {
        key: item.key.clone(),
    };
    let look = super::herdr_runs::running_agent(store, &herdr, item).with_context(unknown)?;
    let Some(agent) = look.same else {
        if let Some(other) = look.other {
            let other = other
                .name
                .clone()
                .filter(|name| !name.is_empty())
                .or_else(|| other.pane_id.clone())
                .unwrap_or_default();
            return new(store, Recipient::Replaced(other));
        }
        return new(store, Recipient::New);
    };
    let Some(target) = agent
        .name
        .clone()
        .filter(|name| !name.is_empty())
        .or_else(|| agent.pane_id.clone())
    else {
        return new(store, Recipient::New);
    };
    if agent.status() == AgentStatus::Blocked {
        return Err(waiting_for_approval(item, target).into());
    }
    Ok(Recipient::Linked(target))
}

fn waiting_for_approval(item: &Item, agent: String) -> Refusal {
    Refusal::AgentWaiting {
        key: item.key.clone(),
        agent,
    }
}

/// Return an item from Review to In Progress and tell the Developer Agent why.
///
/// The linked agent gets the reason if it is still running. Otherwise a new one
/// starts as `options` say, where the work is, with every reason so far in its
/// brief; `report` learns how the Preparation for that goes. When the reason
/// reaches no agent, the item stays in Review.
pub fn rework_item(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    rework: NewRework<'_>,
    options: &StartOptions,
    report: &mut dyn FnMut(PreparationStep),
) -> anyhow::Result<ReworkOutcome> {
    rework_item_telling(store, board, config, key, rework, options, report, None)
}

/// [`rework_item`] for somebody who does not wait until an agent has the reason.
#[expect(clippy::too_many_arguments, reason = "one more than `rework_item`")]
pub(super) fn rework_item_telling(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    rework: NewRework<'_>,
    options: &StartOptions,
    report: &mut dyn FnMut(PreparationStep),
    begun: Option<Begun<'_, '_>>,
) -> anyhow::Result<ReworkOutcome> {
    let reason = rework.reason.trim();
    if reason.is_empty() {
        return Err(anyhow!("a Rework needs a reason"));
    }
    let before = store
        .get_item(board.id, key)?
        .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
    let mode = mode_of_the_work(
        store,
        board,
        &before,
        options.workspace_mode,
        options.base_branch.as_deref(),
    );
    let here = work_commit(board, &before, mode);
    let rework = NewRework {
        reason,
        commit: rework.commit.or(here.as_deref()),
        ..rework
    };

    let recipient = rework_recipient(store, board, config, &before, options.force)?;
    // That may have found out that its link leads to somebody else by now.
    let before = store
        .get_item(board.id, key)?
        .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
    match rework.by {
        ReworkBy::Human => store.take_over_item(before.id)?,
        // They may have begun to deal with it in the meantime.
        ReworkBy::AutomaticReview => store.guard_returning(&before)?,
    }
    match recipient {
        Recipient::Elsewhere(_) | Recipient::InsteadOf(_) => {
            let dispatch = store.open_dispatch(before.id)?;
            let dispatch = dispatch.ok_or_else(|| StoreError::NotDispatched(key.to_string()))?;
            let return_item = match recipient {
                Recipient::InsteadOf(_) => rework_elsewhere::return_to_another,
                _ => rework_elsewhere::return_item,
            };
            return_item(store, board, config, before, &dispatch, rework)
        }
        Recipient::Linked(agent) => {
            if let Some(begun) = begun {
                begun(NextStep::Returning);
            }
            tell_linked_agent(store, board, config, before, agent, rework, options)
        }
        // The last one is only for who has no more than a copy of the board.
        Recipient::New | Recipient::Replaced(_) | Recipient::AsFoundOn(_) => {
            let replaced = match &recipient {
                Recipient::Replaced(other) => Some(other.clone()),
                _ => None,
            };
            if let Some(begun) = begun {
                // Whatever speaks against it that is known without a new agent.
                let planned = StartOptions {
                    dry_run: true,
                    ..options.clone()
                };
                start_rework(store, board, &before, rework, &planned, report)?;
                begun(NextStep::Returning);
            }
            let mut started = start_rework(store, board, &before, rework, options, report)?;
            let mut outcome = MoveOutcome::default();
            outcome.warn(started.warning.take());
            if let Some(other) = replaced {
                outcome.warn(Some(super::warnings::linked_agent_replaced(
                    &before.key,
                    &other,
                )));
            }
            push_flow_warnings(
                store,
                board,
                config,
                &[before],
                Status::InProgress,
                &mut outcome,
            );
            merge_next(store, board, config, &mut outcome);
            let item = store
                .get_item(board.id, key)?
                .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
            Ok(ReworkOutcome {
                item,
                agent: started.agent_name.clone(),
                machine: None,
                handed_over_from: None,
                started: Some(started),
                warnings: outcome.warnings,
            })
        }
    }
}

/// The message goes first: a status that says In Progress while nobody knows of
/// the Rework would be worse than an agent that starts a moment early.
fn tell_linked_agent(
    store: &mut Store,
    board: &Board,
    config: &Config,
    before: Item,
    agent: String,
    rework: NewRework<'_>,
    options: &StartOptions,
) -> anyhow::Result<ReworkOutcome> {
    let key = before.key.clone();
    let mode = mode_of_the_work(
        store,
        board,
        &before,
        options.workspace_mode,
        options.base_branch.as_deref(),
    );
    let base = board.repo_root.as_deref().and_then(|repo| {
        let branch = worktree_branch(board, &before);
        let configured = options.base_branch.as_deref();
        started_base_branch(Path::new(repo), &before, &branch, configured).ok()
    });
    let unmerged_base = rework.unmerged_base;
    let steps = finish_steps(
        board,
        &before,
        mode,
        base.as_deref(),
        unmerged_base,
        options,
    );
    let report_steps = steps_instructions(board, &before, Round::Again, options);
    let message = message(
        &before,
        &board.slug,
        rework,
        &report_steps,
        &steps,
        &options.language,
        options.agent_test_max_mins,
    );
    let herdr = Herdr::new();
    if let Err(error) = herdr.agent_prompt(&agent, &message) {
        // It may have asked something since the check.
        if error.is_agent_blocked() {
            return Err(waiting_for_approval(&before, agent).into());
        }
        return Err(anyhow!(
            "{key} stays in Review: cannot send the reason to {agent}: {}",
            error.reason()
        ));
    }

    // Herdr returns from the prompt some time after the agent has started.
    let hand_back = HandBack::begin(store, &herdr, slice::from_ref(&before));
    let mut after = store
        .rework_item(board.id, &key, rework, None)
        .map_err(|error| {
            anyhow!(
                "{agent} already has the reason, but {key} could not be moved to In Progress: \
                 {error}"
            )
        })?;
    let mut outcome = MoveOutcome::default();
    outcome.warn(hand_back.finish(store, slice::from_mut(&mut after), config));
    settle_move(
        store,
        board,
        config,
        before,
        after.clone(),
        MoveOptions::default(),
        &mut outcome,
    );
    merge_next(store, board, config, &mut outcome);
    Ok(ReworkOutcome {
        item: after,
        agent,
        machine: None,
        handed_over_from: None,
        started: None,
        warnings: outcome.warnings,
    })
}

/// What speaks against accepting `item`, as a draft for the reason: the opinion
/// of the Reviewer that rejected it, why the merge failed, or which checks did.
/// The last one to say something counts.
pub fn suggested_reason(
    store: &Store,
    item: &Item,
    language: &AgentLanguage,
) -> anyhow::Result<Option<String>> {
    let rejected = store
        .current_review(item.id)?
        .filter(|review| review.state == ReviewState::Rejected)
        .map(|review| (rejection(&review, language), review.finished_at));
    let not_merged = store
        .current_finalize(item.id)?
        .filter(|finalize| finalize.state == FinalizeState::Failed)
        .map(|finalize| {
            let note = finalize.note.as_deref();
            let reason = finalize_failure(&finalize, note, language);
            (reason, finalize.finished_at)
        });
    let round = store
        .current_check(item.id)?
        .filter(|round| round.state == CheckState::Failed);
    let unchecked = match round {
        Some(round) => store
            .latest_dod_check(item.id)?
            .filter(|(_, results)| results.iter().any(|result| !result.passed))
            .map(|(_, results)| (failed_checks(&results, language), round.finished_at)),
        None => None,
    };
    // On a tie the last one wins: a merge comes after the review.
    let last = [unchecked, rejected, not_merged]
        .into_iter()
        .flatten()
        .filter(|(reason, _)| !reason.is_empty())
        .max_by(|(_, one), (_, other)| one.cmp(other));
    Ok(last.map(|(reason, _)| reason))
}

/// Why the Reviewer rejected an item; empty when it did not say.
pub(super) fn rejection(review: &ItemReview, language: &AgentLanguage) -> String {
    let mut parts = Vec::new();
    if let Some(note) = review.note.as_deref().map(str::trim)
        && !note.is_empty()
    {
        parts.push(note.to_string());
    }
    let zh = language.is_chinese();
    let (criteria, dod) = if zh {
        (
            "未满足的验收标准：",
            "未满足的完成定义（Definition of Done）：",
        )
    } else {
        (
            "Unmet acceptance criteria:",
            "Unmet Definition of Done entries:",
        )
    };
    for (heading, verdicts) in [(criteria, &review.criteria), (dod, &review.dod)] {
        let unmet: Vec<String> = verdicts
            .iter()
            .filter(|entry| !entry.met)
            .map(|entry| {
                let text = entry.text.trim();
                let entry = match entry.note.as_deref().map(str::trim) {
                    Some(note) if !note.is_empty() && zh => format!("{text}：{note}"),
                    Some(note) if !note.is_empty() => format!("{text}: {note}"),
                    _ => text.to_string(),
                };
                format!("- {}", hanging(&entry, 2))
            })
            .collect();
        if !unmet.is_empty() {
            parts.push(format!("{heading}\n{}", unmet.join("\n")));
        }
    }
    parts.join("\n\n")
}

/// Why an item is returned when checks of the Definition of Done failed.
pub(super) fn failed_checks(results: &[DodCheckResult], language: &AgentLanguage) -> String {
    let mut reason = if language.is_chinese() {
        "完成定义（Definition of Done）的校验没有通过：\n"
    } else {
        "Checks of the Definition of Done failed:\n"
    }
    .to_string();
    for result in results.iter().filter(|result| !result.passed) {
        reason.push_str(&failed_check(result, language));
    }
    reason.trim_end().to_string()
}

/// One failed check as a list entry, with the end of what it printed.
pub(super) fn failed_check(result: &DodCheckResult, language: &AgentLanguage) -> String {
    let (text, command) = (result.text.trim(), &result.command);
    let mut entry = match (language.is_chinese(), result.exit_code, &result.machine) {
        (true, Some(code), _) => format!("- {text}：`{command}` 以退出码 {code} 失败\n"),
        (true, None, Some(machine)) => format!("- {text}：`{command}` 在 {machine} 上失败\n"),
        (true, None, None) => format!("- {text}：`{command}` 没有运行完\n"),
        (false, Some(code), _) => {
            format!("- {text}: `{command}` failed with exit code {code}\n")
        }
        (false, None, Some(machine)) => format!("- {text}: `{command}` failed on {machine}\n"),
        (false, None, None) => format!("- {text}: `{command}` did not finish\n"),
    };
    for line in result.output.trim_end().lines() {
        entry.push_str(format!("    {line}").trim_end());
        entry.push('\n');
    }
    entry
}

/// Why an item is returned whose merge failed, for which its Finalizer has given the
/// `note`.
pub(super) fn finalize_failure(
    finalize: &ItemFinalize,
    note: Option<&str>,
    language: &AgentLanguage,
) -> String {
    let heading = match (language.is_chinese(), finalize.base_ref.as_deref()) {
        (true, Some(base)) => format!("合并到 `{base}` 失败"),
        (true, None) => "终结（Finalize）失败".to_string(),
        (false, Some(base)) => format!("The merge into `{base}` failed"),
        (false, None) => "Finalizing the item failed".to_string(),
    };
    match note.map(str::trim) {
        Some(note) if !note.is_empty() && language.is_chinese() => format!("{heading}：\n{note}"),
        Some(note) if !note.is_empty() => format!("{heading}:\n{note}"),
        _ => heading,
    }
}

/// What the agent has to do first with an item that could not be merged into `base`.
///
/// It holds whether or not the Finalizer has undone its merge, and with new commits
/// on the Base Branch since. It takes the place of the merge at the end of the work, see
/// [`Finish`](super::finish_steps::Finish). With `has_item_check`, the steps there say what to
/// test and that there is no second merge.
fn merge_first(base: &str, has_item_check: bool, language: &AgentLanguage) -> String {
    let zh = language.is_chinese();
    let command_base = shell_word(base);
    let (and_test, only_once) = match (has_item_check, zh) {
        (true, _) => ("", String::new()),
        (false, true) => (
            "并运行测试",
            format!("报告前只合并这一次，不用再追 `{base}` 之后的新提交；"),
        ),
        (false, false) => (
            " run the tests on it,",
            format!(
                "Merge `{base}` only this once before you report, and do not follow what is new \
                 there later. "
            ),
        ),
    };
    if zh {
        format!(
            "\
- 先在工作项的检出目录里运行 `git merge {command_base}`，把基础分支合入工作项的分支。\
不管分支上有没有合并失败时留下的合并提交都要运行：`{base}` 可能又有了新提交。\
如果 Git 说还有没完成的合并，先完成它，或者用 `git merge --abort` 撤销后重来。\n\
- 有冲突时，保留双方改动的意图。不要变基，也不要改写已有的提交：它们审核过。\n\
- 然后在合并后的代码上解决上面的问题{and_test}，把合并和修改都提交。\n\
- {only_once}接下来按其余的步骤做。\n"
        )
    } else {
        format!(
            "\
- First run `git merge {command_base}` in the item's checkout, to bring the Base Branch into the \
item's branch. Do that whether or not the merge that failed is still on the branch: `{base}` may \
have new commits. If Git says that a merge is unfinished, conclude it, or undo it with \
`git merge --abort` and merge again.\n\
- Resolve conflicts so that both sides keep doing what they were meant to. Do not rebase or \
rewrite the commits that are there: they were reviewed.\n\
- Then solve the problem above in the merged code,{and_test} and commit both the merge and your \
changes.\n\
- {only_once}Go on with the other steps.\n"
        )
    }
}

/// What an agent that is still running is told. It knows the item, so this is
/// much shorter than a brief. `report_steps` is what [`steps_instructions`] says.
fn message(
    item: &Item,
    board_slug: &str,
    rework: NewRework<'_>,
    report_steps: &str,
    finish: &FinishSteps,
    language: &AgentLanguage,
    agent_test_max_mins: u64,
) -> String {
    let Item { key, title, .. } = item;
    let reason = rework.reason;
    let zh = language.is_chinese();
    let first = rework.unmerged_base.map_or_else(String::new, |base| {
        merge_first(base, finish.has_item_check, language)
    });
    // Who accepts any other item is up to the settings of the board.
    let (outcome, acceptance) = match rework.unmerged_base {
        Some(base) if zh => (
            format!("审核通过并已接受，但合并到 `{base}` 失败"),
            "；报告完工后，它会照常重新检查、审核，然后自动接受和合并",
        ),
        Some(base) => (
            format!("was approved and accepted, but its merge into `{base}` failed. It"),
            "; once you have reported it, it is checked and reviewed again, and then accepted and \
             merged automatically",
        ),
        None if zh => ("没有被接受".to_string(), ""),
        None => ("was not accepted and".to_string(), ""),
    };
    let run_tests = finish.run_tests(language);
    let finish_steps = finish.steps.concat();
    let scrum = own_command();
    let report = report_instructions(&scrum, board_slug, key, language, agent_test_max_mins);
    let mut message = if language.is_chinese() {
        format!(
            "Scrum 工作项 {key}（{title}）{outcome}，已退回返工（Rework）。\n\n\
退回原因：\n{reason}\n\n\
要求：\n\
{first}\
- 在已有工作的基础上继续，逐条解决上面的问题。\n\
{report_steps}\
- 需要重看工作项、验收标准和历史时，运行 `{scrum} --board {board_slug} item show {key}`。\n\
{run_tests}{finish_steps}- 不要自行把工作项标记为完成{acceptance}。\n\
{report}"
        )
    } else {
        format!(
            "Scrum item {key} ({title}) {outcome} is returned to you for Rework.\n\n\
Reason:\n{reason}\n\n\
Instructions:\n\
{first}\
- Continue from the work that is already there, and address every point above.\n\
{report_steps}\
- To see the item, its acceptance criteria and its history again, run `{scrum} --board {board_slug} item show {key}`.\n\
{run_tests}{finish_steps}- Do not mark the item done yourself{acceptance}.\n\
{report}"
        )
    };
    if let Some(directive) = language.reply_directive() {
        message.push('\n');
        message.push_str(&directive);
    }
    message
}

/// The `{rework_reasons}` section of a task brief; empty for an item that never
/// came back from Review. The last Rework is why the agent starts, with the
/// `unmerged_base` of [`NewRework`] and the `has_item_check` of [`FinishSteps`].
pub(super) fn brief_section(
    reworks: &[Rework],
    unmerged_base: Option<&str>,
    has_item_check: bool,
    language: &AgentLanguage,
) -> String {
    if reworks.is_empty() {
        return String::new();
    }
    let zh = language.is_chinese();
    let count = reworks.len();
    let mut section = if zh {
        format!(
            "返工（Rework）：这个工作项已从 Review 退回 {count} 次。\
             之前的工作还在这个仓库里（用 `git log` 和 `git status` 查看），\
             请在它的基础上继续，不要从头开始。\n\
             历次退回原因，从早到晚（较早的可能已经解决，请核实）：\n\n"
        )
    } else {
        let times = if count == 1 {
            "once".to_string()
        } else {
            format!("{count} times")
        };
        format!(
            "Rework: this item was returned from Review {times}. The earlier work is still in this \
             repository (see `git log` and `git status`); continue from it instead of starting \
             over.\n\
             Why it was returned, oldest first (earlier reasons may be fixed already; check):\n\n"
        )
    };
    push_reasons(&mut section, reworks, zh);
    if let Some(base) = unmerged_base {
        section.push_str(&if zh {
            format!(
                "最后一次退回之前，这个工作项已经通过审核并被接受，但合并到 `{base}` 失败。\
                 报告完工后，它会照常重新检查、审核，然后自动接受和合并。因此：\n"
            )
        } else {
            format!(
                "Before it was returned the last time, the item was approved and accepted, but its \
                 merge into `{base}` failed. Once you have reported it, it is checked and reviewed \
                 again, and then accepted and merged automatically. Therefore:\n"
            )
        });
        section.push_str(&merge_first(base, has_item_check, language));
        section.push('\n');
    }
    section
}

/// The same reasons for the Reviewer of the Rework, who is to start with them;
/// empty in the first round.
pub(super) fn review_brief_section(reworks: &[Rework], language: &AgentLanguage) -> String {
    if reworks.is_empty() {
        return String::new();
    }
    let zh = language.is_chinese();
    let count = reworks.len();
    let mut section = if zh {
        format!(
            "返工（Rework）：这个工作项已从 Review 退回 {count} 次，你审核的是返工之后的工作。\
             历次退回的原因，从早到晚：\n\n"
        )
    } else {
        let times = if count == 1 {
            "once".to_string()
        } else {
            format!("{count} times")
        };
        format!(
            "Rework: this item was returned from Review {times}, and you review the work after \
             that. Why it was returned, oldest first:\n\n"
        )
    };
    push_reasons(&mut section, reworks, zh);
    section.push_str(if zh {
        "先逐条核对这些原因是否已经解决，没有解决的按下面的门槛判断。\n\
         然后检查返工有没有改坏别的。以前就有、上面却没有提到的问题，达到门槛才提出。\n\n"
    } else {
        "Check first whether each of these reasons is resolved, and judge what is not by the bar \
         below.\n\
         Then check whether the Rework broke anything else. Raise a problem that was there before \
         and is not listed above only if it reaches the bar.\n\n"
    });
    section
}

/// Every Rework as an entry of a numbered list, each followed by a blank line.
fn push_reasons(section: &mut String, reworks: &[Rework], zh: bool) {
    for (index, rework) in reworks.iter().enumerate() {
        let by = match (rework.by, zh) {
            (ReworkBy::Human, true) => "由人工退回",
            (ReworkBy::Human, false) => "by a human",
            (ReworkBy::AutomaticReview, true) => "由自动审核（Automatic Review）退回",
            (ReworkBy::AutomaticReview, false) => "by Automatic Review",
        };
        let (number, at, reason) = (index + 1, &rework.at, rework.reason.trim());
        section.push_str(&if zh {
            format!("{number}. {at}，{by}：\n{reason}\n\n")
        } else {
            format!("{number}. {at}, {by}:\n{reason}\n\n")
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::WorkspaceMode;
    use crate::domain::DodItem;
    use crate::domain::{EntryVerdict, ItemKind, NewItem, ReviewVerdict};
    use crate::service::bundle::tests::{branches, shell};
    use crate::service::finish_steps::Finish;
    use crate::service::finish_steps::tests::assert_said_once;
    use crate::store::{EntryVerdicts, NewFinalize, NewReview, dispatched_to_mini};

    struct Demo {
        store: Store,
        board: Board,
        item: Item,
    }

    impl Demo {
        fn in_review() -> Self {
            let mut store = Store::open_in_memory().expect("store");
            let board = store
                .get_or_create_board("demo", "Demo", None)
                .expect("board");
            let new = NewItem {
                kind: ItemKind::Task,
                title: "retry uploads".to_string(),
                description: None,
                acceptance: None,
                priority: 3,
                points: None,
                difficulty: None,
                labels: vec![],
                external_ref: None,
                workspace_id: None,
                pane_id: None,
                tab_id: None,
                agent_name: None,
                due_on: None,
                estimate_minutes: None,
                spent_minutes: None,
                goal_item: false,
                machine: None,
            };
            let key = store.create_item(board.id, &new, None).expect("item").key;
            for status in [Status::Ready, Status::InProgress, Status::Review] {
                store.move_item(board.id, &key, status).expect("move");
            }
            let item = store.get_item(board.id, &key).unwrap().unwrap();
            Self { store, board, item }
        }

        fn review(&mut self, verdict: ReviewVerdict, note: &str, entries: EntryVerdicts<'_>) {
            let (board, key) = (self.board.id, self.item.key.as_str());
            self.store
                .start_review(NewReview {
                    auto_review: None,
                    board_id: board,
                    key,
                    reviewer_agent: "review-demo-s-1",
                    agent_kind: "claude",
                    instead_of: None,
                    reviewer_pane: None,
                    reviewer_workspace: None,
                    reviewer_tab: None,
                    token: "t",
                    base_ref: None,
                    head_ref: None,
                    commit: None,
                    settled: &[],
                })
                .expect("start review");
            self.store
                .finish_review(board, key, verdict, Some(note), "t", false, entries)
                .expect("finish review");
        }

        fn failed_merge(&mut self, note: Option<&str>) {
            let (board, key) = (self.board.id, self.item.key.as_str());
            self.store
                .start_finalize(NewFinalize {
                    queued: None,
                    board_id: board,
                    key,
                    agent: "finalize-demo-s-1",
                    pane_id: None,
                    workspace_id: None,
                    tab_id: None,
                    token: "t",
                    base_ref: Some("main"),
                    head_ref: None,
                    worktree_path: None,
                    source_checkout: None,
                    auto_review: None,
                    ahead: None,
                })
                .expect("start finalize");
            self.store
                .fail_finalize(board, key, "t", note)
                .expect("fail finalize");
        }

        fn suggestion(&self, language: AgentLanguage) -> Option<String> {
            suggested_reason(&self.store, &self.item, &language).expect("suggestion")
        }
    }

    /// Whether an agent is still there, only the Main Machine knows.
    #[test]
    fn a_copy_of_a_board_says_as_much_as_it_knows_about_who_does_the_rework() {
        let mut demo = Demo::in_review();
        let recipient = |demo: &Demo, key: &str| {
            let Demo { store, board, .. } = demo;
            let item = store.get_item(board.id, key).expect("read");
            let item = item.expect("there");
            let config = Config::default();
            rework_recipient_there(store, board, &config, &item, "mac".to_string())
        };
        assert_eq!(recipient(&demo, "S-1").expect("in Review"), Recipient::New);
        let (board, pane) = (demo.board.id, Some("w1:p2"));
        let linked = demo.store.link_item(board, "S-1", None, pane, None, None);
        linked.expect("link");
        let on_mac = Recipient::AsFoundOn("mac".to_string());
        assert_eq!(recipient(&demo, "S-1").expect("in Review"), on_mac);

        let key = dispatched_to_mini(&mut demo.store, &demo.board).key;
        let refused = recipient(&demo, &key).expect_err("not in Review");
        let refused = refused.to_string();
        assert!(refused.contains("only an item in Review"), "{refused}");
        let moved = demo.store.move_item(board, &key, Status::Review);
        moved.expect("move");
        let on_mini = Recipient::Elsewhere("mini".to_string());
        assert_eq!(recipient(&demo, &key).expect("in Review"), on_mini);
    }

    /// The end of the work in this `mode`, without any checks.
    fn steps(mode: WorkspaceMode, language: &AgentLanguage) -> FinishSteps {
        let finish = Finish {
            mode,
            dod: &[],
            merged_into: Some("main"),
            is_merged_first: false,
        };
        finish.steps("herdr-scrum", "demo", "S-1", language)
    }

    fn verdict(text: &str, met: bool, note: Option<&str>) -> EntryVerdict {
        EntryVerdict {
            text: text.to_string(),
            met,
            note: note.map(str::to_string),
            checked_commit: None,
        }
    }

    /// Otherwise its agent would not be told to commit.
    #[test]
    fn an_item_that_always_has_a_worktree_is_worked_on_in_one_before_it_exists() {
        let mut demo = Demo::in_review();
        let mode = |demo: &Demo| {
            let shared = WorkspaceMode::Shared;
            mode_of_the_work(&demo.store, &demo.board, &demo.item, shared, None)
        };
        assert_eq!(mode(&demo), WorkspaceMode::Shared);
        let marked = demo.store.set_always_worktree(demo.board.id, "S-1", true);
        demo.item = marked.expect("mark");
        assert_eq!(mode(&demo), WorkspaceMode::Worktree);
    }

    #[test]
    fn the_suggestion_is_the_opinion_of_the_reviewer() {
        let mut demo = Demo::in_review();
        assert_eq!(demo.suggestion(AgentLanguage::English), None);

        let dod = [
            verdict("tests pass", false, Some("2 failed")),
            verdict("changelog", true, Some("fine")),
            verdict("docs", false, None),
        ];
        let criteria = [
            verdict("retries 3 times\nwith a delay", false, Some("only once")),
            verdict("logs it", true, None),
        ];
        let entries = EntryVerdicts {
            criteria: &criteria,
            dod: &dod,
            follow_ups: &[],
        };
        demo.review(ReviewVerdict::Rejected, "The retry has no test.", entries);

        assert_eq!(
            demo.suggestion(AgentLanguage::English).as_deref(),
            Some(
                "The retry has no test.\n\n\
                 Unmet acceptance criteria:\n- retries 3 times\n  with a delay: only once\n\n\
                 Unmet Definition of Done entries:\n- tests pass: 2 failed\n- docs"
            )
        );
        assert_eq!(
            demo.suggestion(AgentLanguage::Chinese).as_deref(),
            Some(
                "The retry has no test.\n\n\
                 未满足的验收标准：\n- retries 3 times\n  with a delay：only once\n\n\
                 未满足的完成定义（Definition of Done）：\n- tests pass：2 failed\n- docs"
            )
        );

        // What was said when it was approved is no reason to return it.
        demo.review(
            ReviewVerdict::Approved,
            "all good",
            EntryVerdicts::default(),
        );
        assert_eq!(demo.suggestion(AgentLanguage::English), None);
    }

    #[test]
    fn a_failed_merge_is_the_suggestion_after_a_review() {
        let mut demo = Demo::in_review();
        demo.review(
            ReviewVerdict::Approved,
            "all good",
            EntryVerdicts::default(),
        );
        demo.failed_merge(Some("conflict in src/a.rs"));
        assert_eq!(
            demo.suggestion(AgentLanguage::English).as_deref(),
            Some("The merge into `main` failed:\nconflict in src/a.rs")
        );
        assert_eq!(
            demo.suggestion(AgentLanguage::Chinese).as_deref(),
            Some("合并到 `main` 失败：\nconflict in src/a.rs")
        );

        demo.failed_merge(None);
        assert_eq!(
            demo.suggestion(AgentLanguage::English).as_deref(),
            Some("The merge into `main` failed")
        );
    }

    #[test]
    fn failed_checks_are_the_suggestion_until_somebody_judges_the_item() {
        let mut demo = Demo::in_review();
        let result = |text: &str, exit_code: Option<i32>, output: &str| DodCheckResult {
            text: text.to_string(),
            command: format!("run {text}"),
            passed: exit_code == Some(0),
            exit_code,
            output: output.to_string(),
            commit: None,
            machine: None,
        };
        let results = [
            result("lint", Some(0), "fine"),
            result("tests", Some(101), "a failed\n\nsee above\n"),
            result("docs", None, "timed out after 1s\n"),
        ];
        let board = demo.board.id;
        let round = demo
            .store
            .request_check(board, &demo.item.key, None)
            .expect("round");
        assert!(demo.store.begin_check(round.id).expect("begin"));
        assert!(
            demo.store
                .finish_check(&round, &results, 0)
                .expect("finish")
        );

        assert_eq!(
            demo.suggestion(AgentLanguage::English).as_deref(),
            Some(
                "Checks of the Definition of Done failed:\n\
                 - tests: `run tests` failed with exit code 101\n    a failed\n\n    see above\n\
                 - docs: `run docs` did not finish\n    timed out after 1s"
            )
        );
        assert_eq!(
            demo.suggestion(AgentLanguage::Chinese).as_deref(),
            Some(
                "完成定义（Definition of Done）的校验没有通过：\n\
                 - tests：`run tests` 以退出码 101 失败\n    a failed\n\n    see above\n\
                 - docs：`run docs` 没有运行完\n    timed out after 1s"
            )
        );

        demo.review(
            ReviewVerdict::Rejected,
            "The tests are wrong.",
            EntryVerdicts::default(),
        );
        assert_eq!(
            demo.suggestion(AgentLanguage::English).as_deref(),
            Some("The tests are wrong.")
        );
    }

    #[test]
    fn reasons_from_an_earlier_visit_to_review_are_not_suggested() {
        let mut demo = Demo::in_review();
        demo.review(
            ReviewVerdict::Rejected,
            "no tests",
            EntryVerdicts::default(),
        );
        demo.failed_merge(Some("conflict"));
        let (board, key) = (demo.board.id, demo.item.key.clone());
        let rework = NewRework {
            commit: None,
            unmerged_base: None,
            by: ReworkBy::Human,
            reason: "no tests",
            kind: None,
            agent_kind: None,
        };
        demo.store
            .rework_item(board, &key, rework, None)
            .expect("rework");
        demo.item = demo
            .store
            .move_item(board, &key, Status::Review)
            .expect("back to review");

        assert_eq!(demo.suggestion(AgentLanguage::English), None);
    }

    #[test]
    fn the_message_says_the_same_in_both_languages() {
        let Demo { board, item, .. } = Demo::in_review();
        for (language, heading, commit) in [
            (
                AgentLanguage::English,
                "Reason:\n",
                "Commit the completed work",
            ),
            (
                AgentLanguage::Chinese,
                "退回原因：\n",
                "提交到该工作项的分支上",
            ),
        ] {
            let rework = NewRework {
                by: ReworkBy::Human,
                reason: "no tests\nno docs",
                commit: None,
                unmerged_base: None,
                kind: None,
                agent_kind: None,
            };
            let mut options = StartOptions {
                language: language.clone(),
                ..StartOptions::default()
            };
            let again = steps_instructions(&board, &item, Round::Again, &options);
            let text = |mode| {
                let steps = steps(mode, &language);
                message(
                    &item,
                    "demo",
                    rework,
                    &again,
                    &steps,
                    &language,
                    crate::config::DEFAULT_AGENT_TEST_MAX_MINS,
                )
            };

            let worktree = text(WorkspaceMode::Worktree);
            assert!(worktree.contains("S-1"), "{worktree}");
            assert!(
                worktree.contains(&format!("{heading}no tests\nno docs\n\n")),
                "{worktree}"
            );
            assert!(worktree.contains(commit), "{worktree}");
            for command in [
                "--board demo item show S-1",
                "--board demo item steps S-1 0/N",
                "--board demo item move S-1 review --summary",
                "--board demo item block S-1 --reason",
            ] {
                assert_eq!(worktree.matches(command).count(), 1, "{worktree}");
            }
            assert_eq!(
                worktree.contains("简体中文"),
                language.is_chinese(),
                "{worktree}"
            );
            assert!(!text(WorkspaceMode::Shared).contains(commit));

            // The Main Machine is told about them.
            options.hub_base = Some("main".to_string());
            let from_another_machine = steps_instructions(&board, &item, Round::Again, &options);
            assert_eq!(from_another_machine, again);
        }
    }

    #[test]
    fn the_message_says_every_rule_once() {
        let item = Demo::in_review().item;
        let dod = [DodItem {
            text: "all green".to_string(),
            check: Some("make test".to_string()),
        }];
        for (language, never_again) in [
            (
                AgentLanguage::English,
                [
                    "Merge `main` only this once before you report",
                    "Do not merge `main` a second time",
                ],
            ),
            (
                AgentLanguage::Chinese,
                ["报告前只合并这一次", "不用第二次合并 `main`"],
            ),
        ] {
            for (mode, dod, unmerged_base) in [
                (WorkspaceMode::Worktree, &dod[..], None),
                (WorkspaceMode::Worktree, &dod[..], Some("main")),
                (WorkspaceMode::Worktree, &[], None),
                (WorkspaceMode::Worktree, &[], Some("main")),
                (WorkspaceMode::Shared, &dod[..], None),
            ] {
                let finish = Finish {
                    mode,
                    dod,
                    merged_into: Some("main"),
                    is_merged_first: unmerged_base.is_some(),
                };
                let finish = finish.steps("herdr-scrum", "demo", "S-1", &language);
                let rework = NewRework {
                    by: ReworkBy::Human,
                    reason: "no docs",
                    commit: None,
                    unmerged_base,
                    kind: None,
                    agent_kind: None,
                };
                let told = message(
                    &item,
                    "demo",
                    rework,
                    "",
                    &finish,
                    &language,
                    crate::config::DEFAULT_AGENT_TEST_MAX_MINS,
                );
                let is_checked = mode == WorkspaceMode::Worktree && !dod.is_empty();
                assert_said_once(&told, is_checked);
                let merges = is_checked || unmerged_base.is_some();
                let times = told.matches("`git merge main`").count();
                assert_eq!(times, usize::from(merges), "{told}");
                // It is said where the agent reads about the checks, or else with the merge.
                let said = never_again.map(|rule| told.matches(rule).count());
                let expected = [merges && !is_checked, is_checked].map(usize::from);
                assert_eq!(said, expected, "{told}");
            }
        }
    }

    /// Whether the agent is still there or a new one has to start.
    #[test]
    fn an_item_that_could_not_be_merged_begins_with_the_base_branch() {
        let item = Demo::in_review().item;
        let reason = "The merge into `main` failed:\n2 tests fail";
        let rework = NewRework {
            by: ReworkBy::AutomaticReview,
            reason,
            commit: None,
            unmerged_base: Some("main"),
            kind: None,
            agent_kind: None,
        };
        let recorded = Rework {
            at: "2026-12-27T10:00:00Z".to_string(),
            by: rework.by,
            kind: None,
            agent_kind: None,
            reason: reason.to_string(),
        };
        for (language, parts) in [
            (
                AgentLanguage::English,
                [
                    "approved and accepted, but its merge into `main` failed",
                    "whether or not the merge that failed is still on the branch",
                    "run the tests",
                    "accepted and merged automatically",
                    "Merge `main` only this once before you report",
                ],
            ),
            (
                AgentLanguage::Chinese,
                [
                    "合并到 `main` 失败",
                    "不管分支上有没有合并失败时留下的合并提交",
                    "运行测试",
                    "自动接受和合并",
                    "报告前只合并这一次，不用再追 `main` 之后的新提交",
                ],
            ),
        ] {
            let steps = steps(WorkspaceMode::Worktree, &language);
            let told = message(
                &item,
                "demo",
                rework,
                "",
                &steps,
                &language,
                crate::config::DEFAULT_AGENT_TEST_MAX_MINS,
            );
            let brief = brief_section(slice::from_ref(&recorded), Some("main"), false, &language);
            for text in [&told, &brief] {
                let merge = text.find("`git merge main`").expect("the first step");
                assert!(text.find(reason).expect("the reason") < merge, "{text}");
                for part in parts {
                    assert!(text.contains(part), "{part} in {text}");
                }
            }
            assert!(!told.contains("a human will review"), "{told}");
            assert!(!told.contains("由人工审核"), "{told}");

            let other = brief_section(slice::from_ref(&recorded), None, false, &language);
            assert!(!other.contains("git merge"), "{other}");
        }
    }

    /// A branch name that the shell would split or expand still reaches Git as one word.
    #[test]
    fn a_base_branch_with_shell_characters_is_quoted_when_it_is_merged_first() {
        for base in ["fix\"x", "a$b", "a;b", "it's"] {
            let (_dir, repo) = branches(&[base]);
            for language in [AgentLanguage::English, AgentLanguage::Chinese] {
                for has_item_check in [false, true] {
                    let text = merge_first(base, has_item_check, &language);
                    let command = text
                        .split('`')
                        .skip(1)
                        .step_by(2)
                        .find(|part| {
                            part.starts_with("git merge ") && !part.starts_with("git merge --abort")
                        })
                        .unwrap_or_else(|| panic!("no merge command in {text}"));
                    shell(&repo, command);
                }
            }
        }
        let ordinary = merge_first("main", true, &AgentLanguage::English);
        assert!(ordinary.contains("`git merge main`"), "{ordinary}");
        assert!(!ordinary.contains("'main'"), "{ordinary}");
    }
}
