//! Errors in the words of the board.

use super::i18n::translate;
use super::status_text::{StatusText, status_text};
use crate::domain::Message;
use crate::service::{NotStartable, Refusal};
use crate::tui::app::{KeyAction, Keymap};

/// An error for the status line. If a guard refused something, it says what can be
/// done about that on the board, which has no way to force it.
pub fn explain(error: &anyhow::Error, keymap: &Keymap) -> String {
    if let Some(NotStartable(problems)) = error.downcast_ref() {
        let lines: Vec<String> = problems
            .iter()
            .map(|problem| explain(problem, keymap))
            .collect();
        return lines.join("\n");
    }
    match error.downcast_ref::<Refusal>() {
        Some(refusal) => refused(refusal, keymap).to_string(),
        None => format!("{error:#}"),
    }
}

/// The status line loses its end first, so what may get long comes last.
fn refused(refusal: &Refusal, keymap: &Keymap) -> StatusText {
    match refusal {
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
    }
}

/// Several messages in the language of the TUI.
pub(super) fn joined(messages: &[Message], separator: &str) -> String {
    let texts: Vec<String> = messages.iter().map(translate).collect();
    texts.join(separator)
}
