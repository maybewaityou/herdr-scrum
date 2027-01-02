//! What to do on the command line about something that was refused.

use anyhow::anyhow;

use crate::domain::{Status, Waiting};
use crate::service::{GivenUp, NotStartable, Refusal, Unsaved};
use crate::store::StoreError;

/// What a waiting agent's note says on the command line, where there are no keys: the
/// commands that answer it and that start it again.
pub fn waiting_commands_in(text: &str, key: &str) -> String {
    Waiting::commands_in(text, key)
}

/// Turn a waiting agent's error into the commands of the command line, where there are no
/// keys. Other errors stay as they are.
pub fn waiting_command(error: anyhow::Error, key: &str) -> anyhow::Error {
    if let Some(waiting) = error.downcast_ref::<Waiting>() {
        return anyhow::Error::msg(waiting.command_text(key));
    }
    if let Some(GivenUp(why)) = error.downcast_ref() {
        let text = why.to_string();
        let said = Waiting::commands_in(&text, key);
        if said != text {
            return anyhow::Error::msg(said);
        }
    }
    error
}

/// [`with_advice`] for `item start`, which can also wait for the dependencies.
pub fn with_start_advice(error: anyhow::Error) -> anyhow::Error {
    let problems = match error.downcast_ref() {
        Some(NotStartable(problems)) => problems,
        None => std::slice::from_ref(&error),
    };
    let waits = |problem: &anyhow::Error| {
        matches!(
            problem.downcast_ref(),
            Some(Refusal::OpenDependencies { .. })
        )
    };
    let can_wait = problems.iter().any(waits);
    let error = with_advice(error);
    if can_wait {
        anyhow!(
            "{error:#}\n`item start --queue` starts an item with open dependencies by itself \
             once they are Done"
        )
    } else {
        error
    }
}

/// Add the way out to a [`Refusal`] that does not say it itself, to an item that somebody
/// is reviewing or merging, to a board with such items or that is shared or joined, to a
/// repository where none can be joined, or to an item that is [`Unsaved`].
/// Other errors stay as they are.
pub fn with_advice(error: anyhow::Error) -> anyhow::Error {
    match explained(&error) {
        Some(text) => anyhow::Error::msg(text),
        None => error,
    }
}

fn explained(error: &anyhow::Error) -> Option<String> {
    if let Some(NotStartable(problems)) = error.downcast_ref() {
        let lines = problems
            .iter()
            .map(|problem| explained(problem).unwrap_or_else(|| problem.to_string()));
        return Some(lines.collect::<Vec<_>>().join("\n"));
    }
    if let Some(unsaved @ Unsaved { what: key, .. }) = error.downcast_ref() {
        return Some(format!("{unsaved}\n`item edit {key}` goes on from there"));
    }
    match error.downcast_ref() {
        Some(busy @ StoreError::UnderReview { key, .. }) => {
            return Some(format!(
                "{busy}; wait for the verdict, or run `item review cancel {key}` first"
            ));
        }
        Some(busy @ StoreError::BeingMerged { key, .. }) => {
            return Some(format!(
                "{busy}; wait for the result, or run `item finalize cancel {key}` first"
            ));
        }
        Some(queued @ StoreError::WaitsToBeMerged { key, .. }) => {
            return Some(format!(
                "{queued}; `item finalize cancel {key}` takes it out of the merge queue"
            ));
        }
        Some(queued @ StoreError::WaitsToBeStarted { key, .. }) => {
            return Some(format!(
                "{queued}; `item unqueue {key}` takes it out of the queue"
            ));
        }
        Some(starting @ StoreError::BeingStarted(key)) => {
            return Some(format!("{starting}; `item unqueue {key}` cancels that"));
        }
        Some(linked @ StoreError::WorkedOnHere { key, .. }) => {
            return Some(format!("{linked}; unlink it first (`item unlink {key}`)"));
        }
        Some(elsewhere @ StoreError::Dispatched { key, .. }) => {
            return Some(format!(
                "{elsewhere}; take it back first (`item take-back {key}`)"
            ));
        }
        Some(not_shared @ StoreError::BoardNotShared(_)) => {
            return Some(format!("{not_shared}; run `boards share` first"));
        }
        Some(unknown @ StoreError::MachineNotRegistered { name, .. }) => {
            return Some(format!(
                "{unknown}\n`hub invite {name}` on the first machine adds it"
            ));
        }
        Some(in_use @ StoreError::BoardInUse { .. }) => {
            return Some(format!(
                "{in_use}\nwait until that is over, or end it first: close the editor, or use \
                 `item unlink`, `item review cancel`, `item finalize cancel` or `item unqueue`"
            ));
        }
        Some(shared @ StoreError::BoardShared(slug)) => {
            return Some(format!("{shared}; run `boards unshare {slug}` first"));
        }
        Some(joined @ StoreError::BoardJoined(slug)) => {
            return Some(format!("{joined}; run `boards leave {slug}` first"));
        }
        Some(elsewhere @ StoreError::JoinedElsewhere { .. }) => {
            return Some(format!("{elsewhere}; run `boards leave` there first"));
        }
        Some(busy @ StoreError::BoardHasItems { board, .. }) => {
            return Some(format!(
                "{busy}, and a shared board can only be joined where there are none. Make room \
                 with one of these:\n  \
                 `boards archive {board}` keeps the board, but hides it\n  \
                 `boards delete {board}` deletes it, after a last backup\n  \
                 `item transfer KEY --to-board BOARD` moves an item to another board"
            ));
        }
        _ => {}
    }
    let refusal: &Refusal = error.downcast_ref()?;
    let advice = match refusal {
        Refusal::OpenDependencies { .. } => "; finish those first or pass --force".to_string(),
        Refusal::NotReady { key, .. } => {
            format!("\nrefine it first (for example `item refine {key}`), or pass --force")
        }
        Refusal::DodUnmet { .. } => {
            "\nfix the failing entries, or pass --force to accept anyway (recorded)".to_string()
        }
        Refusal::ChecksRunning { .. } => "; wait for them or stop them there, \
             or pass --force to accept without them (recorded)"
            .to_string(),
        Refusal::NothingToMergeFrom { key, .. }
        | Refusal::CheckedOutByOthers { key, .. }
        | Refusal::NotStartedByBoard { key, .. }
        | Refusal::RepositoryAway { key, .. } => {
            format!(", or leave its work unmerged with `item move {key} done --force`")
        }
        Refusal::ChecksQueued { .. } => "; wait for them, \
             or pass --force to accept without them (recorded)"
            .to_string(),
        Refusal::BulkDone => "; move Review items one at a time, \
             or pass --force to skip the merge/cleanup gate"
            .to_string(),
        Refusal::InAnotherSession { .. } => "; run this command there".to_string(),
        Refusal::SessionEnded { key, status, .. } => match status {
            Status::Review => {
                format!("\n`item rework {key} \"...\"` sends the message to a new agent here")
            }
            Status::Ready => format!("\n`item start {key}` starts a new one here"),
            Status::Backlog | Status::InProgress => {
                format!("\n`item move {key} ready` and `item start {key}` start a new one here")
            }
            Status::Blocked => format!(
                "\n`item unblock {key}`, `item move {key} ready` and `item start {key}` \
                 start a new one here"
            ),
            Status::Done | Status::Cancelled => {
                format!("\n`item link {key} --agent <name>` links it to one here")
            }
        },
        Refusal::AssignedToMachine { key, .. } => {
            format!("; `item edit {key} --clear-machine` cancels the assignment")
        }
        Refusal::NeedsReport { key } => {
            format!("; use `item move {key} review --summary \"...\"`")
        }
        Refusal::AssignedButNotShared { key, .. } => format!(
            "; `boards share` shares it, and `item edit {key} --clear-machine` cancels the \
             assignment"
        ),
        Refusal::StartExcluded { .. } => {
            "; `item start --on NAME` starts it on another machine".to_string()
        }
        Refusal::MachineAway { machine, .. } => {
            format!("; `hub back {machine}` says that it is back")
        }
        Refusal::StartAway { machine, .. } => format!(
            "; `item start --on NAME` starts it on another machine, and `hub back {machine}` says \
             that this one is back"
        ),
        Refusal::NoMachineToChoose { .. } => {
            "\nrun `boards join` on another machine, in its clone of the repository, or start the \
             item on one with `item start --on NAME`"
                .to_string()
        }
        Refusal::MachineOffline { .. } => {
            "; `item start --queue` waits until it is back, and `--on NAME` starts it on another \
             machine"
                .to_string()
        }
        Refusal::MachineNeverConnected { machine, .. } => {
            format!("; `hub invite {machine}` has printed it, and `hub connect CODE` there uses it")
        }
        Refusal::MachineNotJoined { .. } => {
            "; run `boards join` over there, in its clone of the repository".to_string()
        }
        Refusal::AlreadyLinked { key, .. } => {
            format!("; unlink it first (`item unlink {key}`)")
        }
        Refusal::DispatchStarting { key, .. } => {
            format!("; `item show {key}` says when it has")
        }
        Refusal::OnMainMachine { .. }
        | Refusal::WorkedOnHere { .. }
        | Refusal::MachineExcluded { .. }
        | Refusal::TooHard { .. }
        | Refusal::TooHardForAll { .. }
        | Refusal::DispatchEnded { .. }
        | Refusal::CodeElsewhere { .. }
        | Refusal::StartArchived { .. }
        | Refusal::ReviewArchived { .. }
        | Refusal::StartOutsideReady { .. }
        | Refusal::ReviewOutsideReview { .. }
        | Refusal::FinalizeOutsideReview { .. }
        | Refusal::AgentWaiting { .. }
        | Refusal::AgentUnknown { .. }
        | Refusal::AgentNotRunning { .. }
        | Refusal::AgentTakenOver { .. }
        | Refusal::OwnReviewer { .. }
        | Refusal::NoFreeAgentName { .. }
        | Refusal::ReviewCancelled { .. }
        | Refusal::MergeCancelled { .. }
        | Refusal::NotInStartQueue { .. }
        | Refusal::StartCancelled { .. }
        | Refusal::WorktreesBusy { .. }
        | Refusal::BeingPrepared { .. }
        | Refusal::UncommittedChanges { .. }
        | Refusal::NoRepository { .. }
        | Refusal::RepositoryGone { .. }
        | Refusal::NotGit { .. }
        | Refusal::NeedsWorktree { .. }
        | Refusal::WorktreeGone { .. }
        | Refusal::WorktreeElsewhere { .. }
        | Refusal::InCheckoutOfOthers { .. }
        | Refusal::WorktreeLocked { .. }
        | Refusal::NoWorktree { .. }
        | Refusal::NotStartedYet { .. }
        | Refusal::NotWaitedFor { .. }
        | Refusal::NoBaseBranch { .. }
        | Refusal::OwnBaseBranch { .. }
        | Refusal::BaseBranchMissing { .. }
        | Refusal::BaseBranchNotLocal { .. }
        | Refusal::BaseBranchNotLocalToFollow { .. }
        | Refusal::RecordedBaseNotLocalToFollow { .. }
        | Refusal::BaseBranchGone { .. }
        | Refusal::InMainCheckout { .. } => return None,
    };
    Some(format!("{refusal}{advice}"))
}
