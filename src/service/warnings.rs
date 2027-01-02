//! Warnings that herdr-scrum itself puts into words, for the board to show after a
//! move, a Rework, an acceptance, a start, a dispatch or taking in work from another
//! Machine.
//!
//! Each is a [`Message`] template with its values, so that the CLI and `--json` keep
//! the English wording and the TUI translates it. [`TEMPLATES`] lists them all; a new
//! warning must be listed here, and a TUI test checks that each has its Chinese in
//! `src/tui/ui/i18n.rs`.

use std::path::Path;

use crate::domain::{
    CheckRound, Difficulty, DodCheckResult, Message, Status, UnmergedWork, Value, event_note,
};

/// Every template that the service puts into a warning of a move, a Rework, a start, a
/// dispatch or taking in work from another Machine.
pub(crate) const TEMPLATES: &[&str] = &[
    "{} worktree has uncommitted changes ({}); commit them before Review so the reviewer diff and finalize merge include them",
    "{} is not ready: {}",
    "{} is not ready: {} (Definition of Ready bypassed with --force)",
    "{}: Definition of Done gate bypassed with --force (recorded)",
    "{}: Definition of Done checks skipped; the board has no repository checkout",
    "{}: Definition of Done checks skipped; all commits of its branch are in {} already",
    "the checkout got another commit while the DoD checks ran, so their results do not count; run `item check {}` again",
    "{} has no worktree on this machine, so there is nothing to check or to report here",
    CheckRound::WORKTREE_GONE,
    CheckRound::WORKTREE_ELSEWHERE,
    CheckRound::IN_CHECKOUT_OF_OTHERS,
    CheckRound::WORKTREE_LOCKED,
    CheckRound::WORKTREE_LOCKED_NO_REASON,
    "{}: the directory of its worktree {} was deleted; the worktree was created again at the \
     same place, and uncommitted changes that were in it are gone",
    "{} does not meet the Definition of Done:\n  - {}",
    "{} (reviewer: {})",
    "{} (reviewer marked it unmet)",
    "{} (`{}` exit {}){}",
    "{} (`{}` did not finish){}",
    "{}: Automatic Review did not start: {}",
    "Automatic Review: {}",
    "{}: Automatic Review: {}",
    "notifications: {}",
    "notification: {}",
    "Merge Queue: {}",
    "Start Queue: {}",
    "{} is Blocked: its agent is Waiting for Approval",
    "{} is Blocked: its agent on {} is Waiting for Approval",
    "{} is in Review again: its agent has exited",
    "{} is in Review again: its agent on {} has exited",
    "cannot tell whether the agent of {} is working: {}; if it is, run `sync` before it stops, or the board will miss that",
    "In Progress has {} item(s) on {}; the WIP limit there is {}",
    "{} has {} item(s) In Progress or on their way; the WIP limit there is {}",
    "Review has {} item(s); the WIP limit is {}",
    "In Progress has {} item(s); the WIP limit is {}",
    "In Progress has {} item(s), including those still starting; the WIP limit is {}",
    "{} is offline; it gets the reason once it is back",
    "the linked agent of {} is gone; {} is another agent, so a new one gets the reason",
    TOO_HARD_BY_NOW,
    PLAN_POINTS_KEPT,
    PLAN_POINTS_NONE_KEPT,
    "{} depends on work that is not in {} as far as Git can tell: {}",
    "{} ({})",
    "no acceptance criteria",
    "no description",
    "not estimated",
    "{} points is above {}; split it",
    "{} open dependency",
    "{} open dependencies",
    event_note::LEFT_OPEN,
    "the tabs of {} stay open in the Herdr session {}",
    "worktree mode needs a Git repository; {} is not one, so {} mode is used",
    "there is other work on {}, which its agent does not begin with; it is kept at {}",
    "not copied, because Git does not ignore them in {}: {}",
    "there is other work on {}, which stays on this computer; it is kept at {}",
    "the hub does not have it yet: {}; the background timer tries again every minute",
    "nothing on this computer listens for the answer, so the item stays Ready until `herdr-scrum watch install` has set that up",
    "nothing on this computer listens to the hub, so what waits for another machine is not started until `herdr-scrum watch install` has set that up",
    "{}: {}",
    "{}; {}",
    "the uncommitted changes in {} had gone to the other machine, so what has come back takes their place; they are kept at {}",
    "{} was at {}, which is not part of the work that has arrived",
    "round cleanup: {}",
    "timebox: {}",
    "--criteria-json ignored: {} has no acceptance criteria",
    "--dod-json ignored: no Definition of Done is configured ({} bytes)",
    "an approval must report every Definition of Done entry with --dod-json; missing: {}",
    "the review approves an item whose Definition of Done is unmet: {}",
];

/// The item, how hard it is, its Machine with the Difficulty Limit of that, and both once more as they
/// are in the settings.
const TOO_HARD_BY_NOW: &str = "{} is {} now, and {} only takes items up to {}: \
     `[machines.{}] max_difficulty = \"{}\"` in config.toml; it cannot be started there unless you \
     change its difficulty or this setting, or assign it to another machine";

/// The plan writes points for a reused item, which keeps the points it has on the board.
const PLAN_POINTS_KEPT: &str =
    "{} already has {} points on the board; the {} points in the plan do not take effect";

/// The plan writes points for a reused item that has none on the board.
const PLAN_POINTS_NONE_KEPT: &str =
    "{} has no points on the board; the {} points in the plan do not take effect";

/// Whether `template` is one of the warnings that [`TEMPLATES`] lists.
pub(crate) const fn is_registered(template: &str) -> bool {
    let mut entry = 0;
    while entry < TEMPLATES.len() {
        if same(TEMPLATES[entry], template) {
            return true;
        }
        entry += 1;
    }
    false
}

/// In tests: a warning that goes into a move's outcome is either one of ours, which
/// is listed in [`TEMPLATES`], or verbatim text from elsewhere.
#[cfg(test)]
pub(crate) fn assert_known(message: &Message) {
    if message.template != "{}" {
        assert!(
            is_registered(message.template),
            "list this warning template in src/service/warnings.rs and add its Chinese to src/tui/ui/i18n.rs: {}",
            message.template
        );
    }
    for value in &message.values {
        match value {
            Value::Text(_) | Value::Written(_) | Value::Lasted(_) => {}
            Value::Message(message) => assert_known(message),
            Value::Joined { messages, .. } => messages.iter().for_each(assert_known),
        }
    }
}

const fn same(one: &str, other: &str) -> bool {
    let (one, other) = (one.as_bytes(), other.as_bytes());
    if one.len() != other.len() {
        return false;
    }
    let mut at = 0;
    while at < one.len() {
        if one[at] != other[at] {
            return false;
        }
        at += 1;
    }
    true
}

/// A warning whose template is registered, so that it cannot be added without the
/// Chinese for it.
macro_rules! own_warning {
    ($template:literal $(, $value:expr)* $(,)?) => {{
        const _: () = assert!(
            $crate::service::warnings::is_registered($template),
            "list this warning template in src/service/warnings.rs and add its Chinese to src/tui/ui/i18n.rs"
        );
        let values: Vec<$crate::domain::Value> = vec![$($crate::domain::Value::from($value)),*];
        $crate::domain::Message::parts($template, values)
    }};
}
/// The worktree of `key` was deleted, and Git had it on record, so it was created again at
/// the same place. Whatever was not committed in it is gone with the directory.
pub(crate) fn worktree_recreated(key: &str, path: &Path) -> Message {
    own_warning!(
        "{}: the directory of its worktree {} was deleted; the worktree was created again at the \
         same place, and uncommitted changes that were in it are gone",
        key.to_string(),
        path.display().to_string()
    )
}

pub(crate) fn uncommitted_review(key: &str, path: &Path) -> Message {
    own_warning!(
        "{} worktree has uncommitted changes ({}); commit them before Review so the reviewer diff and finalize merge include them",
        key.to_string(),
        path.display().to_string()
    )
}

/// The branch `base` lacks the `unmerged` work that the item `key` depends on.
pub(crate) fn starts_without(key: &str, base: &str, unmerged: &[UnmergedWork]) -> Message {
    let work = unmerged.iter().map(|work| {
        let (branch, item) = (work.branch.clone(), work.item.clone());
        own_warning!("{} ({})", branch, item)
    });
    own_warning!(
        "{} depends on work that is not in {} as far as Git can tell: {}",
        key.to_string(),
        base.to_string(),
        Value::joined(work.collect(), ", ")
    )
}

pub(crate) fn not_ready(key: &str, problems: &[Message]) -> Message {
    own_warning!(
        "{} is not ready: {}",
        key.to_string(),
        Value::joined(problems.to_vec(), ", ")
    )
}

pub(crate) fn not_ready_bypassed(key: &str, problems: &[Message]) -> Message {
    own_warning!(
        "{} is not ready: {} (Definition of Ready bypassed with --force)",
        key.to_string(),
        Value::joined(problems.to_vec(), ", ")
    )
}

pub(crate) fn dod_bypassed(key: &str) -> Message {
    own_warning!(
        "{}: Definition of Done gate bypassed with --force (recorded)",
        key.to_string()
    )
}

pub(crate) fn dod_skipped_no_checkout(key: &str) -> Message {
    own_warning!(
        "{}: Definition of Done checks skipped; the board has no repository checkout",
        key.to_string()
    )
}

pub(crate) fn dod_skipped_merged(key: &str, base: &str) -> Message {
    own_warning!(
        "{}: Definition of Done checks skipped; all commits of its branch are in {} already",
        key.to_string(),
        base.to_string()
    )
}

/// The checkout got another commit while the Definition of Done checks ran, so their results
/// do not count for the commit that would be accepted.
pub(crate) fn dod_checkout_moved(key: &str) -> Message {
    own_warning!(
        "the checkout got another commit while the DoD checks ran, so their results do not \
         count; run `item check {}` again",
        key.to_string()
    )
}

pub(crate) fn dod_no_worktree(key: &str) -> Message {
    own_warning!(
        "{} has no worktree on this machine, so there is nothing to check or to report here",
        key.to_string()
    )
}

pub(crate) fn dod_not_met(key: &str, failures: &[Message]) -> Message {
    own_warning!(
        "{} does not meet the Definition of Done:\n  - {}",
        key.to_string(),
        Value::joined(failures.to_vec(), "\n  - ")
    )
}

pub(crate) fn reviewer_failure(text: &str, note: Option<&str>) -> Message {
    match note {
        Some(note) => own_warning!("{} (reviewer: {})", text.to_string(), note.to_string()),
        None => own_warning!("{} (reviewer marked it unmet)", text.to_string()),
    }
}

pub(crate) fn dod_check_failure(result: &DodCheckResult) -> Message {
    let detail: Vec<&str> = result
        .output
        .lines()
        .rev()
        .filter(|line| !line.trim().is_empty())
        .take(3)
        .collect();
    let detail = if detail.is_empty() {
        String::new()
    } else {
        let lines: Vec<&str> = detail.into_iter().rev().collect();
        format!(": {}", lines.join(" | "))
    };
    let (text, command) = (result.text.clone(), result.command.clone());
    match result.exit_code {
        Some(code) => own_warning!(
            "{} (`{}` exit {}){}",
            text,
            command,
            code.to_string(),
            detail
        ),
        None => own_warning!("{} (`{}` did not finish){}", text, command, detail),
    }
}

pub(crate) fn auto_review_did_not_start(key: &str, error: &str) -> Message {
    own_warning!(
        "{}: Automatic Review did not start: {}",
        key.to_string(),
        error.to_string()
    )
}

pub(crate) fn auto_review_failed(error: &str) -> Message {
    own_warning!("Automatic Review: {}", error.to_string())
}

pub(crate) fn auto_review_step_failed(key: &str, error: &str) -> Message {
    own_warning!(
        "{}: Automatic Review: {}",
        key.to_string(),
        error.to_string()
    )
}

pub(crate) fn notifications_failed(error: &str) -> Message {
    own_warning!("notifications: {}", error.to_string())
}

pub(crate) fn notification_failed(error: &str) -> Message {
    own_warning!("notification: {}", error.to_string())
}

pub(crate) fn merge_queue_failed(error: &str) -> Message {
    own_warning!("Merge Queue: {}", error.to_string())
}

pub(crate) fn start_queue_failed(error: &str) -> Message {
    own_warning!("Start Queue: {}", error.to_string())
}

pub(crate) fn handed_back_blocked(key: &str, machine: Option<&str>) -> Message {
    match machine {
        Some(machine) => own_warning!(
            "{} is Blocked: its agent on {} is Waiting for Approval",
            key.to_string(),
            machine.to_string()
        ),
        None => own_warning!(
            "{} is Blocked: its agent is Waiting for Approval",
            key.to_string()
        ),
    }
}

pub(crate) fn handed_back_exited(key: &str, machine: Option<&str>) -> Message {
    match machine {
        Some(machine) => own_warning!(
            "{} is in Review again: its agent on {} has exited",
            key.to_string(),
            machine.to_string()
        ),
        None => own_warning!(
            "{} is in Review again: its agent has exited",
            key.to_string()
        ),
    }
}

pub(crate) fn hand_back_unknown(waiting: &str, error: &str) -> Message {
    own_warning!(
        "cannot tell whether the agent of {} is working: {}; if it is, run `sync` before it stops, or the board will miss that",
        waiting.to_string(),
        error.to_string()
    )
}

pub(crate) fn wip_limit(
    status: Status,
    machine: Option<&str>,
    count: u32,
    limit: u32,
    includes_dispatched: bool,
) -> Message {
    let [count, limit] = [count, limit].map(|number| number.to_string());
    if let Some(machine) = machine {
        if includes_dispatched {
            return own_warning!(
                "{} has {} item(s) In Progress or on their way; the WIP limit there is {}",
                machine.to_string(),
                count,
                limit
            );
        }
        return own_warning!(
            "In Progress has {} item(s) on {}; the WIP limit there is {}",
            count,
            machine.to_string(),
            limit
        );
    }
    if status == Status::Review {
        own_warning!("Review has {} item(s); the WIP limit is {}", count, limit)
    } else if includes_dispatched {
        own_warning!(
            "In Progress has {} item(s), including those still starting; the WIP limit is {}",
            count,
            limit
        )
    } else {
        own_warning!(
            "In Progress has {} item(s); the WIP limit is {}",
            count,
            limit
        )
    }
}

pub(crate) fn rework_offline(machine: &str) -> Message {
    own_warning!(
        "{} is offline; it gets the reason once it is back",
        machine.to_string()
    )
}

/// Another agent has the name or pane of the linked one, so a new agent gets the reason.
pub(crate) fn linked_agent_replaced(key: &str, other: &str) -> Message {
    own_warning!(
        "the linked agent of {} is gone; {} is another agent, so a new one gets the reason",
        key.to_string(),
        other.to_string()
    )
}

/// The human has changed the `difficulty` of the item, which is assigned to a Machine that only
/// takes easier ones.
pub(crate) fn too_hard_by_now(
    key: &str,
    difficulty: Option<Difficulty>,
    machine: &str,
    limit: Difficulty,
) -> Message {
    let values: Vec<Value> = vec![
        key.to_string().into(),
        Difficulty::rating(difficulty).into(),
        machine.to_string().into(),
        Difficulty::rating(Some(limit)).into(),
        machine.to_string().into(),
        limit.as_str().to_string().into(),
    ];
    Message::parts(TOO_HARD_BY_NOW, values)
}

/// The plan writes points for a reused item, which keeps the points it has on the board and so
/// the points in the plan do not take effect.
pub(crate) fn plan_points_ignored(
    key: &str,
    board_points: Option<u32>,
    plan_points: u32,
) -> Message {
    match board_points {
        Some(points) => Message::new(
            PLAN_POINTS_KEPT,
            [key.to_string(), points.to_string(), plan_points.to_string()],
        ),
        None => Message::new(
            PLAN_POINTS_NONE_KEPT,
            [key.to_string(), plan_points.to_string()],
        ),
    }
}

/// Worktree mode fell back to the default mode, because the board has no Git working tree.
pub(crate) fn worktree_mode_fallback(repo_root: &str, mode: &str) -> Message {
    own_warning!(
        "worktree mode needs a Git repository; {} is not one, so {} mode is used",
        repo_root.to_string(),
        mode.to_string()
    )
}

/// There is other work on the item that the agent does not find in its worktree.
pub(crate) fn other_work_not_begun(key: &str, other: &str) -> Message {
    own_warning!(
        "there is other work on {}, which its agent does not begin with; it is kept at {}",
        key.to_string(),
        other.to_string()
    )
}

/// The files in `.worktreeinclude` that Git does not ignore on the branch were not copied.
pub(crate) fn not_copied(worktree: &str, names: &str) -> Message {
    own_warning!(
        "not copied, because Git does not ignore them in {}: {}",
        worktree.to_string(),
        names.to_string()
    )
}

/// Other work on the item stays on this computer when the item is dispatched.
pub(crate) fn other_work_stays_here(key: &str, other: &str) -> Message {
    own_warning!(
        "there is other work on {}, which stays on this computer; it is kept at {}",
        key.to_string(),
        other.to_string()
    )
}

/// The Hub did not take the Dispatch at once; the background timer tries again.
pub(crate) fn hub_not_have_dispatch(error: &str) -> Message {
    own_warning!(
        "the hub does not have it yet: {}; the background timer tries again every minute",
        error.to_string()
    )
}

/// Nothing on this computer watches for the answer to a Dispatch.
pub(crate) fn no_listener_for_answer() -> Message {
    own_warning!(
        "nothing on this computer listens for the answer, so the item stays Ready until `herdr-scrum watch install` has set that up"
    )
}

/// Nothing on this computer watches the Hub while the Start Queue waits for another Machine.
pub(crate) fn no_listener_to_hub() -> Message {
    own_warning!(
        "nothing on this computer listens to the hub, so what waits for another machine is not started until `herdr-scrum watch install` has set that up"
    )
}

/// A warning about one item, named by its key.
pub(crate) fn with_key(key: &str, warning: Message) -> Message {
    own_warning!("{}: {}", key.to_string(), warning)
}

/// Several warnings one after the other, in order.
pub(crate) fn combine(warnings: Vec<Message>) -> Option<Message> {
    let mut warnings = warnings.into_iter();
    let first = warnings.next()?;
    Some(warnings.fold(first, |first, next| own_warning!("{}; {}", first, next)))
}

/// The uncommitted changes in the worktree had gone to the other Machine, and what has come
/// back takes their place.
pub(crate) fn incoming_worktree_replaced(worktree: &str, kept_at: &str) -> Message {
    own_warning!(
        "the uncommitted changes in {} had gone to the other machine, so what has come back takes their place; they are kept at {}",
        worktree.to_string(),
        kept_at.to_string()
    )
}

/// The branch was at a commit that is not part of the work that has arrived.
pub(crate) fn incoming_branch_left_behind(branch: &str, commit: &str) -> Message {
    own_warning!(
        "{} was at {}, which is not part of the work that has arrived",
        branch.to_string(),
        commit.to_string()
    )
}

/// Cleaning up the tabs of finished rounds failed.
pub(crate) fn round_cleanup_failed(error: &str) -> Message {
    own_warning!("round cleanup: {}", error.to_string())
}

/// Enforcing the timebox failed.
pub(crate) fn timebox_failed(error: &str) -> Message {
    own_warning!("timebox: {}", error.to_string())
}

/// `--criteria-json` was given for an item without acceptance criteria.
pub(crate) fn criteria_json_ignored(key: &str) -> Message {
    own_warning!(
        "--criteria-json ignored: {} has no acceptance criteria",
        key.to_string()
    )
}

/// `--dod-json` was given on a board without a Definition of Done.
pub(crate) fn dod_json_ignored(bytes: usize) -> Message {
    own_warning!(
        "--dod-json ignored: no Definition of Done is configured ({} bytes)",
        bytes.to_string()
    )
}

/// An approval did not report every Definition of Done entry.
pub(crate) fn dod_coverage_missing(missing: &str) -> Message {
    own_warning!(
        "an approval must report every Definition of Done entry with --dod-json; missing: {}",
        missing.to_string()
    )
}

/// An approval reported that a Definition of Done entry is unmet.
pub(crate) fn dod_coverage_unmet(unmet: &str) -> Message {
    own_warning!(
        "the review approves an item whose Definition of Done is unmet: {}",
        unmet.to_string()
    )
}
