//! What a human tells an agent that works on another Machine. The protocol of the Hub says how
//! the two computers pass it on.

use serde::{Deserialize, Serialize};

use super::Message;

/// The kind of the message with which the Main Machine passes on what the human has written.
pub const PROMPT: &str = "prompt";

/// The kind of the answer if the agent did not get it. If it did, there is no answer.
pub const NOT_DELIVERED: &str = "not_delivered";

/// How many characters of a reason are kept, so that the text after it is still seen.
const LONGEST_REASON: usize = 200;

/// What a [`PROMPT`] message contains.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptPayload {
    /// [`super::MESSAGE_FORMAT`].
    pub format: u64,
    pub key: String,
    pub dispatch: String,
    pub text: String,
}

/// What a [`NOT_DELIVERED`] message contains.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotDeliveredPayload {
    /// [`super::MESSAGE_FORMAT`].
    pub format: u64,
    pub key: String,
    pub dispatch: String,
    /// The id of the [`PROMPT`] message.
    pub message: String,
    /// See [`Undeliverable`].
    pub reason: String,
}

/// Why an agent did not get what the human has written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Undeliverable {
    /// It waits for the answer to a question, and that is what it would take the text for.
    WaitsForApproval,
    Exited,
    /// Its Herdr session has ended, or none runs on that computer.
    NoSession,
    /// Whoever was handing it over was interrupted. The agent may have it, so it must not get
    /// it a second time.
    Unclear,
    /// What Herdr says, for example.
    Other(String),
}

impl Undeliverable {
    /// Those that both computers know. The words are part of what they say to each other: a
    /// Machine with another version writes and reads them as well.
    const KNOWN: [Self; 4] = [
        Self::WaitsForApproval,
        Self::Exited,
        Self::NoSession,
        Self::Unclear,
    ];

    /// The notes in the history, with the Machine and what the human has written. The last one
    /// has the reason between them.
    pub const NOTES: [&str; 5] = [
        "not delivered by {}, the agent is Waiting for Approval: {}",
        "not delivered by {}, the agent has exited: {}",
        "not delivered by {}, the Herdr session does not run: {}",
        "maybe not delivered by {}, which was interrupted: {}",
        "not delivered by {} ({}): {}",
    ];

    pub fn as_str(&self) -> &str {
        match self {
            Self::WaitsForApproval => "the agent is Waiting for Approval",
            Self::Exited => "the agent has exited",
            Self::NoSession => "the Herdr session does not run",
            Self::Unclear => "interrupted, so the agent may have it or not",
            Self::Other(reason) => reason,
        }
    }

    /// What the human reads has one line, whatever Herdr or another version says.
    pub fn from_reason(reason: &str) -> Self {
        let mut known = Self::KNOWN.into_iter();
        known
            .find(|known| known.as_str() == reason)
            .unwrap_or_else(|| {
                let words = |symbol: char| symbol.is_whitespace() || symbol.is_control();
                let words: Vec<&str> = reason.split(words).filter(|it| !it.is_empty()).collect();
                let line = words.join(" ");
                Self::Other(match line.char_indices().nth(LONGEST_REASON) {
                    Some((end, _)) => format!("{}…", &line[..end]),
                    None => line,
                })
            })
    }

    /// The note for the history of the Main Machine: `machine` did not deliver `text`.
    pub fn note(&self, machine: &str, text: &str) -> Message {
        let (machine, text) = (machine.to_string(), text.to_string());
        let template = match self {
            Self::WaitsForApproval => Self::NOTES[0],
            Self::Exited => Self::NOTES[1],
            Self::NoSession => Self::NOTES[2],
            Self::Unclear => Self::NOTES[3],
            Self::Other(reason) => {
                return Message::new(Self::NOTES[4], [machine, reason.clone(), text]);
            }
        };
        Message::new(template, [machine, text])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::{Value, json};

    use crate::domain::EventKind;

    #[test]
    fn both_messages_are_written_as_the_protocol_says() {
        // Its examples.
        let example =
            json!({ "format": 1, "key": "S-12", "dispatch": "d", "text": "先提交再继续" });
        let prompt: PromptPayload = serde_json::from_value(example.clone()).expect("read");
        assert_eq!(serde_json::to_value(prompt).expect("write"), example);

        let example = json!({
            "format": 1, "key": "S-12", "dispatch": "d", "message": "m",
            "reason": "Agent 正在等人确认"
        });
        let answer: NotDeliveredPayload = serde_json::from_value(example.clone()).expect("read");
        assert_eq!(serde_json::to_value(answer).expect("write"), example);
        let incomplete =
            json!({ "format": 1, "key": "S-12", "dispatch": "d", "text": Value::Null });
        assert!(serde_json::from_value::<PromptPayload>(incomplete).is_err());
    }

    #[test]
    fn a_reason_arrives_as_it_was_and_ends_up_in_the_history() {
        let other = Undeliverable::Other("Agent 正在等人确认".to_string());
        for (reason, note) in Undeliverable::KNOWN.into_iter().chain([other]).zip([
            "not delivered by mini, the agent is Waiting for Approval: go: on",
            "not delivered by mini, the agent has exited: go: on",
            "not delivered by mini, the Herdr session does not run: go: on",
            "maybe not delivered by mini, which was interrupted: go: on",
            "not delivered by mini (Agent 正在等人确认): go: on",
        ]) {
            assert_eq!(Undeliverable::from_reason(reason.as_str()), reason);
            let written = reason.note("mini", "go: on");
            assert_eq!(written.to_string(), note);
            let read = EventKind::PromptNotDelivered.read_note(note);
            assert_eq!(read, Some(written), "for the translation");
        }

        let long = Undeliverable::from_reason(&format!("a\n\tb \u{1b}{}", "长".repeat(300)));
        assert_eq!(long.as_str(), format!("a b {}…", "长".repeat(196)));
    }
}
