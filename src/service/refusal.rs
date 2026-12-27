//! Why a guard or a gate does not let an item go on.
//!
//! The CLI and the TUI share the guards, but not the way out: `--force` only exists
//! in the CLI, and only the TUI has keys. A refusal therefore says no more than the
//! reason, and each front end adds what can be done about it there
//! (`commands::refusal` and `tui::ui::explain`).

use crate::domain::Message;

/// What [`force`](super::MoveOptions::force) would have skipped.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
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

    /// Each merge needs a Finalizer of its own.
    #[error("bulk Done is disabled while [finalize] is enabled")]
    BulkDone,
}

fn in_tab(tab: Option<&str>) -> String {
    tab.map(|tab| format!(" in tab {tab}")).unwrap_or_default()
}

/// Why nothing of a batch was started: one error for each item that may not start.
/// Some of them are a [`Refusal`].
#[derive(Debug, thiserror::Error)]
#[error("{}", .0.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))]
pub struct NotStartable(pub Vec<anyhow::Error>);
