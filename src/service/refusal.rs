//! Why a guard or a gate does not let an item go on.
//!
//! The CLI and the TUI share the guards, but not the way out: `--force` only exists
//! in the CLI, and only the TUI has keys. A refusal therefore says no more than the
//! reason, and each front end adds what can be done about it there
//! (`commands::refusal` and `tui::ui::explain`).

use crate::config::session_name;
use crate::domain::{Item, Message};
use crate::store::Store;

/// What a guard refused. [`force`](super::MoveOptions::force) would have skipped it,
/// except where nobody could do it anyway.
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

    /// It cannot be reached from here, where its name and pane are somebody else's.
    #[error("the agent of {key} is in the Herdr session {session}")]
    InAnotherSession { key: String, session: String },
}

/// Refuse what has to reach the agent of `item` if that is in another Herdr session.
pub(super) fn guard_this_session(store: &Store, item: &Item) -> anyhow::Result<()> {
    match store.other_session_of_item(item.id)? {
        Some(socket) => Err(Refusal::InAnotherSession {
            key: item.key.clone(),
            session: session_name(&socket),
        }
        .into()),
        None => Ok(()),
    }
}

fn in_tab(tab: Option<&str>) -> String {
    tab.map(|tab| format!(" in tab {tab}")).unwrap_or_default()
}

/// Why nothing of a batch was started: one error for each item that may not start.
/// Some of them are a [`Refusal`].
#[derive(Debug, thiserror::Error)]
#[error("{}", .0.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))]
pub struct NotStartable(pub Vec<anyhow::Error>);
