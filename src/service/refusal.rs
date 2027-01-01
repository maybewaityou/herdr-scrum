//! Why a guard or a gate does not let an item go on.
//!
//! The CLI and the TUI share the guards, but not the way out: `--force` only exists
//! in the CLI, and only the TUI has keys. A refusal therefore says no more than the
//! reason and what holds in both, and each front end adds what can be done about it
//! there (`commands::refusal` and `tui::ui::explain`).
//!
//! What was tried and failed is not a refusal: Git, Herdr and the setup command have
//! their own words for that, which nobody translates.

use std::path::Path;

use jiff::SignedDuration;

use crate::config::session_name;
use crate::domain::facilitator::format_lasted;
use crate::domain::{
    CheckRound, Difficulty, Item, ItemFinalize, JoinedBoard, Message, Status, event_note,
};
use crate::herdr::Herdr;
use crate::store::Store;

use super::sessions::has_ended;
use super::worktree::unlock_command;

impl From<JoinedBoard> for Refusal {
    fn from(joined: JoinedBoard) -> Self {
        Self::OnMainMachine {
            board: joined.slug,
            machine: joined.main_machine,
        }
    }
}

/// What a guard refused. [`force`](super::MoveOptions::force) would have skipped it,
/// except where nobody could do it anyway.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// This computer only has a copy of it.
    #[error("board {board} can only be changed on its main machine {machine}")]
    OnMainMachine { board: String, machine: String },

    /// The Main Machine has dispatched the item to this computer, but somebody else than its
    /// agent wants to change it.
    #[error(
        "board {board} can only be changed on its main machine {machine}; here, only the agent of \
         {key} changes that item, from its pane or its worktree"
    )]
    WorkedOnHere {
        key: String,
        board: String,
        machine: String,
    },

    #[error("{key} is blocked by {}", .blockers.join(", "))]
    OpenDependencies { key: String, blockers: Vec<String> },

    /// Rules of the Definition of Ready that the item misses.
    #[error("{key} is not ready: {}", Message::join(.problems, ", "))]
    NotReady { key: String, problems: Vec<Message> },

    /// Entries of the Definition of Done that a check or the Reviewer found unmet.
    #[error("{key} does not meet the Definition of Done:\n  - {}", Message::join(.failures, "\n  - "))]
    DodUnmet { key: String, failures: Vec<Message> },

    #[error("the DoD checks of {key} are running{}", in_tab(.tab.as_deref()))]
    ChecksRunning { key: String, tab: Option<String> },

    #[error("the DoD checks of {key} are waiting for their turn")]
    ChecksQueued { key: String },

    /// Each merge needs a Finalizer of its own.
    #[error("bulk Done is disabled while [finalize] is enabled")]
    BulkDone,

    /// It cannot be reached from here, where its name and pane are somebody else's.
    #[error("the agent of {key} is in the Herdr session {session}")]
    InAnotherSession { key: String, session: String },

    /// What can be done instead depends on the status of the item.
    #[error("the agent of {key} is gone: its Herdr session {session} has ended")]
    SessionEnded {
        key: String,
        session: String,
        status: Status,
    },

    #[error("{key} is archived; restore it first")]
    StartArchived { key: String },

    #[error("{key} is archived; unarchive it before requesting a review")]
    ReviewArchived { key: String },

    #[error("{key} is {}; move it to Ready before starting", .status.label())]
    StartOutsideReady { key: String, status: Status },

    /// The board would show another machine than the one where its agent is.
    #[error("{key} is assigned to the machine {machine}, so it cannot be started here")]
    AssignedToMachine { key: String, machine: String },

    /// That machine would start it if it knew the board.
    #[error(
        "{key} is assigned to the machine {machine}, so it cannot be started here, and its board \
         is not shared with other machines"
    )]
    AssignedButNotShared { key: String, machine: String },

    /// The human wants nothing new there, see [`assign`](super::assign).
    #[error("{}", Self::excluded(.machine))]
    MachineExcluded { machine: String },

    /// The human has sent it away, see [`away`](super::away).
    #[error("{machine} has been away for {} and gets no new items", format_lasted(*.lasted))]
    MachineAway {
        machine: String,
        lasted: SignedDuration,
    },

    /// The item was assigned to it before that.
    #[error(
        "{key} cannot be started on {machine}, which has been away for {}",
        format_lasted(*.lasted)
    )]
    StartAway {
        key: String,
        machine: String,
        lasted: SignedDuration,
    },

    /// The item was assigned to it before that, or it is this computer.
    #[error(
        "{key} cannot be started on {machine}, which gets no new items: \
         `[machines.{machine}] assign = false` in config.toml"
    )]
    StartExcluded { key: String, machine: String },

    /// The Machine only takes easier ones, whether the item is to be assigned to it or to be
    /// started there. One that has yet to be created has a title and no key.
    #[error(
        "{item} is {}, and {machine} only takes items up to {limit}: \
         `[machines.{machine}] max_difficulty = \"{limit}\"` in config.toml; \
         change the difficulty of the item or this setting, or choose another machine",
        Difficulty::rating(*.difficulty)
    )]
    TooHard {
        item: String,
        difficulty: Option<Difficulty>,
        machine: String,
        limit: Difficulty,
    },

    /// The queue is to choose, and all Machines that it could choose only take easier ones.
    #[error(
        "{key} cannot be queued: it is {}, and no machine of the board takes such items, see \
         `[machines.NAME] max_difficulty` in config.toml; change the difficulty of the item or \
         such a setting",
        Difficulty::rating(*.difficulty)
    )]
    TooHardForAll {
        key: String,
        difficulty: Option<Difficulty>,
    },

    /// The queue is to choose, and would wait for as long as the settings are like this.
    #[error(
        "{key} cannot be queued: no machine gets new items that has joined the board, see \
         `[machines.NAME] assign` in config.toml"
    )]
    NoMachineToChoose { key: String },

    /// Whoever dispatches an item wants it done now, and nobody would pick it up.
    #[error(
        "{} cannot be started on {machine}, which has been offline for {}",
        .keys.join(", "),
        format_lasted(*.lasted)
    )]
    MachineOffline {
        keys: Vec<String>,
        machine: String,
        lasted: SignedDuration,
    },

    #[error(
        "{} cannot be started on {machine}: nobody has used its connection code yet",
        .keys.join(", ")
    )]
    MachineNeverConnected { keys: Vec<String>, machine: String },

    #[error(
        "{} cannot be started on {machine}, which has not joined the board {board}",
        .keys.join(", ")
    )]
    MachineNotJoined {
        keys: Vec<String>,
        machine: String,
        board: String,
    },

    /// It is on its way to the Machine, or an agent is being started there.
    #[error("{key} has been dispatched to {machine}, where its agent has not started yet")]
    DispatchStarting { key: String, machine: String },

    #[error("{key} is not worked on at {machine} any more: its dispatch is over")]
    DispatchEnded { key: String, machine: String },

    /// Nothing has come back yet that could be shown here.
    #[error(
        "the code of {key} is still on {machine}; its commits come here with the Completion \
         Report"
    )]
    CodeElsewhere { key: String, machine: String },

    #[error("{key} is {}; move it to Review before requesting a review", .status.label())]
    ReviewOutsideReview { key: String, status: Status },

    #[error("{key} is {}; only Review items can be finalized", .status.label())]
    FinalizeOutsideReview { key: String, status: Status },

    /// Its agent is alive, and a second one would work on the same files.
    #[error("{key} is already linked to agent {agent} / pane {pane}")]
    AlreadyLinked {
        key: String,
        agent: String,
        pane: String,
    },

    /// It cannot take a message, and only a human can answer it.
    #[error(
        "{key} stays in Review: {agent} is Waiting for Approval; \
         answer it first (`herdr agent focus {agent}`), then return the item again"
    )]
    AgentWaiting { key: String, agent: String },

    /// The context of what Herdr said when it was asked.
    #[error("{key} stays in Review: cannot tell whether its agent is still running")]
    AgentUnknown { key: String },

    /// Its agent is not running, or nothing confirms that the one that runs is the same.
    #[error("{key}'s linked agent {agent} is not running; nothing was sent")]
    AgentNotRunning { key: String, agent: String },

    /// Another agent has the name or pane of the linked one, and cannot be taken for it.
    #[error(
        "{key}'s linked agent {agent} is not running; {other} is another agent, so nothing was \
         sent to it"
    )]
    AgentTakenOver {
        key: String,
        agent: String,
        other: String,
    },

    #[error("{key} cannot be reviewed by its own implementing agent {agent}")]
    OwnReviewer { key: String, agent: String },

    #[error("cannot find a free agent name (tried {base}, {base}-2..{base}-20)")]
    NoFreeAgentName { base: String },

    #[error("the review of {key} was cancelled while its reviewer started")]
    ReviewCancelled { key: String },

    #[error("the merge of {key} was cancelled while its finalizer started")]
    MergeCancelled { key: String },

    #[error("{key} is not in the start queue")]
    NotInStartQueue { key: String },

    #[error("the start of {key} was cancelled while its agent started")]
    StartCancelled { key: String },

    /// One worktree of a repository is created at a time.
    #[error("another worktree of {repo} is still being created; start the item again later")]
    WorktreesBusy { repo: String },

    #[error("another start is preparing {worktree} at the moment")]
    BeingPrepared { worktree: String },

    /// The work of another Machine would take their place.
    #[error(
        "the worktree of {key} has uncommitted changes, so it stays as it is; \
         commit or remove them first: {worktree}"
    )]
    UncommittedChanges { key: String, worktree: String },

    #[error("board {board} has no repo_root; open it from a repository")]
    NoRepository { board: String },

    #[error("repository path does not exist: {repo}")]
    RepositoryGone { repo: String },

    #[error(
        "worktree mode needs a Git repository, but {repo} is not a Git working tree; \
         use a Git-backed board, or set workspace_mode = \"shared\" or \"per-item\""
    )]
    NotGit { repo: String },

    /// Whatever the board does without a repository, this item is not worked on in a
    /// checkout that it shares.
    #[error("{key} needs a worktree of its own, but {repo} is not a Git working tree")]
    NeedsWorktree { key: String, repo: String },

    /// Its branch is not checked out, and the main checkout holds something else.
    #[error("{}", Self::worktree_gone(.key, .reopen))]
    WorktreeGone {
        key: String,
        /// The command that brings the worktree back.
        reopen: String,
    },

    /// The directory of its worktree is checked out on another branch or a detached HEAD.
    /// Nothing was changed, and the command switches it back.
    #[error("{}", Self::worktree_elsewhere(.key, .switch))]
    WorktreeElsewhere {
        key: String,
        /// The command that switches the directory back to the item's branch.
        switch: String,
    },

    /// Its worktree is on record, but its directory is gone and Git keeps it locked, so
    /// its registration is not cleared.
    #[error("{}", Self::worktree_locked_message(.key, .path, .reason.as_deref(), .unlock))]
    WorktreeLocked {
        key: String,
        path: String,
        /// The lock reason from Git, if it has one.
        reason: Option<String>,
        /// The command that unlocks it.
        unlock: String,
    },

    /// It has to be merged, and its branch is not checked out anywhere. Without this it would be
    /// Done with its work left behind.
    #[error("{}", Self::nothing_to_merge_from(.key, .branch, .base, .restore))]
    NothingToMergeFrom {
        key: String,
        branch: String,
        /// The Base Branch, which lacks commits of `branch`.
        base: String,
        /// The command that brings the worktree back.
        restore: String,
    },

    /// It has to be merged, but its branch is checked out by somebody else, and not in the worktree
    /// that the board has created. Nothing is merged in there or removed.
    #[error("{}", Self::checked_out_by_others(.key, .branch, .base, .place, .restore))]
    CheckedOutByOthers {
        key: String,
        branch: String,
        /// The Base Branch, which lacks commits of `branch`.
        base: String,
        /// The directory of a human, or the main checkout.
        place: String,
        /// The command that gets the branch from there into the worktree of the board.
        restore: String,
    },

    /// It has to be merged, but nothing says that the board has ever started it, so its branch and
    /// the worktree that has it are the work of a human. Nothing is merged or removed.
    #[error("{}", Self::not_started_by_board(.key, .branch, .base, .merge))]
    NotStartedByBoard {
        key: String,
        branch: String,
        /// The Base Branch, which lacks commits of `branch`.
        base: String,
        /// The command that merges it.
        merge: String,
    },

    /// An agent or its checks would work in the directory of a human, because that has its branch.
    #[error("{}", Self::in_checkout_of_others(.key, .branch, .place, .free))]
    InCheckoutOfOthers {
        key: String,
        branch: String,
        place: String,
        /// The command that takes the branch out of there. The directory keeps its files.
        free: String,
    },

    /// Nobody can tell whether the work on it is merged.
    #[error("{}", Self::repository_away(.key, .repo))]
    RepositoryAway { key: String, repo: String },

    /// The main checkout holds something else than the work on it.
    #[error(
        "{key} has no worktree on this machine, so there is nothing to check or to report here"
    )]
    NoWorktree { key: String },

    /// The Main Machine can only go on with a Completion Report and what comes with it.
    #[error("{key} came from the main machine of its board, which needs a Completion Report")]
    NeedsReport { key: String },

    /// It came from the Main Machine, and its agent has not started yet.
    #[error("no agent has started to work on {key} yet, so there is nothing to report")]
    NotStartedYet { key: String },

    /// It came from the Main Machine, which has ended the Dispatch.
    #[error(
        "the main machine does not wait for {key} from here any more; \
         what was committed stays on its branch"
    )]
    NotWaitedFor { key: String },

    #[error(
        "no base branch: the main checkout of {repo} is not on a branch; \
         set [worktree] base_branch"
    )]
    NoBaseBranch { repo: String },

    #[error(
        "base branch {base} does not exist in {repo} or has no commit yet; \
         create it, or set [worktree] base_branch to another local branch"
    )]
    BaseBranchMissing { base: String, repo: String },

    /// Work can only be merged into a local branch. The Base Branch is a remote-tracking branch
    /// or a tag, or a name that does not exist.
    #[error(
        "base branch {base} is not a local branch in {repo} (it may be a remote-tracking branch \
         or a tag), so nothing can be merged into it; set [worktree] base_branch to the local \
         branch to merge into"
    )]
    BaseBranchNotLocal { base: String, repo: String },

    /// Another Machine follows the Base Branch of an item as a local branch of its own. A
    /// remote-tracking branch or a tag cannot move along with what it merges.
    #[error(
        "base branch {base} is not a local branch in {repo} (it may be a remote-tracking branch \
         or a tag), so another machine cannot follow it; set [worktree] base_branch to the local \
         branch to follow"
    )]
    BaseBranchNotLocalToFollow { base: String, repo: String },

    /// The item still keeps the Base Branch recorded at its first start, which is a
    /// remote-tracking branch or a tag, while its branch exists.
    #[error(
        "{key} was started from {base} and still records it as its base branch while its branch \
         {branch} exists, so [worktree] base_branch does not apply to it; {base} is not a local \
         branch in {repo} (it may be a remote-tracking branch or a tag), so another machine \
         cannot follow it; set [worktree] base_branch to the local branch to follow, and to keep \
         the work on {branch} and continue from {local}, run `{keep}`"
    )]
    RecordedBaseNotLocalToFollow {
        key: String,
        base: String,
        branch: String,
        repo: String,
        local: String,
        /// The command that records the local Base Branch on the item and keeps its work.
        keep: String,
    },

    /// Without one on record or in the settings it is the branch of the main checkout, but that is
    /// the one of the item.
    #[error("{}", Self::own_base_branch(.key, .branch, .repo))]
    OwnBaseBranch {
        key: String,
        branch: String,
        repo: String,
    },

    /// The Base Branch that was recorded when the item was started.
    #[error(
        "{key} was started from {base}, which no longer exists; restore that branch, \
         or remove the item's worktree and its branch {branch} to start over"
    )]
    BaseBranchGone {
        key: String,
        base: String,
        branch: String,
    },

    #[error(
        "branch {branch} is checked out in the main checkout {checkout}; \
         switch it away before starting {key}"
    )]
    InMainCheckout {
        key: String,
        branch: String,
        checkout: String,
    },
}

impl Refusal {
    fn excluded(machine: &str) -> Message {
        let machine = machine.to_string();
        Message::new(event_note::EXCLUDED, [machine.clone(), machine])
    }

    /// The same for the history of an item that has waited in the Start Queue until now. That
    /// says which one it is.
    pub(super) fn note(&self) -> Message {
        match self {
            Self::MachineExcluded { machine } | Self::StartExcluded { machine, .. } => {
                Self::excluded(machine)
            }
            Self::TooHard {
                difficulty,
                machine,
                limit,
                ..
            } => event_note::takes_none(machine, *limit, *difficulty),
            Self::TooHardForAll { difficulty, .. } => event_note::none_takes(*difficulty),
            // Only the refusals of the Start Queue get here, and those above say which one
            // it is. Any other one is an error shown as it is, in its own Display words.
            other => Message::verbatim(other.to_string()),
        }
    }

    /// Automatic Review keeps this as the reason why it has stopped.
    pub(super) fn worktree_gone(key: &str, reopen: &str) -> Message {
        let values = [key.to_string(), reopen.to_string()];
        Message::new(CheckRound::WORKTREE_GONE, values)
    }

    pub(super) fn worktree_elsewhere(key: &str, switch: &str) -> Message {
        let values = [key.to_string(), switch.to_string()];
        Message::new(CheckRound::WORKTREE_ELSEWHERE, values)
    }

    fn nothing_to_merge_from(key: &str, branch: &str, base: &str, restore: &str) -> Message {
        let values = [key, branch, base, restore].map(ToString::to_string);
        Message::new(ItemFinalize::NOTHING_TO_MERGE_FROM, values)
    }

    fn checked_out_by_others(
        key: &str,
        branch: &str,
        base: &str,
        place: &str,
        restore: &str,
    ) -> Message {
        let values = [key, branch, base, place, restore].map(ToString::to_string);
        Message::new(ItemFinalize::CHECKED_OUT_BY_OTHERS, values)
    }

    fn not_started_by_board(key: &str, branch: &str, base: &str, merge: &str) -> Message {
        let values = [key, branch, base, merge].map(ToString::to_string);
        Message::new(ItemFinalize::NOT_STARTED_BY_BOARD, values)
    }

    fn own_base_branch(key: &str, branch: &str, repo: &str) -> Message {
        let values = [key, branch, repo].map(ToString::to_string);
        Message::new(ItemFinalize::OWN_BASE_BRANCH, values)
    }

    /// Automatic Review keeps this as the reason why it has stopped.
    pub(super) fn in_checkout_of_others(
        key: &str,
        branch: &str,
        place: &str,
        free: &str,
    ) -> Message {
        let values = [key, branch, place, free].map(ToString::to_string);
        Message::new(CheckRound::IN_CHECKOUT_OF_OTHERS, values)
    }

    fn repository_away(key: &str, repo: &str) -> Message {
        let values = [key, repo].map(ToString::to_string);
        Message::new(ItemFinalize::REPOSITORY_AWAY, values)
    }

    /// Git keeps the worktree of the item `key` locked at `path`. The `reason` may be empty.
    pub(super) fn locked(repo: &Path, key: &str, path: &Path, reason: String) -> Self {
        Self::WorktreeLocked {
            key: key.to_string(),
            path: path.display().to_string(),
            reason: (!reason.is_empty()).then_some(reason),
            unlock: unlock_command(repo, path),
        }
    }

    fn worktree_locked_message(
        key: &str,
        path: &str,
        reason: Option<&str>,
        unlock: &str,
    ) -> Message {
        match reason {
            Some(reason) => Message::new(
                CheckRound::WORKTREE_LOCKED,
                [
                    key.to_string(),
                    path.to_string(),
                    reason.to_string(),
                    unlock.to_string(),
                ],
            ),
            None => Message::new(
                CheckRound::WORKTREE_LOCKED_NO_REASON,
                [key.to_string(), path.to_string(), unlock.to_string()],
            ),
        }
    }

    /// The same message, for a warning.
    pub(super) fn worktree_locked(
        key: &str,
        path: &str,
        reason: Option<&str>,
        unlock: &str,
    ) -> Message {
        Self::worktree_locked_message(key, path, reason, unlock)
    }
}

/// Whether a merge did not start because the item is not to be merged any more: somebody
/// has seen to it, and has nothing to be told.
pub(super) fn is_cancelled_merge(error: &anyhow::Error) -> bool {
    matches!(error.downcast_ref(), Some(Refusal::MergeCancelled { .. }))
}

/// Whether an agent did not start because a human does not want it any more.
pub fn is_cancelled_start(error: &anyhow::Error) -> bool {
    matches!(error.downcast_ref(), Some(Refusal::StartCancelled { .. }))
}

/// Refuse what has to reach the agent of `item` if that is in another Herdr session, or
/// was in one that has ended.
pub(super) fn guard_this_session(herdr: &Herdr, store: &Store, item: &Item) -> anyhow::Result<()> {
    let Some(socket) = store.other_session_of_item(item.id)? else {
        return Ok(());
    };
    let (key, session) = (item.key.clone(), session_name(&socket));
    if has_ended(herdr, &socket) {
        let status = item.status;
        return Err(Refusal::SessionEnded {
            key,
            session,
            status,
        }
        .into());
    }
    Err(Refusal::InAnotherSession { key, session }.into())
}

fn in_tab(tab: Option<&str>) -> String {
    tab.map(|tab| format!(" in tab {tab}")).unwrap_or_default()
}

/// Why nothing of a batch was started: one error for each item that may not start.
/// Some of them are a [`Refusal`].
#[derive(Debug, thiserror::Error)]
#[error("{}", .0.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))]
pub struct NotStartable(pub Vec<anyhow::Error>);
