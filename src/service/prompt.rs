//! Sending a message to the agent of an item, here or on another Machine.

use anyhow::{Context, anyhow};
use serde::Serialize;

use crate::domain::dispatch::Dispatch;
use crate::domain::{Board, EventKind, Item};
use crate::herdr::Herdr;
use crate::store::{Store, StoreError};

use super::messages::prompts::{PassedOn, pass_on};
use super::refusal::{Refusal, guard_this_session};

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

/// What has become of a message to an agent.
#[derive(Debug)]
pub enum Prompted {
    /// The agent has it.
    Arrived(PromptOutcome),
    /// The agent works on another Machine, which gets it from the Hub.
    PassedOn(PassedOn),
}

/// Send a message to the agent that works on an item, wherever that is: see [`prompt_item`]
/// for this computer. The output of an agent on another Machine cannot be captured.
pub fn send_prompt(
    store: &mut Store,
    board: &Board,
    key: &str,
    message: &str,
    capture_lines: Option<u32>,
) -> anyhow::Result<Prompted> {
    let message = written(message)?;
    let item = find(store, board, key)?;
    if agent_elsewhere(store, &item)?.is_some() {
        return pass_on(store, &item, message).map(Prompted::PassedOn);
    }
    prompt_item(store, board, key, message, capture_lines).map(Prompted::Arrived)
}

/// The Dispatch of an item whose agent works on another Machine. `None` if the item is worked
/// on here, or not at all. Refused if there is no agent there yet, or if the item was there
/// last and that is over.
pub fn agent_elsewhere(store: &Store, item: &Item) -> anyhow::Result<Option<Dispatch>> {
    let key = item.key.clone();
    match store.open_dispatch(item.id)? {
        Some(dispatch) if dispatch.is_starting() => {
            let machine = dispatch.machine;
            Err(Refusal::DispatchStarting { key, machine }.into())
        }
        Some(dispatch) => Ok(Some(dispatch)),
        None => match store.ended_dispatch(item)? {
            Some(machine) => Err(Refusal::DispatchEnded { key, machine }.into()),
            None => Ok(None),
        },
    }
}

fn written(message: &str) -> anyhow::Result<&str> {
    let message = message.trim();
    if message.is_empty() {
        return Err(anyhow!("prompt message must not be empty"));
    }
    Ok(message)
}

fn find(store: &Store, board: &Board, key: &str) -> anyhow::Result<Item> {
    let item = store.get_item(board.id, key)?;
    item.ok_or_else(|| anyhow!("item not found: {key}"))
}

/// The agent linked to an item, if Herdr can give it a message from here.
pub(super) fn agent_of(store: &mut Store, herdr: &Herdr, item: &Item) -> anyhow::Result<String> {
    let key = &item.key;
    let agent = item.agent_name.clone().ok_or_else(|| {
        anyhow!(
            "{key} has no linked agent; run `item start {key}` or `item link {key} --agent <name>` first"
        )
    })?;
    guard_this_session(herdr, store, item)?;
    let look = super::herdr_runs::running_agent(store, herdr, item)
        .with_context(|| format!("cannot tell whether the agent of {key} is still running"))?;
    let Some(live) = look.same else {
        if let Some(other) = look.other {
            let other = other
                .name
                .clone()
                .filter(|name| !name.is_empty())
                .or_else(|| other.pane_id.clone())
                .unwrap_or_default();
            return Err(Refusal::AgentTakenOver {
                key: key.clone(),
                agent,
                other,
            }
            .into());
        }
        return Err(Refusal::AgentNotRunning {
            key: key.clone(),
            agent,
        }
        .into());
    };
    live.name
        .clone()
        .filter(|name| !name.is_empty())
        .or_else(|| live.pane_id.clone())
        .ok_or_else(|| anyhow!("{key}: its agent has neither a name nor a pane"))
}

/// Send a message to the agent already linked to an item, which works on this computer.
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
    let message = written(message)?;
    let item = find(store, board, key)?;
    let herdr = Herdr::new();
    let agent = agent_of(store, &herdr, &item)?;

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

/// How a message begins, for the history.
pub(super) fn preview(message: &str) -> String {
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
