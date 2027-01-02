//! What the CLI and the TUI can do, with the same guards and side effects for both.

mod accept_plan;
mod after_checks;
pub mod agent_tests;
mod archive;
mod arrived_reports;
mod assign;
pub mod auto_review;
mod awaited;
pub mod away;
pub mod backup;
pub mod badges;
pub mod base_branches;
pub mod board_pane;
mod boot;
mod bundle;
pub mod cancel;
pub mod change_elsewhere;
pub mod changes;
pub mod check_queue;
pub mod cleanup;
mod command_path;
mod completion;
mod config_file;
mod delete_board;
pub mod diff;
mod dispatch;
pub mod dod;
mod earlier_work;
pub mod edit;
pub mod edit_elsewhere;
pub mod edit_in_form;
mod extra_changes;
pub mod facilitator;
mod file_lock;
pub mod finalize;
mod finish_steps;
pub mod finished_elsewhere;
pub mod flow;
pub mod focus;
pub mod focus_elsewhere;
pub mod focus_requests;
pub mod follow;
mod follow_up;
pub mod git_version;
mod held_branch;
mod held_index;
mod herdr_runs;
pub mod hub;
mod incoming;
pub mod increment;
pub mod joined_boards;
pub mod leaving;
pub mod leftovers;
mod link;
pub mod live_connection;
mod machine_choice;
pub mod machine_look;
pub mod merge_queue;
mod messages;
pub mod moves;
pub mod notify;
mod old_files;
mod overview;
mod plan_dependencies;
pub mod planner;
mod prepare;
pub mod prepare_ahead;
pub mod progress_back;
#[cfg(test)]
mod progress_tests;
pub mod prompt;
pub mod push;
pub mod push_apart;
pub mod queue;
pub mod quota;
pub mod received;
mod received_commits;
pub mod received_rework;
pub mod refine;
mod refusal;
pub mod release;
mod remote;
pub mod removed_checkouts;
mod replaced_texts;
mod repo_board;
mod report_back;
pub mod retro;
mod review_stages;
pub mod rework;
mod rework_elsewhere;
mod running_build;
pub mod saved_progress;
mod scope;
mod sessions;
mod setting_text;
pub mod settings;
pub mod shared_boards;
mod shell;
mod shown_agents;
mod shown_aliases;
mod shown_colors;
mod shown_queue;
pub mod skills;
mod snapshot;
pub mod sprint_events;
pub mod standup;
pub mod start;
pub mod start_queue;
mod steps;
mod steps_back;
pub mod sync;
pub mod take_back;
pub mod tips;
mod unmerged;
pub mod unpushed;
mod unsaved;
pub(crate) mod warnings;
pub mod watch;
mod whole_file;
mod wip_limits;
mod workspaces;
pub mod worktree;

pub use accept_plan::{AcceptedPlan, PlanTarget, accept_plan};
pub use after_checks::sync_after;
pub use archive::{ArchiveAction, ArchiveOutcome, ArchiveResult, archive_items};
pub use arrived_reports::{
    ArrivedReport, TakenIn, arrived_reports, run as take_in_arrived, take_in_by_hand,
};
pub use assign::{
    EditedItem, assign_items, assignable_machines, copy_item, guard_new_item, guard_plan_machines,
    plan_warnings, too_hard_by_now, update_item,
};
pub use backup::{auto_backup, automatic_backups, build_backup, write_backup_to};
pub use badges::{
    refresh_all_badges, refresh_board_badges, refresh_item_badges, refresh_workspace_summary,
};
pub use board_pane::{
    BoardPane, change_board_in_pane, give_up_board_in_pane, leave_board_pane, show_board_pane,
};
pub use cancel::{CancelledReview, Round, cancel_merge, cancel_review, cancel_round, cancel_start};
pub use cleanup::cleanup_finished_rounds;
pub use config_file::{TEMPLATE as CONFIG_TEMPLATE, edit_config_interactive};
pub use delete_board::{Backups, delete_board, guard_unused};
pub use diff::{Changes, Counted, count_changes, is_elsewhere, show_diff};
pub use dispatch::queued::{GivenUp, dispatch_queued, look_around, preview_dispatches};
pub use dispatch::{
    DispatchOptions, DispatchOutcome, dispatch_planned, first_elsewhere, plan_starts,
};
pub use dod::work_commits;
pub use edit::edit_item_interactive;
pub use finalize::{FinalizeOptions, Merge, finish_finalize, shell_quote};
pub use focus::{CopyHere, FocusError, focus_item};
pub use follow_up::file_follow_up;
pub use herdr_runs::recognize;
pub use link::link_item;
pub use machine_choice::{chosen_queue, settling_since};
pub use messages::prompts::{PassedOn, deliver_prompts};
pub use moves::{
    MoveOptions, MoveOutcome, block_item, move_many, move_one, report_completion, request_merge,
    unblock_item,
};
pub use notify::{Undelivered, announce, as_of, your_turns};
pub use overview::{BoardOverview, JoinedOverview, board_overview, joined_overview};
pub use plan_dependencies::resolve_plan_dependencies;
pub use planner::{
    PLAN_REQUEST, SprintPlan, check_plan_reuse, parse_plan, planner_cwd, requirements_dir,
    requirements_doc_path, resolve_plan_points, run_turn, validate_requirements_document,
};
pub use prepare::PreparationStep;
#[cfg(test)]
pub use prompt::prompt_item;
pub use prompt::{
    PromptNotRecorded, PromptOutcome, Prompted, agent_elsewhere, send_prompt, truncate_output,
};
pub use refusal::{NotStartable, Refusal, is_cancelled_start};
pub use release::{LeftOpen, release_items};
pub use repo_board::{
    RepoBoard, chosen_board, create_repo_board, find_repo_board, follow_repo, missing_repo,
    repo_root, unsaved_repo_board,
};
pub use review_stages::{review_progress, review_stages};
pub use rework::{
    Recipient, ReworkOutcome, rework_item, rework_recipient, rework_recipient_there,
    suggested_reason,
};
pub use running_build::RunningBuild;
#[cfg(test)]
pub use running_build::test_support::install as install_plugin;
pub use scope::{
    ScopeChange, ScopeSkip, apply_scope_change, scope_change, scope_change_to_backlog,
};
pub use shown_aliases::{aliases_for_board, aliases_in_copy};
pub use shown_colors::colors_in_copy;
pub use skills::detect_workflow;
pub use standup::{
    StandupItem, StandupReport, attach_sprint_goal, build_standup_report, machines_elsewhere,
    render_standup_markdown,
};
pub use start::{
    ReviewOptions, StartOptions, StartOutcome, StartUpdate, request_review, start_item,
    start_items, unknown_prompt_placeholders,
};
pub use start_queue::{
    QueueFor, QueuedAgent, preview_new_starts, preview_starts, queue_new_starts, queue_starts,
    ready_to_start, start_claimed,
};
pub use steps::report_steps;
pub use sync::{
    AgentChanges, AgentKinds, AgentSync, agent_kinds, agent_statuses, boards_of_agent,
    refresh_changed_badges, sync_agents,
};
pub use tips::Tips;
pub use unsaved::{
    EditedText, KeptText, Texts, Unsaved, UnsavedText, edit_text_interactive, editor_command,
    editor_name, load_form_draft, remove_form_draft, retro_text, run_editor, save_form_draft,
    unsaved_items,
};
pub use wip_limits::{ExceededLimit, exceeded_by_work, exceeded_limits};
pub use worktree::uncommitted_review_warning;
