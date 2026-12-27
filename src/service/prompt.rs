use anyhow::anyhow;
use serde::Serialize;

use crate::domain::{Board, EventKind};
use crate::herdr::Herdr;
use crate::store::{Store, StoreError};

use super::refusal::guard_this_session;

/// How much of a prompt is kept in the item's event history.
const PREVIEW_CHARS: usize = 200;
/// How much terminal output `--capture` keeps in an `agent_output` event.
pub const AGENT_OUTPUT_CHARS: usize = 2048;

#[derive(Debug, Clone, Serialize)]
pub struct PromptOutcome {
    pub key: String,
    pub agent_name: String,
    pub chars: usize,
    pub preview: String,
    pub captured: Option<String>,
    pub capture_error: Option<String>,
}

/// The agent has the message, but the history of the item does not. Whoever sent
/// it must not send it again.
#[derive(Debug, thiserror::Error)]
#[error("prompt was delivered to {agent}, but recording the event failed: {error}")]
pub struct PromptNotRecorded {
    agent: String,
    error: StoreError,
}

/// Send a follow-up message to the agent already linked to an item.
///
/// The prompt is delivered through Herdr first; the `prompted` event is
/// recorded afterwards. If delivery succeeds but the event cannot be written,
/// the error is a [`PromptNotRecorded`].
///
/// `capture_lines` reads the agent's recent terminal output after delivery and
/// records it as an `agent_output` event. A read failure is reported in
/// `capture_error` and never fails the prompt itself.
pub fn prompt_item(
    store: &mut Store,
    board: &Board,
    key: &str,
    message: &str,
    capture_lines: Option<u32>,
) -> anyhow::Result<PromptOutcome> {
    let message = message.trim();
    if message.is_empty() {
        return Err(anyhow!("prompt message must not be empty"));
    }

    let item = store
        .get_item(board.id, key)?
        .ok_or_else(|| anyhow!("item not found: {key}"))?;
    let agent = item.agent_name.clone().ok_or_else(|| {
        anyhow!(
            "{key} has no linked agent; run `item start {key}` or `item link {key} --agent <name>` first"
        )
    })?;
    guard_this_session(store, &item)?;

    let herdr = Herdr::new();
    herdr
        .agent_prompt(&agent, message)
        .map_err(|error| anyhow!("cannot send the prompt to {agent}: {}", error.reason()))?;

    let preview = preview(message);
    if let Err(error) = store.record_item_event(board.id, key, EventKind::Prompted, Some(&preview))
    {
        return Err(PromptNotRecorded { agent, error }.into());
    }

    let mut captured = None;
    let mut capture_error = None;
    if let Some(lines) = capture_lines {
        match herdr.agent_read(&agent, lines) {
            Ok(output) => {
                let output = truncate_output(&output);
                if !output.is_empty() {
                    match store.record_item_event(
                        board.id,
                        key,
                        EventKind::AgentOutput,
                        Some(&output),
                    ) {
                        Ok(_) => captured = Some(output),
                        Err(error) => {
                            capture_error = Some(format!("record agent output: {error}"));
                        }
                    }
                }
            }
            Err(error) => capture_error = Some(error.to_string()),
        }
    }

    Ok(PromptOutcome {
        key: item.key,
        agent_name: agent,
        chars: message.chars().count(),
        preview,
        captured,
        capture_error,
    })
}

fn preview(message: &str) -> String {
    truncate_chars(message, PREVIEW_CHARS)
}

/// Trim trailing whitespace and cap agent output at [`AGENT_OUTPUT_CHARS`].
pub fn truncate_output(output: &str) -> String {
    truncate_chars(output.trim_end(), AGENT_OUTPUT_CHARS)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut truncated: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
        truncated.push('…');
    }
    truncated
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_prompts_are_kept_verbatim() {
        assert_eq!(preview("check the timeout"), "check the timeout");
    }

    #[test]
    fn long_prompts_are_truncated_with_an_ellipsis() {
        let message = "x".repeat(PREVIEW_CHARS + 10);
        let preview = preview(&message);
        assert_eq!(preview.chars().count(), PREVIEW_CHARS + 1);
        assert!(preview.ends_with('…'));
    }

    #[test]
    fn truncation_counts_characters_not_bytes() {
        let message = "超".repeat(PREVIEW_CHARS + 5);
        let preview = preview(&message);
        assert_eq!(preview.chars().count(), PREVIEW_CHARS + 1);
    }

    #[test]
    fn agent_output_is_trimmed_and_capped() {
        let output = format!("{}\n\n", "y".repeat(AGENT_OUTPUT_CHARS + 10));
        let truncated = truncate_output(&output);
        assert_eq!(truncated.chars().count(), AGENT_OUTPUT_CHARS + 1);
        assert!(truncated.ends_with('…'));
        assert!(!truncated.ends_with('\n'));
    }
}
