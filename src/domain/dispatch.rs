//! Dispatches: which item the Main Machine has given to which other Machine, as each of the
//! two has it on record. The protocol of the Hub says what they tell each other about it.

use jiff::Timestamp;
use serde::{Deserialize, Serialize, Serializer};

use super::dod::DodItem;
use super::item::ItemKind;

/// The kind of the message that a Dispatch begins with. The id of that message is the number of
/// the Dispatch, which all later messages about it carry.
pub const START: &str = "start";

/// The format of a [`START`] message with a [`Continue`]. A program that does not know that field
/// would take no notice of it and begin from scratch. It does not understand this format.
pub const START_WITH_CONTINUE: u64 = 2;

/// The kinds of the answers to it: the agent is at work, or could not be started.
pub const STARTED: &str = "started";
pub const NOT_STARTED: &str = "not_started";

/// The kind of the message that returns the item to the same Machine for a Rework. It belongs to
/// the Dispatch that the work came from.
pub const REWORK: &str = "rework";

/// The kind of the message that a Dispatch ends with, if the Main Machine ends it.
pub const STOP: &str = "stop";

/// What a [`START`] message contains: all that the other Machine needs to know to start an agent
/// on the item. The Main Machine writes one, and the other Machine reads it.
///
/// The arguments for the agent are not in it. Each Machine takes them from its own settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartPayload {
    /// [`super::MESSAGE_FORMAT`], or [`START_WITH_CONTINUE`].
    pub format: u64,
    pub key: String,
    pub item: DispatchedItem,
    /// The branch that the agent works on.
    pub branch: String,
    pub base: Base,
    /// The Earlier Work that the agent goes on with, if there is any.
    #[serde(rename = "continue", default, skip_serializing_if = "Option::is_none")]
    pub continues: Option<Continue>,
    /// The kind of the agent, such as `claude`.
    pub agent: String,
    /// The language of the agent: `en`, `zh` or the name of another one.
    pub language: String,
    /// The command that prepares the worktree.
    pub setup: Option<String>,
    #[serde(with = "entries")]
    pub definition_of_done: Vec<DodItem>,
    pub check_timeout_secs: u64,
}

/// What an agent has to know about an item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchedItem {
    pub title: String,
    pub kind: ItemKind,
    pub points: Option<u32>,
    pub priority: u8,
    pub labels: Vec<String>,
    pub description: Option<String>,
    pub acceptance: Option<String>,
}

/// Where the work begins: the Base Branch, and the commit that it is at.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Base {
    pub branch: String,
    pub commit: String,
}

/// The Earlier Work on an item, as the Main Machine has it. The Bundle holds all of it, and
/// [`Base::commit`] is where it has left the Base Branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Continue {
    /// The name of the Machine where somebody has worked on it, for the human and the agent.
    pub from: String,
    /// Where the branch of the item has to be.
    pub commit: String,
    /// The changes that are not committed yet, as a commit on top of `commit`.
    pub changes: Option<String>,
}

impl Continue {
    /// The commit that has all of it.
    pub fn newest(&self) -> &str {
        self.changes.as_deref().unwrap_or(&self.commit)
    }
}

/// The Definition of Done as the protocol has it: an entry without a check says so. In the
/// settings it just has none, and anything unknown there is a mistake.
mod entries {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::DodItem;

    #[derive(Serialize, Deserialize)]
    struct Entry {
        text: String,
        check: Option<String>,
    }

    pub fn serialize<S: Serializer>(items: &[DodItem], to: S) -> Result<S::Ok, S::Error> {
        to.collect_seq(items.iter().cloned().map(|item| Entry {
            text: item.text,
            check: item.check,
        }))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<DodItem>, D::Error> {
        let entries = Vec::<Entry>::deserialize(from)?.into_iter();
        let items = entries.map(|Entry { text, check }| DodItem { text, check });
        Ok(items.collect())
    }
}

/// An item to dispatch.
#[derive(Debug, Clone, Copy)]
pub struct NewDispatch<'a> {
    pub board_id: i64,
    /// The name of the Machine that is to work on it, which is not this computer.
    pub machine: &'a str,
    /// It also says which item it is.
    pub start: &'a StartPayload,
    /// The SHA-256 of the Bundle, unless the Machine has the commits already.
    pub file: Option<&'a str>,
    /// The Dispatch that this one is instead of, because the Machine lacked commits of its
    /// Bundle. Any other that is not over stands in the way.
    pub replaces: Option<&'a str>,
    /// The entry of the Start Queue whose turn it is. Without one, a human has dispatched the
    /// item by hand.
    pub turn: Option<i64>,
}

/// An item that this computer, its Main Machine, has given to another Machine.
///
/// A Rework belongs to the Dispatch that the work came from, so a Completion Report does not
/// end it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Dispatch {
    pub id: String,
    pub item_id: i64,
    /// The Machine, as the Hub calls it.
    pub machine_id: String,
    /// Its name, as in [`super::Item::machine`].
    pub machine: String,
    pub base: Base,
    #[serde(serialize_with = "as_text")]
    pub dispatched_at: Timestamp,
    /// When this computer heard that the agent has started.
    #[serde(serialize_with = "as_text_if_any")]
    pub started_at: Option<Timestamp>,
    /// When the last Completion Report came.
    #[serde(serialize_with = "as_text_if_any")]
    pub reported_at: Option<Timestamp>,
}

fn as_text<S: Serializer>(at: &Timestamp, to: S) -> Result<S::Ok, S::Error> {
    to.collect_str(at)
}

fn as_text_if_any<S: Serializer>(at: &Option<Timestamp>, to: S) -> Result<S::Ok, S::Error> {
    at.map(|at| at.to_string()).serialize(to)
}

impl Dispatch {
    /// Whether nobody knows yet if an agent works on the item. It is still Ready then.
    pub fn is_starting(&self) -> bool {
        self.started_at.is_none()
    }
}

/// How a [`Dispatch`] has ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchEnd {
    /// The Machine could not start an agent, for this reason.
    NotStarted(String),
    /// The Machine never picked it up.
    Withdrawn,
    /// The Machine lacked commits, so the item was dispatched once more with them.
    Replaced,
    /// The work there is over, and the Machine gets a `stop` message.
    Stopped(StopReason),
}

impl DispatchEnd {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::NotStarted(_) => "not_started",
            Self::Withdrawn => "withdrawn",
            Self::Replaced => "replaced",
            Self::Stopped(reason) => reason.as_str(),
        }
    }
}

/// Why the Main Machine ends a Dispatch, in the words of a `stop` message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    Done,
    Cancelled,
    /// The branch stays, on both Machines.
    TakenBack,
}

impl StopReason {
    pub const ALL: [Self; 3] = [Self::Done, Self::Cancelled, Self::TakenBack];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Cancelled => "cancelled",
            Self::TakenBack => "taken_back",
        }
    }
}

/// Who returns an item for Rework, in the words of a `rework` message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReturnedBy {
    Human,
    AutomaticReview,
    /// Automatic Review as well: the item was accepted, and could not be merged. The agent
    /// merges the Base Branch first.
    Merge,
}

/// What a [`REWORK`] message contains.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReworkPayload {
    /// [`super::MESSAGE_FORMAT`].
    pub format: u64,
    pub key: String,
    pub dispatch: String,
    pub by: ReturnedBy,
    pub reason: String,
    /// The commit that the branch of the item is at on the Main Machine. The Bundle has what
    /// the other one lacks of it.
    pub head: String,
}

/// What a [`STOP`] message contains.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopPayload {
    /// [`super::MESSAGE_FORMAT`].
    pub format: u64,
    pub key: String,
    pub dispatch: String,
    pub reason: StopReason,
}

/// An item that the Main Machine of its board has given to this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivedDispatch {
    pub id: String,
    /// What the Hub calls the board.
    pub board: String,
    /// The id of the Main Machine, which has sent it.
    pub main_machine: String,
    pub start: StartPayload,
    /// The SHA-256 of the Bundle that came with it.
    pub file: Option<String>,
    /// The item on the board of this computer, once there is one. A new Dispatch of the same
    /// item has it from the one before.
    pub item_id: Option<i64>,
    pub step: ReceivedStep,
    /// The commit of the last Completion Report, which the Main Machine has or is about to get.
    pub reported: Option<String>,
    pub received_at: Timestamp,
}

/// How far a [`ReceivedDispatch`] has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceivedStep {
    /// Its agent has to be started.
    Waiting,
    /// Its agent has started, or goes on because of a Rework.
    Started,
    /// Its agent could not be started, also because commits are missing. The Main Machine
    /// dispatches the item again if it is to be worked on after all.
    NotStarted,
    Reported,
    /// The Main Machine has ended it.
    Ended(StopReason),
}

impl ReceivedStep {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Started => "started",
            Self::NotStarted => "not_started",
            Self::Reported => "reported",
            Self::Ended(_) => "ended",
        }
    }

    /// Whether nothing is to be done here any more, so that messages about it have no effect.
    pub fn is_over(self) -> bool {
        matches!(self, Self::NotStarted | Self::Ended(_))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use serde_json::{Value, json};

    /// The example of the protocol for a `start` message.
    pub fn example() -> Value {
        json!({
          "format": 1,
          "key": "S-12",
          "item": {
            "title": "登录支持短信验证码",
            "kind": "story",
            "points": 3,
            "priority": 1,
            "labels": ["web"],
            "description": "……",
            "acceptance": "- 收到验证码后能登录\n- 60 秒内不能重复发送"
          },
          "branch": "scrum/shop/s-12",
          "base": { "branch": "main", "commit": "1f0c5b0d4b7f0a3f7f3c0e6a9f2f7f0f7c1d2e3a" },
          "agent": "claude",
          "language": "zh",
          "setup": "pnpm install --frozen-lockfile",
          "definition_of_done": [
            { "text": "pnpm verify 全部通过", "check": "pnpm verify" },
            { "text": "文档已同步", "check": null }
          ],
          "check_timeout_secs": 1800
        })
    }

    #[test]
    fn a_start_is_written_as_the_protocol_says_and_read_back_unchanged() {
        let start: StartPayload = serde_json::from_value(example()).expect("the example");
        assert_eq!(start.item.kind, ItemKind::Story);
        assert_eq!(start.definition_of_done[0].check(), Some("pnpm verify"));
        assert_eq!(start.definition_of_done[1].check, None);
        let written = serde_json::to_value(&start).expect("write");
        assert_eq!(written, example());

        let mut goes_on = example();
        goes_on["format"] = json!(START_WITH_CONTINUE);
        goes_on["continue"] = json!({
            "from": "macbook-pro",
            "commit": "9b2d7f3e5a1c4d6e8f0a2b4c6d8e0f1a3b5c7d9e",
            "changes": null
        });
        let read: StartPayload = serde_json::from_value(goes_on.clone()).expect("the example");
        assert_eq!(serde_json::to_value(&read).expect("write"), goes_on);

        // What may be missing is written as `null`, as the protocol has it for a check.
        let bare = StartPayload {
            item: DispatchedItem {
                points: None,
                description: None,
                acceptance: None,
                ..start.item.clone()
            },
            setup: None,
            ..start
        };
        let written = serde_json::to_value(&bare).expect("write");
        assert_eq!(written["setup"], Value::Null);
        assert_eq!(written.as_object().map(|it| it.len()), Some(10));
        assert_eq!(written["item"].as_object().map(|it| it.len()), Some(7));
        let read: StartPayload = serde_json::from_value(written).expect("read");
        assert_eq!(read, bare);
    }

    /// A Main Machine that is newer may say more in the same format.
    #[test]
    fn what_this_build_does_not_know_about_a_start_is_no_mistake() {
        let mut newer = example();
        newer["news"] = json!(true);
        newer["definition_of_done"][0]["news"] = json!(true);
        let start: StartPayload = serde_json::from_value(newer).expect("read");
        assert_eq!(serde_json::to_value(&start).expect("write"), example());
    }

    #[test]
    fn a_rework_is_written_as_the_protocol_says_and_read_back_unchanged() {
        let example = json!({
          "format": 1,
          "key": "S-12",
          "dispatch": "0b0e5c1a-0000-4000-8000-000000000002",
          "by": "automatic_review",
          "reason": "60 秒内仍能重复发送",
          "head": "9b2d7f3e5a1c4d6e8f0a2b4c6d8e0f1a3b5c7d9e"
        });
        let rework: ReworkPayload = serde_json::from_value(example.clone()).expect("the example");
        assert_eq!(rework.by, ReturnedBy::AutomaticReview);
        assert_eq!(serde_json::to_value(&rework).expect("write"), example);
        for (by, text) in [(ReturnedBy::Human, "human"), (ReturnedBy::Merge, "merge")] {
            assert_eq!(serde_json::to_value(by).expect("write"), json!(text));
        }
    }

    #[test]
    fn a_reason_to_stop_is_written_as_the_protocol_says() {
        for (reason, text) in StopReason::ALL
            .into_iter()
            .zip(["done", "cancelled", "taken_back"])
        {
            assert_eq!(reason.as_str(), text);
            assert_eq!(serde_json::to_value(reason).expect("write"), json!(text));
        }
    }
}
