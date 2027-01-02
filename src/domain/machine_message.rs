//! Messages between Machines about a Shared Board. The protocol of the Hub says which kinds
//! there are and what their payload contains.

use jiff::{SignedDuration, Timestamp};
use serde_json::Value;

use super::change_request::is_awaited_by_human;
use super::dispatch::{PROGRESS, START};
use super::failure::Failure;

/// The version of the payloads that are written and understood here.
pub const MESSAGE_FORMAT: u64 = 1;

/// The kind of the answer to a message that a Machine does not know.
pub const NOT_UNDERSTOOD: &str = "not_understood";

/// The longest payload that the Hub takes, in bytes.
pub const LARGEST_PAYLOAD: usize = 256 * 1024;

/// A message that was written longer ago has no effect. The ids of those that were handled
/// are kept for longer than that, so nobody can have one take effect a second time.
const VALID_FOR: SignedDuration = SignedDuration::from_hours(30 * 24);

/// A message to write.
#[derive(Debug, Clone)]
pub struct NewMessage<'a> {
    /// What the Hub calls the board that it is about.
    pub board: &'a str,
    /// The id of the Machine that is to get it.
    pub to: &'a str,
    pub kind: &'a str,
    /// An object, as the protocol describes it for this kind.
    pub payload: Value,
    /// The SHA-256 of the file that comes with it.
    pub file: Option<&'a str>,
}

/// A message that the Hub does not have yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outgoing {
    pub id: String,
    pub board: String,
    pub to: String,
    pub kind: String,
    /// The item that it is about.
    pub key: Option<String>,
    /// When it was written.
    pub sent_at: String,
    pub file: Option<String>,
    /// JSON, as it is signed.
    pub payload: String,
    /// Why the last attempt to send it has failed.
    pub problem: Option<Failure>,
}

/// A message that has arrived, from a Machine that has signed it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Incoming {
    pub id: String,
    pub board: String,
    pub from: String,
    pub kind: String,
    pub sent_at: String,
    pub file: Option<String>,
    /// `null` if it is not JSON.
    pub payload: Value,
    /// Why it could not be handled the last time.
    pub problem: Option<Failure>,
}

/// What a message is about: an item, or else the board as the other Machine sees it.
/// Messages about the same take effect in the order in which they were written.
///
/// How far the work on an item has come is something of its own. Its file can be large, and
/// nothing else about the item is to wait for that. So is each message that a
/// [human waits for](is_awaited_by_human).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Topic {
    board: String,
    key: Option<String>,
    machine: Option<String>,
    is_progress: bool,
    /// The id of a message that has nothing to do with any other.
    alone: Option<String>,
}

impl Topic {
    fn new(board: &str, key: Option<&str>, machine: &str, kind: &str, id: &str) -> Self {
        Self {
            board: board.to_string(),
            key: key.map(str::to_string),
            machine: key.is_none().then(|| machine.to_string()),
            is_progress: kind == PROGRESS,
            alone: is_awaited_by_human(kind).then(|| id.to_string()),
        }
    }
}

impl Outgoing {
    pub fn topic(&self) -> Topic {
        let Self { board, to, .. } = self;
        Topic::new(board, self.key.as_deref(), to, &self.kind, &self.id)
    }
}

impl Incoming {
    pub fn topic(&self) -> Topic {
        Topic::new(&self.board, self.key(), &self.from, &self.kind, &self.id)
    }

    /// The item that it is about.
    pub fn key(&self) -> Option<&str> {
        self.payload["key"].as_str()
    }

    /// The Dispatch that it belongs to. One begins with a `start` message and is called like it.
    pub fn dispatch(&self) -> Option<&str> {
        if self.kind == START {
            return Some(&self.id);
        }
        self.payload["dispatch"].as_str()
    }

    pub fn format(&self) -> Option<u64> {
        self.payload["format"].as_u64()
    }

    /// Whether it was written too long ago to have an effect `now`.
    pub fn is_too_old(&self, now: Timestamp) -> bool {
        let written: Option<Timestamp> = self.sent_at.parse().ok();
        written.is_none_or(|at| now.duration_since(at) > VALID_FOR)
    }
}

/// What has become of a message that has arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// It has no effect (any more), for this reason.
    Ignored(String),
    /// This build does not know what it means, which the other Machine has to hear.
    NotUnderstood,
    /// It says that something is wrong, which the human can read in `hub status`.
    Problem(String),
    /// It cannot take effect yet, for this reason. Every step tries again, and until then later
    /// messages about the same wait as well. Nothing was written because of it.
    Later(String),
    /// Another process has it take effect, or is about to. Until then it waits like one that
    /// cannot take effect yet, but nothing is wrong. That process records what goes wrong.
    UnderWay,
}

/// How it goes with the messages of this computer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MessageStatus {
    /// How many the Hub does not have yet.
    pub unsent: u32,
    /// When the oldest of them was written.
    pub oldest_unsent: Option<Timestamp>,
    /// What went wrong last with one, in either direction. That may be over.
    pub last_problem: Option<(Timestamp, String)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    fn incoming(from: &str, sent_at: &str, payload: Value) -> Incoming {
        Incoming {
            id: "1".to_string(),
            board: "b_1".to_string(),
            from: from.to_string(),
            kind: "agent".to_string(),
            sent_at: sent_at.to_string(),
            payload,
            ..Incoming::default()
        }
    }

    #[test]
    fn a_message_is_about_its_item_whoever_sends_it() {
        let topic = |from, payload| incoming(from, "", payload).topic();
        let of_item = topic("m_mini", json!({ "key": "S-1" }));
        assert_eq!(of_item, topic("m_air", json!({ "key": "S-1" })));
        assert_ne!(of_item, topic("m_mini", json!({ "key": "S-2" })));
        let of_none = topic("m_mini", json!({ "commits": [] }));
        assert_eq!(of_none, topic("m_mini", Value::Null));
        assert_ne!(of_none, topic("m_air", Value::Null));

        let mut progress = incoming("m_mini", "", json!({ "key": "S-1" }));
        progress.kind = PROGRESS.to_string();
        assert_ne!(of_item, progress.topic(), "nothing else waits for it");

        let focus = |id: &str| {
            let mut focus = incoming("m_mini", "", json!({ "key": "S-1" }));
            (focus.kind, focus.id) = ("focus".to_string(), id.to_string());
            focus.topic()
        };
        assert_ne!(of_item, focus("1"));
        assert_ne!(focus("1"), focus("2"), "they do not wait for each other");
    }

    #[test]
    fn a_message_has_an_effect_for_30_days() {
        let now: Timestamp = "2026-12-28T12:00:00Z".parse().expect("a time");
        for (sent_at, is_too_old) in [
            ("2026-12-28T12:00:00.5Z", false),
            ("2026-11-28T12:00:00Z", false),
            ("2026-11-28T11:59:59Z", true),
            ("yesterday", true),
        ] {
            let message = incoming("m_mini", sent_at, Value::Null);
            assert_eq!(message.is_too_old(now), is_too_old, "{sent_at}");
        }
    }
}
