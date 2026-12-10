use anyhow::{Context, anyhow};
use serde::Serialize;

use crate::domain::Board;
use crate::herdr::Herdr;
use crate::store::Store;

/// How much of a prompt is kept in the item's event history.
const PREVIEW_CHARS: usize = 200;

#[derive(Debug, Clone, Serialize)]
pub struct PromptOutcome {
    pub key: String,
    pub agent_name: String,
    pub chars: usize,
    pub preview: String,
}

/// Send a follow-up message to the agent already linked to an item.
///
/// The prompt is delivered through Herdr first; the `prompted` event is
/// recorded afterwards. If delivery succeeds but the event cannot be written,
/// the error says so explicitly so callers do not retry a delivered prompt.
pub fn prompt_item(
    store: &mut Store,
    board: &Board,
    key: &str,
    message: &str,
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

    Herdr::new()
        .agent_prompt(&agent, message)
        .with_context(|| format!("send prompt to agent {agent}"))?;

    let preview = preview(message);
    if let Err(error) = store.record_item_event(board.id, key, "prompted", Some(&preview)) {
        return Err(anyhow!(
            "prompt was delivered to {agent}, but recording the event failed: {error}"
        ));
    }

    Ok(PromptOutcome {
        key: item.key,
        agent_name: agent,
        chars: message.chars().count(),
        preview,
    })
}

fn preview(message: &str) -> String {
    let mut preview: String = message.chars().take(PREVIEW_CHARS).collect();
    if message.chars().count() > PREVIEW_CHARS {
        preview.push('…');
    }
    preview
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
}
