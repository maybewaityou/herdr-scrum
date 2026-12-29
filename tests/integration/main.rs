//! End-to-end tests that drive the `herdr-scrum` binary.
//!
//! Everything here compiles into one test binary; `common` holds the shared
//! fixtures, including a fake `herdr` executable that records its calls.

mod agent_event;
mod all_boards;
mod another_session;
mod auto_accept;
mod auto_review;
mod auto_rework;
mod backup;
mod base_branches;
mod board_pane;
mod cancel_on_the_board;
mod command_path;
mod common;
mod completion;
mod delete_board;
mod dispatch_queue;
mod dispatches;
mod dispatching;
mod docs;
mod doctor;
mod dod;
mod edit_config;
mod ended_session;
mod excluded_machines;
mod facilitator;
mod finalize;
mod focus;
mod follow_ups;
mod hub;
mod import_export;
mod increment;
mod items;
mod joined_boards;
mod live_board;
mod live_connection;
mod machines;
mod merge_queue;
mod messages;
mod mouse;
mod newest_copies;
mod notifications;
mod own_checks;
mod own_worktree;
mod passed_checks;
mod paste;
mod planning;
mod product_goal;
mod prompt;
mod prompt_elsewhere;
mod prompt_on_the_board;
mod received;
mod refusals;
mod repo_boards;
mod reports;
mod reports_from_machines;
mod review;
mod rework;
mod rework_elsewhere;
mod screen;
mod scripts;
mod sessions;
mod shared_boards;
mod sprints;
mod start;
mod start_queue;
mod start_queue_on_the_board;
mod step_time;
mod stopped_finalizer;
mod sync;
mod tables;
mod take_back;
mod theme;
mod told_agents;
mod unmerged;
mod unread_output;
mod unsaved;
mod version;
mod waiting_at_start;
mod watch;

#[path = "../../src/test_dispatch.rs"]
mod test_dispatch;
#[path = "../../src/test_hub.rs"]
mod test_hub;
