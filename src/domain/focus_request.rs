//! Focus Requests: one Machine asks another to have Herdr show the agent of an item there. The
//! protocol of the Hub says what they tell each other.

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

/// The kind of the message that asks for it.
pub const FOCUS: &str = "focus";

/// The kinds of the answers: Herdr shows the agent there, or nothing has moved.
pub const FOCUSED: &str = "focused";
pub const NOT_FOCUSED: &str = "not_focused";

/// Whether messages of this kind are about a Focus Request.
pub fn is_about_focus(kind: &str) -> bool {
    [FOCUS, FOCUSED, NOT_FOCUSED].contains(&kind)
}

/// How long a request has an effect, also one for a change. After that the human does something
/// else, and a focus that moves would only disturb.
pub const ASKED_VALID_FOR: SignedDuration = SignedDuration::from_secs(30);

/// How much longer an answer is waited for, which can be on its way.
pub const ANSWER_MAY_TAKE: SignedDuration = SignedDuration::from_secs(10);

/// One that seems to be valid for longer comes from a clock that was wrong.
const LONGEST_VALID: SignedDuration = SignedDuration::from_secs(60);

/// What a [`FOCUS`] message contains.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusPayload {
    /// [`super::MESSAGE_FORMAT`].
    pub format: u64,
    pub key: String,
    /// The Dispatch whose agent is meant. `None` if the Main Machine is asked: whoever asks it
    /// does not know who works on the item.
    pub dispatch: Option<String>,
    /// By the clock of the Hub.
    #[serde(with = "as_text")]
    pub expires_at: Timestamp,
}

/// What a [`FOCUSED`] or [`NOT_FOCUSED`] message contains.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusAnswerPayload {
    /// [`super::MESSAGE_FORMAT`].
    pub format: u64,
    pub key: String,
    pub dispatch: Option<String>,
    /// The id of the message that asked.
    pub message: String,
    /// The name of the Machine where the agent is. `None` if the item is at none.
    pub machine: Option<String>,
    /// Only if nothing has moved.
    #[serde(flatten)]
    pub not_focused: Option<NotFocused>,
}

/// Why Herdr does not show the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotFocused {
    /// One of [`FocusProblem`], or what a later version says.
    pub code: String,
    /// For the human, in English.
    pub reason: String,
}

impl NotFocused {
    pub fn new(problem: FocusProblem, reason: impl Into<String>) -> Self {
        Self {
            code: problem.as_str().to_string(),
            reason: reason.into(),
        }
    }

    /// `None` for something that this version does not know.
    pub fn problem(&self) -> Option<FocusProblem> {
        FocusProblem::ALL
            .into_iter()
            .find(|problem| problem.as_str() == self.code)
    }
}

/// What the protocol has a code for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusProblem {
    /// Herdr does not run on that Machine.
    NoSession,
    /// The agent has exited.
    AgentGone,
    /// No agent has started yet, or a new one is about to start.
    NotStarted,
    /// Nobody works on the item any more.
    Ended,
    /// The third Machine, where the agent is, is Offline.
    Offline,
    /// The herdr-scrum of the third Machine knows no Focus Requests.
    TooOld,
    Failed,
}

impl FocusProblem {
    const ALL: [Self; 7] = [
        Self::NoSession,
        Self::AgentGone,
        Self::NotStarted,
        Self::Ended,
        Self::Offline,
        Self::TooOld,
        Self::Failed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoSession => "no_session",
            Self::AgentGone => "agent_gone",
            Self::NotStarted => "not_started",
            Self::Ended => "ended",
            Self::Offline => "offline",
            Self::TooOld => "too_old",
            Self::Failed => "failed",
        }
    }
}

/// A request that has arrived here, and for which nothing was done yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusRequest {
    /// The id of the message.
    pub id: String,
    /// What the Hub calls the board.
    pub board: String,
    /// The id of the Machine that asks.
    pub from: String,
    pub key: String,
    pub dispatch: Option<String>,
    pub expires_at: Timestamp,
}

impl FocusRequest {
    /// Whether the focus may still move for it. `now` is by the clock of the Hub, which has
    /// nothing to do with that of either computer.
    pub fn is_valid(&self, now: Timestamp) -> bool {
        is_valid_until(self.expires_at, now)
    }
}

/// Whether a request that has an effect until `expires_at` still has one.
pub(super) fn is_valid_until(expires_at: Timestamp, now: Timestamp) -> bool {
    let left = expires_at.duration_since(now);
    left.is_positive() && left <= LONGEST_VALID
}

/// A request that this computer has sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskedFocus {
    /// The id of the message.
    pub id: String,
    /// The id of the Machine that was asked.
    pub to: String,
    pub key: String,
    pub expires_at: Timestamp,
    pub state: AskedState,
}

/// What has become of a request from here for which a human waits, such as an [`AskedFocus`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AskedState<End = FocusEnd> {
    /// There is no answer yet.
    Open,
    /// It is too late for it to have an effect. The other Machine has got it before, so an answer
    /// can still be on its way.
    Late,
    Over(End),
}

/// How a request has ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FocusEnd {
    /// The Machine with this name shows the agent.
    Focused(String),
    /// Nothing has moved. The Machine is that of the agent, if there is one.
    NotFocused(Option<String>, NotFocused),
    /// The Machine that was asked knows no such requests.
    NotUnderstood,
    /// The Hub has not taken it before it was too late.
    NotSent,
    /// The Machine that was asked has not picked it up before it was too late.
    NotPickedUp,
    /// The Hub does not take it, for this reason.
    Refused(String),
}

pub(super) mod as_text {
    use jiff::Timestamp;
    use serde::de::Error;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(at: &Timestamp, to: S) -> Result<S::Ok, S::Error> {
        to.collect_str(at)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Timestamp, D::Error> {
        String::deserialize(from)?.parse().map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::{Value, json};

    /// The examples of the protocol.
    #[test]
    fn the_messages_are_those_of_the_protocol() {
        let dispatch = "0b0e5c1a-0000-4000-8000-000000000002";
        for dispatch in [json!(dispatch), Value::Null] {
            let asked = json!({
                "format": 1, "key": "S-12", "dispatch": dispatch,
                "expires_at": "2026-12-28T23:10:30Z"
            });
            let read: FocusPayload = serde_json::from_value(asked.clone()).expect("understood");
            assert_eq!(serde_json::to_value(&read).expect("write"), asked);
        }

        let focused = json!({
            "format": 1, "key": "S-12", "dispatch": dispatch,
            "message": "6f1f7c1e-0000-4000-8000-000000000005", "machine": "mini"
        });
        let read: FocusAnswerPayload = serde_json::from_value(focused.clone()).expect("understood");
        assert_eq!(read.not_focused, None);
        assert_eq!(serde_json::to_value(&read).expect("write"), focused);

        let not_focused = json!({
            "format": 1, "key": "S-12", "dispatch": null,
            "message": "6f1f7c1e-0000-4000-8000-000000000004", "machine": "mini",
            "code": "offline", "reason": "mini has been offline for 3h 20m"
        });
        let read: FocusAnswerPayload =
            serde_json::from_value(not_focused.clone()).expect("understood");
        let why = read.not_focused.as_ref().expect("why");
        assert_eq!(why.problem(), Some(FocusProblem::Offline));
        assert_eq!(serde_json::to_value(&read).expect("write"), not_focused);
    }

    #[test]
    fn every_code_is_known_and_another_one_is_kept_as_it_is() {
        for problem in FocusProblem::ALL {
            assert_eq!(NotFocused::new(problem, "").problem(), Some(problem));
        }
        let later = NotFocused {
            code: "do_not_disturb".to_string(),
            reason: "somebody is typing there".to_string(),
        };
        assert_eq!(later.problem(), None);
    }

    #[test]
    fn a_request_is_valid_until_its_time_has_come_and_not_if_a_clock_was_wrong() {
        let request = FocusRequest {
            id: "1".to_string(),
            board: "b_1".to_string(),
            from: "m_mac".to_string(),
            key: "S-1".to_string(),
            dispatch: None,
            expires_at: "2026-12-28T23:10:30Z".parse().expect("a time"),
        };
        for (now, is_valid) in [
            ("2026-12-28T23:09:29Z", false),
            ("2026-12-28T23:09:30Z", true),
            ("2026-12-28T23:10:00Z", true),
            ("2026-12-28T23:10:29.9Z", true),
            ("2026-12-28T23:10:30Z", false),
            ("2026-12-28T23:15:00Z", false),
        ] {
            let now = now.parse().expect("a time");
            assert_eq!(request.is_valid(now), is_valid, "{now}");
        }
    }
}
