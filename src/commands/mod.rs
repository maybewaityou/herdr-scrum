//! The subcommands of the command line, a module for each: they have `service` do the work and
//! print what came of it.

pub mod agent_event;
mod agent_test;
pub mod backup;
pub mod badges;
mod base_branches;
pub mod board;
pub mod boards;
pub mod config;
pub mod context;
pub mod doctor;
pub mod export;
pub mod finalize;
pub mod follow_up;
pub mod hub;
pub mod import;
pub mod item;
mod leaving;
mod machine_look;
pub mod plan;
pub mod push;
mod refusal;
pub mod report;
pub mod requirements;
pub mod restore;
pub mod retro;
pub mod review;
pub mod sprint;
pub mod standup;
mod start;
mod start_queue;
pub mod startup;
pub mod sync;
pub mod watch;
