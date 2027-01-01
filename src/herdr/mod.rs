//! The client of Herdr, which opens workspaces and panes, and starts agents in them.

pub mod client;
pub mod dto;
mod recorded;

pub use client::{Herdr, HerdrError, WRITE_TIMEOUT, WorktreeParent};
pub use dto::*;
pub use recorded::{Handover, PromptRecord};

/// The Herdr pane this process runs in, if any.
///
/// This is the id the pane had when the process started. If it has moved to
/// another workspace since, Herdr still accepts the id but lists the pane under
/// a new one, see [`Herdr::pane`].
pub fn own_pane_id() -> Option<String> {
    std::env::var("HERDR_PANE_ID").ok()
}

/// Agent kinds accepted by `herdr agent start --kind` (Herdr 0.9.5).
pub const AGENT_KINDS: [&str; 24] = [
    "pi",
    "claude",
    "codex",
    "gemini",
    "cursor",
    "devin",
    "agy",
    "cline",
    "omp",
    "mastracode",
    "opencode",
    "copilot",
    "kimi",
    "kiro",
    "droid",
    "amp",
    "grok",
    "hermes",
    "kilo",
    "qodercli",
    "qwen",
    "letta",
    "maki",
    "muse",
];
