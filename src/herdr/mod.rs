pub mod client;
pub mod dto;

pub use client::{Herdr, HerdrError};
pub use dto::*;

/// The Herdr pane this process runs in, if any.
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
