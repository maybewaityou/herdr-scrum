//! Warnings that herdr-scrum itself puts into words, for the board to show after a
//! move, a Rework or an acceptance.
//!
//! Each is a [`Message`] template with its values, so that the CLI and `--json` keep
//! the English wording and the TUI translates it. [`TEMPLATES`] lists them all; a new
//! warning must be listed here, and a TUI test checks that each has its Chinese in
//! `src/tui/ui/i18n.rs`.

use std::path::Path;

use crate::domain::{CheckRound, Difficulty, DodCheckResult, Message, Status, Value};

/// Every template that the service puts into a warning of a move or a Rework.
pub(crate) const TEMPLATES: &[&str] = &[
    "{} worktree has uncommitted changes ({}); commit them before Review so the reviewer diff and finalize merge include them",
    "{} is not ready: {}",
    "{} is not ready: {} (Definition of Ready bypassed with --force)",
    "{}: Definition of Done gate bypassed with --force (recorded)",
    "{}: Definition of Done checks skipped; the board has no repository checkout",
    "{} has no worktree on this machine, so there is nothing to check or to report here",
    CheckRound::WORKTREE_GONE,
    CheckRound::WORKTREE_ELSEWHERE,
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
    "{} is offline; it gets the reason once it is back",
    TOO_HARD_BY_NOW,
    "no acceptance criteria",
    "no description",
    "not estimated",
    "{} points is above {}; split it",
    "{} open dependency",
    "{} open dependencies",
];

/// The item, how hard it is, its Machine with the Difficulty Limit of that, and both once more as they
/// are in the settings.
const TOO_HARD_BY_NOW: &str = "{} is {} now, and {} only takes items up to {}: \
     `[machines.{}] max_difficulty = \"{}\"` in config.toml; it cannot be started there unless you \
     change its difficulty or this setting, or assign it to another machine";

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
            Value::Text(_) => {}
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
/// Several warnings as one, separated by `; `.
pub(crate) fn join(messages: impl IntoIterator<Item = Message>) -> Option<Message> {
    let messages: Vec<Message> = messages.into_iter().collect();
    match messages.len() {
        0 => None,
        1 => messages.into_iter().next(),
        _ => Some(Message::parts("{}", vec![Value::joined(messages, "; ")])),
    }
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
