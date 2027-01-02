//! The terms of a board as types, with the rules that need neither the database nor Herdr nor the
//! Hub.

pub mod absence;
pub mod acceptance;
pub mod agent_message;
pub mod agent_sync;
pub mod agent_wait;
pub mod assignment;
pub mod auto_review;
pub mod base_branch;
pub mod board;
pub mod change_request;
pub mod check;
pub mod completion;
pub mod difficulty;
pub mod dispatch;
pub mod dod;
pub mod edit;
pub mod event;
pub mod event_note;
pub mod event_payload;
pub mod extra_changes;
pub mod facilitator;
pub mod failure;
pub mod finalize;
pub mod focus_request;
pub mod follow_up;
pub mod item;
pub mod joined_board;
pub mod keys;
pub mod machine;
pub mod machine_choice;
pub mod machine_color;
pub mod machine_message;
pub mod markdown;
pub mod merge_ahead;
pub mod message;
pub mod product_goal;
pub mod progress;
pub mod prompt;
pub mod quota;
pub mod review;
pub mod rework;
pub mod shared_board;
pub mod sprint;
pub mod start_queue;
pub mod state_machine;
pub mod status;
pub mod steps;
mod test_time;
pub mod turn;
pub mod verdict;

pub use test_time::test_setting;

pub use absence::{AWAY, Absence, Away, AwayPayload};
pub use acceptance::{Acceptance, AcceptancePart, hanging, quoted};
pub use agent_sync::{
    AGENT_CHECKING, AGENT_GONE, AGENT_QUEUED, AGENT_WORKING, AgentStatus, AgentSyncDecision,
    DEFAULT_TEST_LIMIT, ItemChecks, SettlesIn, agent_stop_wait, agent_sync_transition,
    checks_grace, is_waiting, review_settle_grace, waits_for_checks,
};
pub use agent_wait::{AgentRole, AgentWait, WaitsInHistory};
pub use assignment::{Assignment, Waiting};
pub use auto_review::{AutoReview, AutoReviewStep, StopCause, automatic_acceptance};
pub use base_branch::{MachineCommits, NotFollowed, ReceivedBase, SentBase, not_followed};
pub use board::{Board, is_valid_board_slug};
pub use change_request::{
    AskedChange, CHANGE, CHANGED, ChangeAction, ChangeAnswer, ChangeEnd, ChangePayload,
    ChangeProblem, ChangeRequest, Changed, NOT_CHANGED, NextStep, NotChanged, Place, SeenReport,
    Unfit, edited_meanwhile, is_awaited_by_human,
};
pub use check::{CheckRound, CheckState, OpenCheck, short_commit};
pub use completion::{Completion, REPORT, ReportPayload, ReportedCheck};
pub use difficulty::Difficulty;
pub use dod::{
    CheckFailure, DodCheckResult, DodEntryStatus, DodItem, DodStatus, Enforce, parse_dod_verdicts,
};
pub use edit::{EditDetail, EditedField, ItemEdit, Replaced, replaced_since_start};
pub use event::{EventKind, ItemEvent};
pub use event_payload::{
    AgentLinkPayload, AgentSyncPayload, CompletionPayload, EditPayload, EventPayload,
    MachinePayload, PromptNotDeliveredPayload, PromptedPayload, ReviewRequestedPayload,
    ReworkPayload, ScopePayload, WaitPayload,
};
pub use extra_changes::ExtraChanges;
pub use failure::{Failure, FailureKind};
pub use finalize::{ChosenAgent, FinalizeState, ItemFinalize};
pub use focus_request::{
    ANSWER_MAY_TAKE, ASKED_VALID_FOR, AskedFocus, AskedState, FOCUS, FOCUSED, FocusAnswerPayload,
    FocusEnd, FocusPayload, FocusProblem, FocusRequest, NOT_FOCUSED, NotFocused,
};
pub use follow_up::{FollowUp, FollowUpSource, FollowUpState};
pub use item::{BlockedBy, DomainError, Item, ItemKind, NewItem, ShownItem, is_valid_item_key};
pub use joined_board::JoinedBoard;
pub use keys::{KeyAction, Keymap};
pub use machine::{
    AliasProblem, HubLink, HubStop, MAX_ALIAS_WIDTH, Machine, Presence, guard_own_alias,
    machine_alias, machine_display_name, machine_name, valid_aliases,
};
pub use machine_choice::{MachineRule, MachineRules, QueueChoice};
pub use machine_color::{ColorName, MachineColor, valid_machine_colors};
pub use machine_message::{
    Incoming, LARGEST_PAYLOAD, MESSAGE_FORMAT, MessageStatus, NOT_UNDERSTOOD, NewMessage, Outcome,
    Outgoing, Topic,
};
pub use markdown::{excerpt as markdown_excerpt, plain as markdown_plain};
pub use merge_ahead::{AheadState, MergeAhead, PreparedAhead};
pub use message::{Message, Value, Wording};
pub use product_goal::{ProductGoal, ProductGoalState};
pub use progress::{ProgressBar, ReviewProgress, ReviewStages, StageState};
pub use prompt::{NOT_DELIVERED, NotDeliveredPayload, PROMPT, PromptPayload, Undeliverable};
pub use quota::{Quota, QuotaWindow, Shortage};
pub use review::{ItemReview, ReviewState, ReviewVerdict};
pub use rework::{
    CurrentRework, Rework, ReworkBy, ReworkDetail, ReworkKind, automatic_reworks, ordinal,
    reworks_since_acceptance,
};
pub use shared_board::{SharedBoard, copy_interval};
pub use sprint::{
    CfdPoint, GoalOutcome, GoalProgress, MAX_SPRINT_DAYS, ScrumEvent, Sprint, SprintProgress,
    SprintSnapshot, SprintState, is_valid_sprint_length,
};
pub use start_queue::{Destination, QueuedStart, StartState, UnmergedWork};
pub use state_machine::{TransitionError, allowed_transitions, can_transition, ensure_transition};
pub use status::Status;
pub use steps::Steps;
pub use turn::{Automation, TurnEvent};
pub use verdict::{EntryVerdict, complete_verdicts, same_text};
