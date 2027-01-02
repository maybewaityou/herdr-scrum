//! Errors in the words of the board.

use std::collections::BTreeMap;
use std::time::Duration;

use super::i18n::{
    fill, lasted_label, status_label, tr, translate, waiting_message, with_waiting_keys,
};
use super::push::commit_count;
use super::status_text::{StatusText, status_text};
use super::translate_in;
use crate::config::ConfigError;
use crate::domain::machine_color::NoMachineColor;
use crate::domain::{
    AliasProblem, Difficulty, MAX_ALIAS_WIDTH, Message, Status, TransitionError, Waiting,
};
use crate::service::edit_in_form::NoForm;
use crate::service::machine_look::LookRefusal;
use crate::service::push::{NotPushed, PASSWORD};
use crate::service::{GivenUp, NotStartable, Refusal};
use crate::store::StoreError;
use crate::tui::app::{BoardView, KeyAction, Keymap, Lasted};

/// An error for the status line. If the board refused something, this says why in the
/// language of the TUI, and what can be done about it there, where nothing can be forced.
/// What failed, such as a command, stays in its own words.
#[cfg(test)]
pub fn explain(error: &anyhow::Error, keymap: &Keymap) -> String {
    explain_in(&BoardView::default(), error, keymap)
}

/// [`explain_in`] with the aliases of a board, for a worker that has no view at hand.
pub fn explain_elsewhere(
    aliases: &BTreeMap<String, String>,
    error: &anyhow::Error,
    keymap: &Keymap,
) -> String {
    let view = BoardView {
        machine_aliases: aliases.clone(),
        ..BoardView::default()
    };
    explain_in(&view, error, keymap)
}

/// [`explain`] for a board, where the Machines show their aliases.
pub fn explain_in(view: &BoardView, error: &anyhow::Error, keymap: &Keymap) -> String {
    if let Some(NotStartable(problems)) = error.downcast_ref() {
        let lines: Vec<String> = problems
            .iter()
            .map(|problem| explain_in(view, problem, keymap))
            .collect();
        return lines.join("\n");
    }
    if let Some(refusal) = error.downcast_ref::<Refusal>() {
        // Only `AgentUnknown` has one.
        let cause = error.chain().nth(1).map(ToString::to_string);
        return refused(view, refusal, &cause.unwrap_or_default(), keymap).to_string();
    }
    if let Some(waiting) = error.downcast_ref::<Waiting>() {
        let message = waiting_message(keymap, waiting.assignment, &waiting.agent, &waiting.repo);
        return translate_in(view, &message);
    }
    if let Some(GivenUp(why)) = error.downcast_ref() {
        let mut why = why.clone();
        with_waiting_keys(&mut why, keymap);
        return translate_in(view, &why);
    }
    if let Some(why) = error.downcast_ref() {
        return not_pushed(why).to_string();
    }
    if let Some(refusal) = error.downcast_ref::<LookRefusal>() {
        return look_refused(refusal).to_string();
    }
    if let Some(why) = error.downcast_ref::<NoForm>() {
        return no_form(why).to_string();
    }
    if let Some(ConfigError::Parse {
        line: Some(line),
        unknown,
        source,
        ..
    }) = error.downcast_ref()
    {
        let mistake = unknown
            .as_ref()
            .map_or_else(|| StatusText::verbatim(source.message()), StatusText::from);
        return status_text!(
            "nothing was written, because config.toml has a mistake already, in line {}: {}",
            line,
            mistake
        )
        .to_string();
    }
    let by_store = error.downcast_ref::<StoreError>();
    match by_store.and_then(|error| refused_by_store(view, error, keymap)) {
        Some(text) => text.to_string(),
        None => format!("{error:#}"),
    }
}

/// Why there was no push, for the question on the board: it can be asked again there, and shows what
/// Git has written below this.
fn not_pushed(why: &NotPushed) -> StatusText {
    match why {
        NotPushed::NoRemote { branch, command } => status_text!(
            "The settings of Git do not say where {} is pushed to. This sets it:\n  {}",
            branch,
            command
        ),
        NotPushed::NoAnswer {
            branch,
            remote,
            said,
        } => status_text!(
            "{} cannot be asked where {} is. Git says:\n{}\n\n{}",
            remote,
            branch,
            said,
            tr(PASSWORD)
        ),
        NotPushed::NoAnswerInTime {
            remote,
            limit,
            command,
        } => status_text!(
            "{} did not answer within {}. See whether it can be reached, for example with `{}`, \
             then try again.\n\n{}",
            remote,
            time_limit(*limit),
            command,
            tr(PASSWORD)
        ),
        NotPushed::Behind {
            branch,
            remote,
            there,
            commits,
            command,
        } => status_text!(
            "{} on {} has {} that {} lacks, and a push never takes commits away. Merge them first, \
             then try again:\n  {}",
            there,
            remote,
            commit_count(*commits),
            branch,
            command
        ),
        NotPushed::Moving { branch, remote } => status_text!(
            "{} on {} is being changed at the moment; try again.",
            branch,
            remote
        ),
        NotPushed::AnotherPlace { branch, place } => status_text!(
            "The settings of Git do not push {} to {} any more. Try again to see where it goes now.",
            branch,
            place
        ),
        NotPushed::UnderWay { place } => {
            status_text!("Another push of this board to {} is under way.", place)
        }
        NotPushed::Interrupted { place } => status_text!(
            "The push to {} was ended before it was done. Try again to see whether anything has \
             arrived.",
            place
        ),
        NotPushed::Refused {
            branch,
            remote,
            how,
            needs_password,
        } => {
            let advice = match needs_password {
                true => format!("\n\n{}", tr(PASSWORD)),
                false => String::new(),
            };
            status_text!(
                "Nothing has arrived in {} on {}; what Git wrote says why ({}).{}",
                branch,
                remote,
                how,
                advice
            )
        }
        NotPushed::TookTooLong {
            branch,
            remote,
            limit,
        } => status_text!(
            "The push to {} on {} took longer than {} and was ended; the time of a `pre-push` hook \
             counts as well. Try again to see whether anything has arrived.",
            branch,
            remote,
            time_limit(*limit)
        ),
    }
}

/// Why the alias or the colour of a Machine was not set. The Machines have their real names here:
/// this is about what they are called.
fn no_form(why: &NoForm) -> StatusText {
    match why {
        NoForm::Unreadable(key) => status_text!(
            "what you wrote about {} cannot be read here; go on with it in your editor",
            key
        ),
        NoForm::Mistake { key, problems } => status_text!(
            "what you wrote about {} has a mistake; go on with it in your editor: {}",
            key,
            problems
        ),
        NoForm::WrittenElsewhere(key) => status_text!(
            "somebody else has written about {} meanwhile, and that is not saved either; discard \
             this to go on with that",
            key
        ),
    }
}

fn look_refused(refusal: &LookRefusal) -> StatusText {
    match refusal {
        LookRefusal::OnMainMachine { machine, .. } => status_text!(
            "items are assigned to machines, and aliases and colours are set, on the main machine {}",
            machine
        ),
        LookRefusal::Unknown { name, known } => status_text!(
            "there is no machine {}; there are: {}",
            name,
            known.join(", ")
        ),
        LookRefusal::Alias(AliasProblem::Empty) => status_text!("the alias is empty"),
        LookRefusal::Alias(AliasProblem::ControlCharacters) => {
            status_text!("the alias has characters that cannot be shown")
        }
        LookRefusal::Alias(AliasProblem::TooWide(width)) => status_text!(
            "the alias is {} columns wide; there is room for {}",
            width,
            MAX_ALIAS_WIDTH
        ),
        LookRefusal::Alias(AliasProblem::Taken { alias, other }) => {
            status_text!("{} is already the alias of {}", alias, other)
        }
        LookRefusal::Alias(AliasProblem::NameOfAnother(alias)) => {
            status_text!("{} is the name of another machine", alias)
        }
        LookRefusal::Color(NoMachineColor(text)) => status_text!(
            "{} is no colour; a number needs six digits, such as #208090",
            text
        ),
    }
}

fn time_limit(limit: Duration) -> String {
    match limit.as_secs() {
        seconds if seconds > 0 && seconds % 60 == 0 => {
            fill("{} min", &[(seconds / 60).to_string()])
        }
        seconds => fill("{} s", &[seconds.to_string()]),
    }
}

/// Why the store does not let an item be started, reviewed, returned or accepted; `None`
/// for its other errors.
///
/// Those are listed one by one, so that a new error does not compile until somebody has
/// decided whether it needs a translation here.
fn refused_by_store(view: &BoardView, error: &StoreError, keymap: &Keymap) -> Option<StatusText> {
    let text = match error {
        StoreError::UnderReview { key, agent } => status_text!(
            "{} is being reviewed by {}; wait for the verdict, or press {} to cancel the review",
            key,
            agent,
            keymap.label(KeyAction::Review)
        ),
        StoreError::BeingMerged { key, agent } => status_text!(
            "{} is being merged by {}; wait for the result, or press {} to cancel the merge",
            key,
            agent,
            keymap.label(KeyAction::Done)
        ),
        StoreError::WaitsToBeMerged { key, .. } => status_text!(
            "{} is accepted already and waits to be merged; \
             press {} to take it out of the queue",
            key,
            keymap.label(KeyAction::Done)
        ),
        StoreError::WaitsToBeStarted { key, .. } => status_text!(
            "{} is in the start queue already; press {} to take it out of the queue",
            key,
            keymap.label(KeyAction::Start)
        ),
        StoreError::BeingStarted(key) => status_text!(
            "another process is starting the agent of {}; press {} to cancel that",
            key,
            keymap.label(KeyAction::Start)
        ),
        StoreError::WorkedOnHere { key, agent } => status_text!(
            "{} is linked to {} on this computer; unlink it first ({})",
            key,
            agent,
            keymap.label(KeyAction::Unlink)
        ),
        StoreError::Dispatched { key, machine } => status_text!(
            "{} has been dispatched to {}; take it back first (select it and press {})",
            key,
            view.display_name(machine),
            keymap.label(KeyAction::Assign)
        ),
        StoreError::NotDispatched(key) => status_text!("{} is not at another machine", key),
        StoreError::DecidedElsewhere(key) => status_text!(
            "{} came from the main machine of its board, which accepts and merges it",
            key
        ),
        StoreError::MachineNotRegistered { name, registered } => {
            let shown: Vec<&str> = registered.iter().map(|it| view.display_name(it)).collect();
            status_text!(
                "no machine named {} is registered with the hub; there are: {}",
                view.display_name(name),
                shown.join(", ")
            )
        }
        StoreError::ReviewAlreadyPending(key) | StoreError::PendingReviewBlocksFinalize(key) => {
            status_text!(
                "{} is being reviewed already; wait for the verdict, \
                 or press {} to cancel the review",
                key,
                keymap.label(KeyAction::Review)
            )
        }
        StoreError::FinalizeAlreadyPending(key) | StoreError::PendingFinalizeBlocksReview(key) => {
            status_text!(
                "{} is being merged already; wait for the result, \
                 or press {} to cancel the merge",
                key,
                keymap.label(KeyAction::Done)
            )
        }
        StoreError::ReviewSelfAgent(key) => {
            status_text!("{} cannot be reviewed by the agent that implements it", key)
        }
        StoreError::ReworkOutsideReview { key, status } => status_text!(
            "{} is {}; only an item in Review can be returned for Rework",
            key,
            status_label(*status)
        ),
        StoreError::ItemNotReady(status) => status_text!(
            "the item is {} now; only Ready items can be started",
            status_label(*status)
        ),
        StoreError::ItemNotInReview(status) => status_text!(
            "the item is {} now; only Review items can be reviewed or accepted",
            status_label(*status)
        ),
        StoreError::Transition(TransitionError::Invalid { from, to }) => status_text!(
            "the item is {} now and cannot go to {}",
            status_label(*from),
            status_label(*to)
        ),
        StoreError::ItemArchived(key) => restore_first(key, keymap),
        StoreError::ItemNotFound(key) => status_text!("item not found: {}", key),

        // Only Automatic Review comes across these two.
        StoreError::AutoReviewOver(_) | StoreError::OpenDependencies(_) => return None,
        // Only `item check` does.
        StoreError::ItemNotCheckable { .. } | StoreError::CheckedElsewhere { .. } => return None,
        // `Refusal::MergeCancelled` says it.
        StoreError::LeftMergeQueue(_) | StoreError::ReportedMeanwhile(_) => return None,
        // The tab that merges the item looks again.
        StoreError::PreparedOtherwise(_) => return None,
        // `Refusal::StartCancelled` says it.
        StoreError::LeftStartQueue(_) => return None,
        StoreError::BoardNotShared(key) => {
            status_text!("the board of {} is not shared with other machines", key)
        }
        // Only a message does.
        StoreError::DispatchOver(_) => return None,
        // The verdict of a Reviewer or the result of a Finalizer.
        StoreError::ReviewNotFound(_)
        | StoreError::ReviewTokenMismatch(_)
        | StoreError::FinalizeNotFound(_)
        | StoreError::FinalizeTokenMismatch(_) => return None,
        // The database, and boards as a whole.
        StoreError::Sqlite(_)
        | StoreError::Json(_)
        | StoreError::Io(_)
        | StoreError::LiveBoardInDebugBuild(_)
        | StoreError::UpgradeBackupFailed { .. }
        | StoreError::BoardNotFound(_)
        | StoreError::BoardInUse { .. }
        | StoreError::BoardShared(_)
        | StoreError::BoardJoined(_)
        | StoreError::BoardHasItems { .. }
        | StoreError::JoinedElsewhere { .. }
        | StoreError::NewerCopy(_)
        | StoreError::MessageTooLong { .. }
        | StoreError::BoardSlugExists(_)
        | StoreError::InvalidBoardSlug(_)
        | StoreError::BoardArchived(_)
        | StoreError::EmptyBoardName
        | StoreError::ActiveProductGoalExists(_)
        | StoreError::EmptyProductGoal
        | StoreError::NoActiveProductGoal => return None,
        // Backups.
        StoreError::UnsupportedBackupVersion(_)
        | StoreError::DuplicateItemKey(_)
        | StoreError::InvalidItemKey(_)
        | StoreError::UnknownSprintReference { .. }
        | StoreError::UnknownSnapshotSprint(_)
        | StoreError::DuplicateSnapshot { .. }
        | StoreError::UnknownEventItem(_)
        | StoreError::MultipleActiveSprints
        | StoreError::DuplicateSprintId(_)
        | StoreError::UnknownParentReference { .. }
        | StoreError::BackupParentCycle(_)
        | StoreError::UnknownDependencyItem(_)
        | StoreError::UnknownFollowUpItem(_)
        | StoreError::InconsistentFollowUp(_)
        | StoreError::DuplicateDependency(..) => return None,
        // Other changes to an item.
        StoreError::Domain(_)
        | StoreError::ChangedMeanwhile(_)
        | StoreError::FollowUpNotFound(_)
        | StoreError::FollowUpFiled { .. }
        | StoreError::ItemNotBlocked(_)
        | StoreError::AgentWaits { .. }
        | StoreError::StepsOutsideInProgress { .. }
        | StoreError::ItemNotPlannable(_)
        | StoreError::NoItemsToMove
        | StoreError::RankMismatch(..)
        | StoreError::RankAnchorMissing(_)
        | StoreError::ParentSelf(_)
        | StoreError::ParentCycle(..)
        | StoreError::InvalidDueDate(_)
        | StoreError::SameBoardTransfer
        | StoreError::DependencySelf(_)
        | StoreError::DependencyCycle(..)
        | StoreError::DependencyNotFound(..) => return None,
        // Sprints.
        StoreError::CancelReasonRequired
        | StoreError::NoActiveSprint(_)
        | StoreError::ActiveSprintExists(_)
        | StoreError::InvalidSprintDays(_)
        | StoreError::InvalidSprintDates(_)
        | StoreError::SprintNotFound(_)
        | StoreError::SprintClosed(_)
        | StoreError::SprintCancelled(_)
        | StoreError::SprintNotPlanned(..)
        | StoreError::SprintNameExists(_)
        | StoreError::EmptySprintName
        | StoreError::EmptySprintPlan => return None,
    };
    Some(text)
}

/// An archived item does not change until it is restored.
pub fn restore_first(key: &str, keymap: &Keymap) -> StatusText {
    status_text!(
        "{} is archived; restore it first ({})",
        key,
        keymap.restore_keys()
    )
}

/// The status line loses its end first, so what may get long comes last.
fn refused(view: &BoardView, refusal: &Refusal, cause: &str, keymap: &Keymap) -> StatusText {
    match refusal {
        Refusal::OnMainMachine { machine, .. } | Refusal::WorkedOnHere { machine, .. } => {
            status_text!(
                "this board is read-only here; change it on its main machine {}",
                view.display_name(machine)
            )
        }
        Refusal::OpenDependencies { key, blockers } => status_text!(
            "{} is blocked by {}; finish or cancel those first",
            key,
            blockers.join(", ")
        ),
        Refusal::NotReady { key, problems } => status_text!(
            "{} is not ready: {}; fix that first ({} edits the item)",
            key,
            joined(problems, ", "),
            keymap.label(KeyAction::Edit)
        ),
        Refusal::DodUnmet { key, failures } => status_text!(
            "{} does not meet the Definition of Done ({} returns it for Rework): {}",
            key,
            keymap.label(KeyAction::Rework),
            joined(failures, "; ")
        ),
        Refusal::ChecksRunning {
            key,
            tab: Some(tab),
        } => status_text!(
            "the DoD checks of {} are running in tab {}; \
             wait for them or stop them there, then accept it again",
            key,
            tab
        ),
        Refusal::ChecksRunning { key, tab: None } => status_text!(
            "the DoD checks of {} are running; accept it once they are done",
            key
        ),
        Refusal::ChecksQueued { key } => status_text!(
            "the DoD checks of {} are waiting for their turn; accept it once they are done",
            key
        ),
        Refusal::BulkDone => status_text!(
            "bulk Done is disabled while [finalize] is enabled; \
             accept the items one at a time ({})",
            keymap.label(KeyAction::Done)
        ),
        Refusal::InAnotherSession { key, session } => status_text!(
            "the agent of {} is in the Herdr session {}; go on there",
            key,
            session
        ),
        Refusal::SessionEnded {
            key,
            session,
            status,
        } => status_text!(
            "the agent of {} is gone: its Herdr session {} has ended; {}",
            key,
            session,
            another_agent(*status, keymap)
        ),
        Refusal::StartArchived { key } | Refusal::ReviewArchived { key } => {
            restore_first(key, keymap)
        }
        Refusal::StartOutsideReady { key, status } => status_text!(
            "{} is {}; move it to Ready before starting",
            key,
            status_label(*status)
        ),
        Refusal::AssignedToMachine { key, machine } => status_text!(
            "{} is assigned to the machine {}, so it cannot be started here; \
             press {} to cancel the assignment",
            key,
            view.display_name(machine),
            keymap.label(KeyAction::Assign)
        ),
        Refusal::AssignedButNotShared { key, machine } => status_text!(
            "{} is assigned to the machine {}, but its board is not shared; \
             run `herdr-scrum boards share` first, or press {} to cancel the assignment",
            key,
            view.display_name(machine),
            keymap.label(KeyAction::Assign)
        ),
        Refusal::MachineExcluded { machine } => status_text!(
            "{} gets no new items: `[machines.{}] assign = false` in config.toml",
            view.display_name(machine),
            machine
        ),
        Refusal::MachineAway { machine, lasted } => status_text!(
            "{} has been away for {} and gets no new items; press Ctrl-O on it to say that it is \
             back",
            view.display_name(machine),
            lasted_label(Lasted::since_contact(*lasted))
        ),
        Refusal::StartAway {
            key,
            machine,
            lasted,
        } => status_text!(
            "{} cannot be started on {}, which has been away for {}; press {} to choose another \
             machine, or Ctrl-O there to say that it is back",
            key,
            view.display_name(machine),
            lasted_label(Lasted::since_contact(*lasted)),
            keymap.label(KeyAction::Assign)
        ),
        Refusal::StartExcluded { key, machine } => status_text!(
            "{} cannot be started on {}, which gets no new items: \
             `[machines.{}] assign = false` in config.toml; press {} to choose another machine",
            key,
            view.display_name(machine),
            machine,
            keymap.label(KeyAction::Assign)
        ),
        Refusal::TooHard {
            item,
            difficulty,
            machine,
            limit,
        } => status_text!(
            "{} is {}, and {} only takes items up to {}: \
             `[machines.{}] max_difficulty = \"{}\"` in config.toml; \
             change the difficulty of the item or this setting, or choose another machine",
            item,
            translate(&Difficulty::rating(*difficulty)),
            view.display_name(machine),
            tr(limit.as_str()),
            machine,
            limit
        ),
        Refusal::TooHardForAll { key, difficulty } => status_text!(
            "{} cannot be queued: it is {}, and no machine of the board takes such items, see \
             `[machines.NAME] max_difficulty` in config.toml; change the difficulty of the item or \
             such a setting",
            key,
            translate(&Difficulty::rating(*difficulty))
        ),
        Refusal::NoMachineToChoose { key } => status_text!(
            "{} cannot be queued: no machine gets new items that has joined the board, see \
             `[machines.NAME] assign` in config.toml",
            key
        ),
        Refusal::MachineOffline {
            keys,
            machine,
            lasted,
        } => status_text!(
            "{} cannot be started on {}, which has been offline for {}",
            keys.join(", "),
            view.display_name(machine),
            lasted_label(Lasted::since_contact(*lasted))
        ),
        Refusal::MachineNeverConnected { keys, machine } => status_text!(
            "{} cannot be started on {}: nobody has used its connection code yet",
            keys.join(", "),
            view.display_name(machine)
        ),
        Refusal::MachineNotJoined { keys, machine, .. } => status_text!(
            "{} cannot be started on {}, which has not joined this board; \
             run `herdr-scrum boards join` there",
            keys.join(", "),
            view.display_name(machine)
        ),
        Refusal::DispatchStarting { key, machine } => status_text!(
            "{} has been dispatched to {}, where its agent has not started yet",
            key,
            view.display_name(machine)
        ),
        Refusal::DispatchEnded { key, machine } => status_text!(
            "{} is not worked on at {} any more: its dispatch is over",
            key,
            view.display_name(machine)
        ),
        Refusal::CodeElsewhere { key, machine } => status_text!(
            "the code of {} is still on {}; its commits come here with the Completion Report",
            key,
            view.display_name(machine)
        ),
        Refusal::ReviewOutsideReview { key, status } => status_text!(
            "{} is {}; only Review items can be reviewed",
            key,
            status_label(*status)
        ),
        Refusal::FinalizeOutsideReview { key, status } => status_text!(
            "{} is {}; Done can only be accepted from Review",
            key,
            status_label(*status)
        ),
        Refusal::AlreadyLinked { key, agent, pane } => status_text!(
            "{} is already linked to agent {} (pane {}); unlink it first ({})",
            key,
            agent,
            pane,
            keymap.label(KeyAction::Unlink)
        ),
        Refusal::AgentWaiting { key, agent } => status_text!(
            "{} stays in Review: {} is Waiting for Approval; \
             answer it first ({}), then return the item again",
            key,
            agent,
            keymap.label(KeyAction::Focus)
        ),
        Refusal::AgentUnknown { key } => status_text!(
            "{} stays in Review: cannot tell whether its agent is still running: {}",
            key,
            cause
        ),
        Refusal::AgentNotRunning { key, agent } => status_text!(
            "{}'s linked agent {} is not running; nothing was sent",
            key,
            agent
        ),
        Refusal::AgentTakenOver { key, agent, other } => status_text!(
            "{}'s linked agent {} is not running; {} is another agent, so nothing was sent to it",
            key,
            agent,
            other
        ),
        Refusal::OwnReviewer { key, agent } => status_text!(
            "{} cannot be reviewed by its own implementing agent {}",
            key,
            agent
        ),
        Refusal::NoFreeAgentName { base } => status_text!(
            "cannot find a free agent name (tried {}, {}-2..{}-20)",
            base,
            base,
            base
        ),
        Refusal::ReviewCancelled { key } => status_text!(
            "the review of {} was cancelled while its reviewer started",
            key
        ),
        Refusal::MergeCancelled { key } => status_text!(
            "the merge of {} was cancelled while its finalizer started",
            key
        ),
        Refusal::NotInStartQueue { key } => {
            status_text!("{} is not in the start queue any more", key)
        }
        Refusal::StartCancelled { key } => {
            status_text!("the start of {} was cancelled while its agent started", key)
        }
        Refusal::WorktreesBusy { repo } => status_text!(
            "another worktree is still being created; start the item again later: {}",
            repo
        ),
        Refusal::BeingPrepared { worktree } => {
            status_text!("another start is preparing the worktree now: {}", worktree)
        }
        Refusal::UncommittedChanges { key, worktree } => status_text!(
            "the worktree of {} has uncommitted changes; commit or remove them first: {}",
            key,
            worktree
        ),
        Refusal::NoRepository { board } => status_text!(
            "board {} has no repo_root; open it from a repository",
            board
        ),
        Refusal::RepositoryGone { repo } => {
            status_text!("repository path does not exist: {}", repo)
        }
        Refusal::NotGit { repo } => status_text!(
            "worktree mode needs a Git repository; use a Git-backed board, \
             or set workspace_mode = \"shared\" or \"per-item\"; this is not one: {}",
            repo
        ),
        Refusal::NeedsWorktree { key, repo } => status_text!(
            "{} needs a worktree of its own; this is not a Git working tree: {}",
            key,
            repo
        ),
        Refusal::WorktreeGone { key, reopen } => status_text!(
            "{} cannot be checked: its branch has no worktree here; open it again with `{}`",
            key,
            reopen
        ),
        Refusal::WorktreeElsewhere { key, switch } => status_text!(
            "{}: its worktree is on another branch or a detached HEAD; switch back to the item's \
             branch in it with `{}`",
            key,
            switch
        ),
        Refusal::WorktreeLocked {
            key,
            path,
            reason,
            unlock,
        } => match reason {
            Some(reason) => status_text!(
                "{}: its worktree {} is locked ({}), so its registration stays; unlock it with \
                 `{}` if the directory is gone",
                key,
                path,
                reason,
                unlock
            ),
            None => status_text!(
                "{}: its worktree {} is locked, so its registration stays; unlock it with `{}` \
                 if the directory is gone",
                key,
                path,
                unlock
            ),
        },
        Refusal::NothingToMergeFrom {
            key,
            branch,
            base,
            restore,
        } => status_text!(
            "{} is not merged: {} has commits that {} lacks, and no worktree is on that branch to \
             merge them from; bring it back with `{}`, then accept the item again",
            key,
            branch,
            base,
            restore
        ),
        Refusal::CheckedOutByOthers {
            key,
            branch,
            base,
            place,
            restore,
        } => status_text!(
            "{} is not merged: {} has commits that {} lacks, and is checked out in {}, which the \
             board has not created and leaves as it is; get the branch back into the worktree of \
             the item with `{}`, then accept the item again",
            key,
            branch,
            base,
            place,
            restore
        ),
        Refusal::NotStartedByBoard {
            key,
            branch,
            base,
            merge,
        } => status_text!(
            "{} is not merged: {} has commits that {} lacks, but the board has no record of \
             starting the item, so it does not know whose work that is and neither merges nor \
             removes it; merge it yourself with `{}`, then accept the item again",
            key,
            branch,
            base,
            merge
        ),
        Refusal::InCheckoutOfOthers {
            key,
            branch,
            place,
            free,
        } => status_text!(
            "{}: its branch {} is checked out in {}, which the board has not created and does not \
             work in; take the branch out of there with `{}`, then try again",
            key,
            branch,
            place,
            free
        ),
        Refusal::RepositoryAway { key, repo } => status_text!(
            "{} stays in Review: its repository {} is not there, so nobody can tell whether its \
             work is merged; bring that directory back, for example by mounting its disk, then \
             accept the item again",
            key,
            repo
        ),
        Refusal::NoWorktree { key } => status_text!(
            "{} has no worktree on this machine, so there is nothing to check or to report here",
            key
        ),
        Refusal::NeedsReport { key } => status_text!(
            "{} came from the main machine of its board, which needs a Completion Report",
            key
        ),
        Refusal::NotStartedYet { key } => status_text!(
            "no agent has started to work on {} yet, so there is nothing to report",
            key
        ),
        Refusal::NotWaitedFor { key } => status_text!(
            "the main machine does not wait for {} from here any more; \
             what was committed stays on its branch",
            key
        ),
        Refusal::NoBaseBranch { repo } => status_text!(
            "no base branch: the main checkout is not on a branch; \
             set [worktree] base_branch: {}",
            repo
        ),
        Refusal::BaseBranchMissing { base, repo } => status_text!(
            "base branch {} does not exist or has no commit yet; create it, \
             or set [worktree] base_branch to another local branch: {}",
            base,
            repo
        ),
        Refusal::BaseBranchNotLocal { base, repo } => status_text!(
            "base branch {} is not a local branch (it may be a remote-tracking branch or a tag), \
             so nothing can be merged into it; set [worktree] base_branch to the local branch to \
             merge into: {}",
            base,
            repo
        ),
        Refusal::BaseBranchNotLocalToFollow { base, repo } => status_text!(
            "base branch {} is not a local branch (it may be a remote-tracking branch or a tag), \
             so another machine cannot follow it; set [worktree] base_branch to the local branch \
             to follow: {}",
            base,
            repo
        ),
        Refusal::RecordedBaseNotLocalToFollow {
            key,
            base,
            branch,
            repo,
            keep,
        } => status_text!(
            "{} was started from {} and still records it as its base branch while its branch {} \
             exists, so [worktree] base_branch does not apply to it; {} is not a local branch in \
             {} (it may be a remote-tracking branch or a tag), so another machine cannot follow \
             it; set [worktree] base_branch to the local branch to follow, and to keep the work \
             on {}, run `{}`, which continues from that local branch",
            key,
            base,
            branch,
            base,
            repo,
            branch,
            keep
        ),
        Refusal::OwnBaseBranch { key, branch, repo } => status_text!(
            "the base branch of {} is not known: {} is its own branch, and the main checkout is \
             on that; switch the main checkout to the base branch, or set `[worktree] \
             base_branch`: {}",
            key,
            branch,
            repo
        ),
        Refusal::BaseBranchGone { key, base, branch } => status_text!(
            "{} was started from {}, which no longer exists; restore that branch, \
             or remove the item's worktree and its branch {} to start over",
            key,
            base,
            branch
        ),
        Refusal::InMainCheckout {
            key,
            branch,
            checkout,
        } => status_text!(
            "branch {} is checked out in the main checkout; \
             switch it away before starting {}: {}",
            branch,
            key,
            checkout
        ),
    }
}

/// How an item with this status gets another agent, in the Herdr session of the board.
fn another_agent(status: Status, keymap: &Keymap) -> StatusText {
    let key = |action| keymap.label(action);
    match status {
        Status::Review => {
            status_text!("{} returns the item to a new one", key(KeyAction::Rework))
        }
        Status::Ready => status_text!("{} starts a new one", key(KeyAction::Start)),
        Status::Backlog | Status::InProgress => status_text!(
            "move it to Ready ({}), then {} starts a new one",
            key(KeyAction::Move),
            key(KeyAction::Start)
        ),
        Status::Blocked => status_text!(
            "unblock it ({}) and move it to Ready ({}), then {} starts a new one",
            key(KeyAction::Unblock),
            key(KeyAction::Move),
            key(KeyAction::Start)
        ),
        Status::Done | Status::Cancelled => {
            status_text!("{} links it to one here", key(KeyAction::Link))
        }
    }
}

/// Several messages in the language of the TUI.
pub(super) fn joined(messages: &[Message], separator: &str) -> String {
    let texts: Vec<String> = messages.iter().map(translate).collect();
    texts.join(separator)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::SignedDuration;

    use crate::domain::{Assignment, EventKind, event_note};
    use crate::tui::ui::in_chinese;

    /// What the board says about each error, in English and in Chinese.
    #[track_caller]
    fn check(cases: impl IntoIterator<Item = (anyhow::Error, &'static str, &'static str)>) {
        let keymap = Keymap::default();
        for (error, english, chinese) in cases {
            assert_eq!(explain(&error, &keymap), english);
            assert_eq!(in_chinese(|| explain(&error, &keymap)), chinese);
        }
    }

    /// The others are in `tui::app::refusal_tests` and `another_session_tests`.
    #[test]
    fn a_machine_is_shown_by_its_alias_and_its_config_key_stays_real() {
        let mut view = BoardView::default();
        view.machine_aliases
            .insert("mini".to_string(), "M6 主机".to_string());
        let error = anyhow::Error::new(Refusal::MachineExcluded {
            machine: "mini".to_string(),
        });
        let shown = explain_in(&view, &error, &Keymap::default());
        assert_eq!(
            shown,
            "M6 主机 gets no new items: `[machines.mini] assign = false` in config.toml"
        );
        // So does a joined board, with the alias from its copy.
        crate::tui::ui::test_support::show_joined(&mut view, "mac");
        assert_eq!(explain_in(&view, &error, &Keymap::default()), shown);
    }

    #[test]
    fn what_a_guard_refuses() {
        let key = || "S-1".to_string();
        let agent = || "dev".to_string();
        let repo = || "/demo".to_string();
        let base = || "develop".to_string();
        let branch = || "scrum/demo/s-1".to_string();
        let archived = [
            "S-1 is archived; restore it first (Space · A)",
            "S-1 已归档；请先恢复它（Space · A）",
        ];
        let ended = |status| Refusal::SessionEnded {
            key: key(),
            session: "work".to_string(),
            status,
        };
        let cases = [
            (
                ended(Status::Review),
                "the agent of S-1 is gone: its Herdr session work has ended; \
                 w returns the item to a new one",
                "S-1 的 Agent 已经不在：它所在的 Herdr 会话 work 已结束；\
                 按 w 把工作项退回给新的 Agent",
            ),
            (
                ended(Status::Ready),
                "the agent of S-1 is gone: its Herdr session work has ended; s starts a new one",
                "S-1 的 Agent 已经不在：它所在的 Herdr 会话 work 已结束；按 s 启动新的 Agent",
            ),
            (
                ended(Status::Blocked),
                "the agent of S-1 is gone: its Herdr session work has ended; \
                 unblock it (u) and move it to Ready (m), then s starts a new one",
                "S-1 的 Agent 已经不在：它所在的 Herdr 会话 work 已结束；\
                 请先解除阻塞（u）并移到“就绪”（m），再按 s 启动新的 Agent",
            ),
            (
                ended(Status::Done),
                "the agent of S-1 is gone: its Herdr session work has ended; \
                 L links it to one here",
                "S-1 的 Agent 已经不在：它所在的 Herdr 会话 work 已结束；\
                 按 L 关联当前会话里的 Agent",
            ),
            (
                Refusal::ChecksQueued { key: key() },
                "the DoD checks of S-1 are waiting for their turn; \
                 accept it once they are done",
                "S-1 的完成定义校验还在排队；请等它们结束后再接受",
            ),
            (
                Refusal::StartArchived { key: key() },
                archived[0],
                archived[1],
            ),
            (
                Refusal::ReviewArchived { key: key() },
                archived[0],
                archived[1],
            ),
            (
                Refusal::StartOutsideReady {
                    key: key(),
                    status: Status::Backlog,
                },
                "S-1 is Backlog; move it to Ready before starting",
                "S-1 处于“待办”状态；请先把它移到“就绪”，再启动",
            ),
            (
                Refusal::ReviewOutsideReview {
                    key: key(),
                    status: Status::InProgress,
                },
                "S-1 is In Progress; only Review items can be reviewed",
                "S-1 处于“进行中”状态；只有“评审”状态的工作项可以审核",
            ),
            (
                Refusal::FinalizeOutsideReview {
                    key: key(),
                    status: Status::Blocked,
                },
                "S-1 is Blocked; Done can only be accepted from Review",
                "S-1 处于“阻塞”状态；只有“评审”状态的工作项可以接受为“完成”",
            ),
            (
                Refusal::AlreadyLinked {
                    key: key(),
                    agent: agent(),
                    pane: "w1:p1".to_string(),
                },
                "S-1 is already linked to agent dev (pane w1:p1); unlink it first (U)",
                "S-1 已关联 Agent dev（窗格 w1:p1），它还在运行；请先解除关联（按 U）",
            ),
            (
                Refusal::AgentWaiting {
                    key: key(),
                    agent: agent(),
                },
                "S-1 stays in Review: dev is Waiting for Approval; \
                 answer it first (f), then return the item again",
                "S-1 留在“评审”：dev 正在等待你确认；请先回答它（按 f），再重新退回工作项",
            ),
            (
                Refusal::AgentNotRunning {
                    key: key(),
                    agent: agent(),
                },
                "S-1's linked agent dev is not running; nothing was sent",
                "S-1 关联的 Agent dev 没有在运行；什么也没有发出",
            ),
            (
                Refusal::AgentTakenOver {
                    key: key(),
                    agent: agent(),
                    other: agent(),
                },
                "S-1's linked agent dev is not running; dev is another agent, so nothing was sent to it",
                "S-1 关联的 Agent dev 没有在运行；dev 是另一个 Agent，所以没有发给它",
            ),
            (
                Refusal::OwnReviewer {
                    key: key(),
                    agent: agent(),
                },
                "S-1 cannot be reviewed by its own implementing agent dev",
                "S-1 不能由实现它的 Agent dev 审核",
            ),
            (
                Refusal::NoFreeAgentName { base: agent() },
                "cannot find a free agent name (tried dev, dev-2..dev-20)",
                "找不到可用的 Agent 名称（已试过 dev、dev-2 到 dev-20）",
            ),
            (
                Refusal::ReviewCancelled { key: key() },
                "the review of S-1 was cancelled while its reviewer started",
                "S-1 的审核在审核者启动期间被取消",
            ),
            (
                Refusal::MergeCancelled { key: key() },
                "the merge of S-1 was cancelled while its finalizer started",
                "S-1 的合并在收尾 Agent 启动期间被取消",
            ),
            (
                Refusal::NotInStartQueue { key: key() },
                "S-1 is not in the start queue any more",
                "S-1 已经不在启动队列里",
            ),
            (
                Refusal::StartCancelled { key: key() },
                "the start of S-1 was cancelled while its agent started",
                "S-1 的启动在 Agent 启动期间被取消",
            ),
            (
                Refusal::WorktreesBusy { repo: repo() },
                "another worktree is still being created; start the item again later: /demo",
                "另一个 worktree 还在创建；请稍后重新启动这个工作项：/demo",
            ),
            (
                Refusal::BeingPrepared { worktree: repo() },
                "another start is preparing the worktree now: /demo",
                "另一次启动正在准备这个 worktree：/demo",
            ),
            (
                Refusal::UncommittedChanges {
                    key: key(),
                    worktree: repo(),
                },
                "the worktree of S-1 has uncommitted changes; commit or remove them first: /demo",
                "S-1 的 worktree 里有未提交的改动；请先提交或删除：/demo",
            ),
            (
                Refusal::NoRepository {
                    board: "demo".to_string(),
                },
                "board demo has no repo_root; open it from a repository",
                "看板 demo 没有仓库根目录（repo_root）；请在仓库里打开它",
            ),
            (
                Refusal::RepositoryGone { repo: repo() },
                "repository path does not exist: /demo",
                "仓库路径不存在：/demo",
            ),
            (
                Refusal::NotGit { repo: repo() },
                "worktree mode needs a Git repository; use a Git-backed board, or set \
                 workspace_mode = \"shared\" or \"per-item\"; this is not one: /demo",
                "worktree 模式需要 Git 仓库；请改用 Git 仓库的看板，或设置 \
                 workspace_mode = \"shared\" 或 \"per-item\"；这里不是 Git 仓库：/demo",
            ),
            (
                Refusal::NeedsWorktree {
                    key: key(),
                    repo: repo(),
                },
                "S-1 needs a worktree of its own; this is not a Git working tree: /demo",
                "S-1 必须有自己的 worktree；这里不是 Git 仓库：/demo",
            ),
            (
                Refusal::WorktreeGone {
                    key: key(),
                    reopen: "herdr worktree create --cwd '/demo'".to_string(),
                },
                "S-1 cannot be checked: its branch has no worktree here; open it again with \
                 `herdr worktree create --cwd '/demo'`",
                "无法校验 S-1：它的分支在这里没有 worktree；用这条命令开回来：\
                 `herdr worktree create --cwd '/demo'`",
            ),
            (
                Refusal::WorktreeElsewhere {
                    key: key(),
                    switch: "git -C '/demo' switch 'scrum/demo/s-1'".to_string(),
                },
                "S-1: its worktree is on another branch or a detached HEAD; switch back to the \
                 item's branch in it with `git -C '/demo' switch 'scrum/demo/s-1'`",
                "S-1：它的 worktree 在别的分支或没有检出分支的状态；请在它的目录里用这条命令切回\
                 工作项的分支：`git -C '/demo' switch 'scrum/demo/s-1'`",
            ),
            (
                Refusal::WorktreeLocked {
                    key: key(),
                    path: "/demo/.worktrees/s-1".to_string(),
                    reason: Some("on usb".to_string()),
                    unlock: "git -C '/demo' worktree unlock '/demo/.worktrees/s-1'".to_string(),
                },
                "S-1: its worktree /demo/.worktrees/s-1 is locked (on usb), so its registration \
                 stays; unlock it with `git -C '/demo' worktree unlock '/demo/.worktrees/s-1'` \
                 if the directory is gone",
                "S-1 的 worktree /demo/.worktrees/s-1 被锁住了（on usb），所以没有清除它的登记；\
                 如果目录确实已经不在，用这条命令解锁：\
                 `git -C '/demo' worktree unlock '/demo/.worktrees/s-1'`",
            ),
            (
                Refusal::WorktreeLocked {
                    key: key(),
                    path: "/demo/.worktrees/s-1".to_string(),
                    reason: None,
                    unlock: "git -C '/demo' worktree unlock '/demo/.worktrees/s-1'".to_string(),
                },
                "S-1: its worktree /demo/.worktrees/s-1 is locked, so its registration stays; \
                 unlock it with `git -C '/demo' worktree unlock '/demo/.worktrees/s-1'` if the \
                 directory is gone",
                "S-1 的 worktree /demo/.worktrees/s-1 被锁住了，所以没有清除它的登记；\
                 如果目录确实已经不在，用这条命令解锁：\
                 `git -C '/demo' worktree unlock '/demo/.worktrees/s-1'`",
            ),
            (
                Refusal::NothingToMergeFrom {
                    key: key(),
                    branch: branch(),
                    base: base(),
                    restore: "git -C '/demo' switch 'scrum/demo/s-1'".to_string(),
                },
                "S-1 is not merged: scrum/demo/s-1 has commits that develop lacks, and no \
                 worktree is on that branch to merge them from; bring it back with \
                 `git -C '/demo' switch 'scrum/demo/s-1'`, then accept the item again",
                "S-1 还没有合并：scrum/demo/s-1 有 develop 没有的提交，但没有 worktree 在这个分支上，\
                 无法合并；用这条命令恢复它，再重新接受该工作项：\
                 `git -C '/demo' switch 'scrum/demo/s-1'`",
            ),
            (
                Refusal::CheckedOutByOthers {
                    key: key(),
                    branch: branch(),
                    base: base(),
                    place: "/mine".to_string(),
                    restore: "git -C '/mine' switch --detach".to_string(),
                },
                "S-1 is not merged: scrum/demo/s-1 has commits that develop lacks, and is checked \
                 out in /mine, which the board has not created and leaves as it is; get the \
                 branch back into the worktree of the item with \
                 `git -C '/mine' switch --detach`, then accept the item again",
                "S-1 还没有合并：scrum/demo/s-1 有 develop 没有的提交，但它检出在 /mine，\
                 那里不是看板建的 worktree，看板不会动它；用这条命令把分支换回工作项的 worktree，\
                 再重新接受该工作项：`git -C '/mine' switch --detach`",
            ),
            (
                Refusal::NotStartedByBoard {
                    key: key(),
                    branch: branch(),
                    base: base(),
                    merge: "git -C '/demo' merge 'scrum/demo/s-1'".to_string(),
                },
                "S-1 is not merged: scrum/demo/s-1 has commits that develop lacks, but the board \
                 has no record of starting the item, so it does not know whose work that is and \
                 neither merges nor removes it; merge it yourself with \
                 `git -C '/demo' merge 'scrum/demo/s-1'`, then accept the item again",
                "S-1 还没有合并：scrum/demo/s-1 有 develop 没有的提交，但看板没有启动过该工作项的\
                 记录，不知道这是谁的内容，不会合并也不会删除；请用这条命令自行合并，\
                 再重新接受该工作项：`git -C '/demo' merge 'scrum/demo/s-1'`",
            ),
            (
                Refusal::InCheckoutOfOthers {
                    key: key(),
                    branch: branch(),
                    place: "/mine".to_string(),
                    free: "git -C '/mine' switch --detach".to_string(),
                },
                "S-1: its branch scrum/demo/s-1 is checked out in /mine, which the board has not \
                 created and does not work in; take the branch out of there with \
                 `git -C '/mine' switch --detach`, then try again",
                "S-1：它的分支 scrum/demo/s-1 检出在 /mine，那里不是看板建的 worktree，\
                 看板不会在里面工作；用这条命令把分支移出来，再试一次：\
                 `git -C '/mine' switch --detach`",
            ),
            (
                Refusal::OwnBaseBranch {
                    key: key(),
                    branch: branch(),
                    repo: repo(),
                },
                "the base branch of S-1 is not known: scrum/demo/s-1 is its own branch, and the \
                 main checkout is on that; switch the main checkout to the base branch, or set \
                 `[worktree] base_branch`: /demo",
                "不知道 S-1 的基础分支：scrum/demo/s-1 是它自己的分支，而主检出正在这个分支上；\
                 请把主检出切到基础分支，或在 `[worktree]` 里设置 `base_branch`：/demo",
            ),
            (
                Refusal::RepositoryAway {
                    key: key(),
                    repo: repo(),
                },
                "S-1 stays in Review: its repository /demo is not there, so nobody can tell \
                 whether its work is merged; bring that directory back, for example by mounting \
                 its disk, then accept the item again",
                "S-1 留在“评审”：找不到它的仓库目录 /demo，无法确认它的内容是否已经合并；\
                 先让这个目录回来（例如挂载它所在的磁盘），再重新接受该工作项",
            ),
            (
                Refusal::NoWorktree { key: key() },
                "S-1 has no worktree on this machine, so there is nothing to check or to report \
                 here",
                "S-1 在这台机器上没有 worktree，这里没有可以校验或报告的内容",
            ),
            (
                Refusal::NeedsReport { key: key() },
                "S-1 came from the main machine of its board, which needs a Completion Report",
                "S-1 来自看板的主机，主机需要一份完工报告",
            ),
            (
                Refusal::NotStartedYet { key: key() },
                "no agent has started to work on S-1 yet, so there is nothing to report",
                "还没有 Agent 开始做 S-1，没有可以报告的内容",
            ),
            (
                Refusal::NotWaitedFor { key: key() },
                "the main machine does not wait for S-1 from here any more; \
                 what was committed stays on its branch",
                "主机不再等待这台机器上的 S-1；已提交的内容保留在它的分支上",
            ),
            (
                Refusal::NoBaseBranch { repo: repo() },
                "no base branch: the main checkout is not on a branch; \
                 set [worktree] base_branch: /demo",
                "没有基础分支：主检出不在任何分支上；请设置 [worktree] base_branch：/demo",
            ),
            (
                Refusal::BaseBranchMissing {
                    base: base(),
                    repo: repo(),
                },
                "base branch develop does not exist or has no commit yet; create it, \
                 or set [worktree] base_branch to another local branch: /demo",
                "基础分支 develop 不存在或还没有提交；请创建它，\
                 或把 [worktree] base_branch 设为另一个本地分支：/demo",
            ),
            (
                Refusal::BaseBranchNotLocal {
                    base: "origin/main".to_string(),
                    repo: repo(),
                },
                "base branch origin/main is not a local branch (it may be a remote-tracking branch \
                 or a tag), so nothing can be merged into it; set [worktree] base_branch to the \
                 local branch to merge into: /demo",
                "基础分支 origin/main 不是本地分支（它可能是远程跟踪分支或标签），无法把工作合并进去；\
                 请把 [worktree] base_branch 设为要合并进的本地分支：/demo",
            ),
            (
                Refusal::BaseBranchNotLocalToFollow {
                    base: "origin/main".to_string(),
                    repo: repo(),
                },
                "base branch origin/main is not a local branch (it may be a remote-tracking branch \
                 or a tag), so another machine cannot follow it; set [worktree] base_branch to \
                 the local branch to follow: /demo",
                "基础分支 origin/main 不是本地分支（它可能是远程跟踪分支或标签），\
                 另一台机器无法跟随它；请把 [worktree] base_branch 设为要跟随的本地分支：/demo",
            ),
            (
                Refusal::RecordedBaseNotLocalToFollow {
                    key: key(),
                    base: "origin/main".to_string(),
                    branch: branch(),
                    repo: repo(),
                    keep: "herdr-scrum --board demo item edit S-1 --base-branch main".into(),
                },
                "S-1 was started from origin/main and still records it as its base branch while \
                 its branch scrum/demo/s-1 exists, so [worktree] base_branch does not apply to \
                 it; origin/main is not a local branch in /demo (it may be a remote-tracking \
                 branch or a tag), so another machine cannot follow it; set [worktree] \
                 base_branch to the local branch to follow, and to keep the work on \
                 scrum/demo/s-1, run `herdr-scrum --board demo item edit S-1 --base-branch \
                 main`, which continues from that local branch",
                "S-1 启动时使用的基础分支 origin/main 在工作项分支 scrum/demo/s-1 仍然存在时会一直被沿用，\
                 所以 [worktree] base_branch 对它不起作用；origin/main 不是 /demo 中的本地分支\
                 （它可能是远程跟踪分支或标签），另一台机器无法跟随它；\
                 请把 [worktree] base_branch 设为要跟随的本地分支；\
                 若要保留 scrum/demo/s-1 上的进度并从这个本地分支继续，\
                 请运行 `herdr-scrum --board demo item edit S-1 --base-branch main`",
            ),
            (
                Refusal::BaseBranchGone {
                    key: key(),
                    base: base(),
                    branch: branch(),
                },
                "S-1 was started from develop, which no longer exists; restore that branch, \
                 or remove the item's worktree and its branch scrum/demo/s-1 to start over",
                "S-1 启动时的基础分支 develop 已不存在；请恢复该分支，\
                 或删除工作项的 worktree 和分支 scrum/demo/s-1 后重新开始",
            ),
            (
                Refusal::InMainCheckout {
                    key: key(),
                    branch: branch(),
                    checkout: repo(),
                },
                "branch scrum/demo/s-1 is checked out in the main checkout; \
                 switch it away before starting S-1: /demo",
                "分支 scrum/demo/s-1 正在主检出里使用；\
                 请先把主检出切到别的分支，再启动 S-1：/demo",
            ),
        ];
        check(cases.map(|(refusal, english, chinese)| (refusal.into(), english, chinese)));
    }

    #[test]
    fn what_the_store_refuses() {
        let key = || "S-1".to_string();
        let agent = || "dev".to_string();
        let reviewed = [
            "S-1 is being reviewed already; wait for the verdict, or press v to cancel the review",
            "S-1 已经在审核；请等待结论，或按 v 取消审核",
        ];
        let merged = [
            "S-1 is being merged already; wait for the result, or press d to cancel the merge",
            "S-1 已经在合并；请等待结果，或按 d 取消合并",
        ];
        let cases = [
            (
                StoreError::UnderReview {
                    key: key(),
                    agent: agent(),
                },
                "S-1 is being reviewed by dev; wait for the verdict, \
                 or press v to cancel the review",
                "S-1 正由审核者 dev 审核；请等待结论，或按 v 取消审核",
            ),
            (
                StoreError::BeingMerged {
                    key: key(),
                    agent: agent(),
                },
                "S-1 is being merged by dev; wait for the result, or press d to cancel the merge",
                "S-1 正由收尾 Agent dev 合并；请等待结果，或按 d 取消合并",
            ),
            (
                StoreError::ReviewAlreadyPending(key()),
                reviewed[0],
                reviewed[1],
            ),
            (
                StoreError::PendingReviewBlocksFinalize(key()),
                reviewed[0],
                reviewed[1],
            ),
            (
                StoreError::FinalizeAlreadyPending(key()),
                merged[0],
                merged[1],
            ),
            (
                StoreError::PendingFinalizeBlocksReview(key()),
                merged[0],
                merged[1],
            ),
            (
                StoreError::WaitsToBeStarted {
                    key: key(),
                    standing: Message::new("starting its agent", []),
                },
                "S-1 is in the start queue already; press s to take it out of the queue",
                "S-1 已经在启动队列里；按 s 可以取消排队",
            ),
            (
                StoreError::ReviewSelfAgent(key()),
                "S-1 cannot be reviewed by the agent that implements it",
                "S-1 不能由实现它的 Agent 审核",
            ),
            (
                StoreError::ReworkOutsideReview {
                    key: key(),
                    status: Status::Done,
                },
                "S-1 is Done; only an item in Review can be returned for Rework",
                "S-1 处于“完成”状态；只有“评审”状态的工作项可以退回返工",
            ),
            (
                StoreError::ItemNotReady(Status::Cancelled),
                "the item is Cancelled now; only Ready items can be started",
                "工作项现在处于“已取消”状态；只有“就绪”状态的工作项可以启动",
            ),
            (
                StoreError::ItemNotInReview(Status::InProgress),
                "the item is In Progress now; only Review items can be reviewed or accepted",
                "工作项现在处于“进行中”状态；只有“评审”状态的工作项可以审核或接受",
            ),
            (
                StoreError::Transition(TransitionError::Invalid {
                    from: Status::Blocked,
                    to: Status::Done,
                }),
                "the item is Blocked now and cannot go to Done",
                "工作项现在处于“阻塞”状态，不能移到“完成”",
            ),
            (
                StoreError::ItemArchived(key()),
                "S-1 is archived; restore it first (Space · A)",
                "S-1 已归档；请先恢复它（Space · A）",
            ),
            (
                StoreError::ItemNotFound(key()),
                "item not found: S-1",
                "找不到工作项 S-1",
            ),
        ];
        check(cases.map(|(refusal, english, chinese)| (refusal.into(), english, chinese)));
    }

    #[test]
    fn a_machine_that_is_away() {
        let lasted = SignedDuration::from_hours(3);
        let machine = || "mini".to_string();
        let cases = [
            (
                Refusal::MachineAway {
                    machine: machine(),
                    lasted,
                },
                "mini has been away for 3h and gets no new items; press Ctrl-O on it to say that it \
                 is back",
                "mini 已离开 3小时，不给它分配新的工作项；在它上面按 Ctrl-O 表示它回来了",
            ),
            (
                Refusal::StartAway {
                    key: "S-1".to_string(),
                    machine: machine(),
                    lasted,
                },
                "S-1 cannot be started on mini, which has been away for 3h; press M to choose \
                 another machine, or Ctrl-O there to say that it is back",
                "S-1 不能在 mini 上启动：这台机器已离开 3小时；按 M 可以换一台机器，在那里按 Ctrl-O \
                 表示它回来了",
            ),
        ];
        check(cases.map(|(refusal, english, chinese)| (refusal.into(), english, chinese)));
    }

    /// Under a minute, the time away is counted in seconds instead of `0m`.
    #[test]
    fn a_machine_away_for_a_moment_is_not_said_to_have_been_away_for_no_time() {
        let lasted = SignedDuration::from_secs(20);
        let machine = || "mini".to_string();
        let cases = [
            (
                Refusal::MachineAway {
                    machine: machine(),
                    lasted,
                },
                "mini has been away for 20s and gets no new items; press Ctrl-O on it to say that it \
                 is back",
                "mini 已离开 20秒，不给它分配新的工作项；在它上面按 Ctrl-O 表示它回来了",
            ),
            (
                Refusal::StartAway {
                    key: "S-1".to_string(),
                    machine: machine(),
                    lasted,
                },
                "S-1 cannot be started on mini, which has been away for 20s; press M to choose \
                 another machine, or Ctrl-O there to say that it is back",
                "S-1 不能在 mini 上启动：这台机器已离开 20秒；按 M 可以换一台机器，在那里按 Ctrl-O \
                 表示它回来了",
            ),
        ];
        check(cases.map(|(refusal, english, chinese)| (refusal.into(), english, chinese)));
    }

    /// The Hub says why in its own words, which stay as they are.
    #[test]
    fn why_an_item_in_the_start_queue_was_given_up() {
        let left = Message::new(event_note::HAS_LEFT, ["mini".to_string()]);
        let excluded = Message::new(event_note::EXCLUDED, ["mini", "mini"].map(str::to_string));
        let by_hub = Message::verbatim("mini has left the board");
        let cases = [
            (
                excluded,
                "mini gets no new items: `[machines.mini] assign = false` in config.toml",
                "不给 mini 分配新的工作项：配置里写了 `[machines.mini] assign = false`",
            ),
            (left, "mini has left the board", "mini 已退出这块看板"),
            (by_hub, "mini has left the board", "mini has left the board"),
        ];
        check(cases.map(|(why, english, chinese)| (GivenUp(why).into(), english, chinese)));
    }

    #[test]
    fn why_no_machine_takes_an_item_that_was_in_the_start_queue() {
        let (medium, hard) = (Some(Difficulty::Medium), Some(Difficulty::Hard));
        let mini = |limit, difficulty| event_note::takes_none("mini", limit, difficulty);
        let cases = [
            (
                mini(Difficulty::Medium, hard),
                "mini takes no hard items: `[machines.mini] max_difficulty = \"medium\"` in \
                 config.toml",
                "mini 不接受困难的工作项：配置里写了 `[machines.mini] max_difficulty = \"medium\"`",
            ),
            (
                mini(Difficulty::Easy, medium),
                "mini takes no medium items: `[machines.mini] max_difficulty = \"easy\"` in \
                 config.toml",
                "mini 不接受中等难度的工作项：配置里写了 `[machines.mini] max_difficulty = \"easy\"`",
            ),
            (
                mini(Difficulty::Easy, None),
                "mini takes no medium items, which this one is by default: \
                 `[machines.mini] max_difficulty = \"easy\"` in config.toml",
                "mini 不接受中等难度的工作项，这一项没有标明难度，按中等看待：配置里写了 \
                 `[machines.mini] max_difficulty = \"easy\"`",
            ),
            (
                event_note::none_takes(hard),
                "no machine of the board takes hard items, see `[machines.NAME] max_difficulty` \
                 in config.toml",
                "这块看板的机器都不接受困难的工作项，见配置里的 `[machines.NAME] max_difficulty`",
            ),
            (
                event_note::none_takes(medium),
                "no machine of the board takes medium items, see `[machines.NAME] \
                 max_difficulty` in config.toml",
                "这块看板的机器都不接受中等难度的工作项，见配置里的 \
                 `[machines.NAME] max_difficulty`",
            ),
            (
                event_note::none_takes(None),
                "no machine of the board takes medium items, which this one is by default, see \
                 `[machines.NAME] max_difficulty` in config.toml",
                "这块看板的机器都不接受中等难度的工作项，这一项没有标明难度，按中等看待，见配置里的 \
                 `[machines.NAME] max_difficulty`",
            ),
        ];
        for (why, _, _) in &cases {
            let read = EventKind::QueuedStartFailed.read_note(&why.to_string());
            assert_eq!(read.as_ref(), Some(why), "the history says it as well");
        }
        check(cases.map(|(why, english, chinese)| (GivenUp(why).into(), english, chinese)));

        let nowhere = Refusal::TooHardForAll {
            key: "S-1".to_string(),
            difficulty: hard,
        };
        check([(
            nowhere.into(),
            "S-1 cannot be queued: it is hard, and no machine of the board takes such items, see \
             `[machines.NAME] max_difficulty` in config.toml; change the difficulty of the item \
             or such a setting",
            "S-1 不能排队：它的难度是困难，这块看板的机器都不接受这样的工作项，见配置里的 \
             `[machines.NAME] max_difficulty`；可以改工作项的难度或这项设置",
        )]);
    }

    #[test]
    fn a_waiting_agent_names_the_keys_from_the_config() {
        let keys = [
            ("focus", "g"),
            ("start", "h"),
            ("rework", "k"),
            ("review", "x"),
            ("done", "l"),
        ]
        .map(|(name, key)| (name.to_string(), key.to_string()));
        let keymap = Keymap::from_config(&keys.into());
        for (assignment, then) in [
            (Assignment::Start, "h"),
            (Assignment::Rework, "k"),
            (Assignment::Review, "x"),
            (Assignment::Finalize, "l"),
        ] {
            let waiting = Waiting {
                assignment,
                agent: "codex".to_string(),
                repo: "~/demo".to_string(),
            };
            let error = anyhow::Error::new(waiting);
            let english = explain(&error, &keymap);
            assert!(english.contains("(`g` on the board)"), "{english}");
            assert!(english.contains(&format!("(`{then}`)")), "{english}");
            assert!(!english.contains("(`f`"), "{english}");
            let chinese = in_chinese(|| explain(&error, &keymap));
            assert!(chinese.contains("看板上按 `g`"), "{chinese}");
            assert!(chinese.contains(&format!("（`{then}`）")), "{chinese}");
        }
    }

    #[test]
    fn a_waiting_agent_without_a_key_says_that_the_action_has_none() {
        let keys = [("focus", "\t")].map(|(name, key)| (name.to_string(), key.to_string()));
        let keymap = Keymap::from_config(&keys.into());
        let error = anyhow::Error::new(Waiting {
            assignment: Assignment::Review,
            agent: "codex".to_string(),
            repo: "~/demo".to_string(),
        });
        let english = explain(&error, &keymap);
        assert!(english.contains("`focus` (no key)"), "{english}");
        let chinese = in_chinese(|| explain(&error, &keymap));
        assert!(chinese.contains("`focus`（未绑定）"), "{chinese}");
    }

    /// It is asked while it starts, whatever it is started for.
    #[test]
    fn an_agent_that_waits_before_it_gets_its_work() {
        for assignment in Assignment::ALL {
            let waiting = Waiting {
                assignment,
                agent: "codex".to_string(),
                repo: "~/demo".to_string(),
            };
            let english = waiting.to_string();
            let error = anyhow::Error::new(waiting);
            assert_eq!(explain(&error, &Keymap::default()), english);
            let chinese = in_chinese(|| explain(&error, &Keymap::default()));
            assert!(
                chinese.contains("codex 正在 ~/demo 等待你确认"),
                "{chinese}"
            );
        }
    }

    #[test]
    fn what_failed_stays_in_its_own_words() {
        let failed = anyhow::anyhow!("no space left").context("create worktree");
        let failures = [failed, StoreError::EmptyBoardName.into()];
        check(
            failures
                .into_iter()
                .zip([
                    "create worktree: no space left",
                    "board name must not be empty",
                ])
                .map(|(error, text)| (error, text, text)),
        );
    }

    #[test]
    fn the_advice_about_a_password_is_only_there_when_git_could_not_log_in() {
        let refused = |needs_password| -> anyhow::Error {
            NotPushed::Refused {
                branch: "main".to_string(),
                remote: "origin".to_string(),
                how: "git ended with exit status: 1".to_string(),
                needs_password,
            }
            .into()
        };
        let keymap = Keymap::default();
        for (needs_password, expected) in [(false, false), (true, true)] {
            let error = refused(needs_password);
            let english = explain(&error, &keymap);
            assert_eq!(english.contains("If a password is missing"), expected);
            let chinese = in_chinese(|| explain(&error, &keymap));
            assert_eq!(chinese.contains("如果是缺少密码"), expected);
        }
    }
}
