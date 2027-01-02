//! Change Requests: another Machine asks the Main Machine to change one item of a Shared Board. The
//! protocol of the Hub says what they tell each other.

use jiff::Timestamp;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value, json};

use super::focus_request::{AskedState, as_text, is_about_focus, is_valid_until};
use super::machine_message::{LARGEST_PAYLOAD, MESSAGE_FORMAT};
use super::{EditedField, EventKind, Item, ItemEdit, Status};

/// The kind of the message that asks for a change.
pub const CHANGE: &str = "change";

/// The kinds of the answers: the Main Machine has done it or begun with it, or nothing has changed.
pub const CHANGED: &str = "changed";
pub const NOT_CHANGED: &str = "not_changed";

/// Whether a human waits for messages of this kind, in front of the board. They wait for no other
/// message, and none waits for them.
pub fn is_awaited_by_human(kind: &str) -> bool {
    is_about_focus(kind) || [CHANGE, CHANGED, NOT_CHANGED].contains(&kind)
}

/// What a [`CHANGE`] message contains. What it does not know here is ignored, unlike in `args` and
/// `seen`, which [`Self::action`] reads.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ChangePayload {
    /// `None` only for an item that is to be created.
    pub key: Option<String>,
    /// The name of the Machine that asks, as its Connection Code has it.
    pub machine: String,
    /// By the clock of the Hub.
    #[serde(with = "as_text")]
    pub expires_at: Timestamp,
    /// What is missing of these is not known here, as with anything in them.
    #[serde(default)]
    action: String,
    #[serde(default)]
    args: Value,
    #[serde(default)]
    seen: Value,
}

/// A request that has arrived here, and for which nothing was done yet.
#[derive(Debug, Clone, PartialEq)]
pub struct ChangeRequest {
    /// The id of the message.
    pub id: String,
    /// What the Hub calls the board.
    pub board: String,
    /// The id of the Machine that asks.
    pub from: String,
    pub payload: ChangePayload,
}

impl ChangeRequest {
    /// Whether anything may still be done for it. `now` is by the clock of the Hub.
    pub fn is_valid(&self, now: Timestamp) -> bool {
        is_valid_until(self.payload.expires_at, now)
    }

    /// What to tell the Machine that asks.
    pub fn answer(&self, answer: &ChangeAnswer) -> (&'static str, Value) {
        match answer {
            ChangeAnswer::Changed(changed) => {
                let mut payload = json!({
                    "format": MESSAGE_FORMAT,
                    "key": changed.key,
                    "message": self.id,
                    "status": changed.status,
                    "next": changed.next,
                    "notes": changed.notes,
                });
                if let Some(last_entry) = changed.last_entry {
                    payload["last_entry"] = json!(last_entry);
                }
                (CHANGED, payload)
            }
            ChangeAnswer::NotChanged(why) => (NOT_CHANGED, self.not_changed(why)),
        }
    }

    fn not_changed(&self, why: &NotChanged) -> Value {
        let mut payload = json!({
            "format": MESSAGE_FORMAT,
            "message": self.id,
            "code": why.code,
            "reason": why.reason,
        });
        if let Some(key) = &self.payload.key {
            payload["key"] = json!(key);
        }
        if let Some(last_entry) = why.last_entry {
            payload["last_entry"] = json!(last_entry);
        }
        let Some(now) = &why.now else {
            return payload;
        };
        payload["now"] = json!(now);
        // One text may still fit if the other one is left out.
        let mut left_out = Vec::new();
        for field in [EditedField::Description, EditedField::Acceptance] {
            let field = field.as_str();
            if payload.to_string().len() + LEFT_OUT_TAKES <= LARGEST_PAYLOAD {
                break;
            }
            let now = payload["now"].as_object_mut();
            if now.is_some_and(|now| now.remove(field).is_some()) {
                left_out.push(field);
            }
        }
        if !left_out.is_empty() {
            payload["left_out"] = json!(left_out);
        }
        payload
    }
}

/// A request that this computer has sent.
#[derive(Debug, Clone, PartialEq)]
pub struct AskedChange {
    /// The id of the Machine that was asked.
    pub to: String,
    pub expires_at: Timestamp,
    pub state: AskedState<ChangeEnd>,
}

/// How a request from here has ended.
#[derive(Debug, Clone, PartialEq)]
pub enum ChangeEnd {
    Answered(ChangeAnswer),
    /// The Main Machine knows no such requests.
    NotUnderstood,
    /// The Hub has not taken it before it was too late.
    NotSent,
    /// The Main Machine has not picked it up before it was too late.
    NotPickedUp,
    /// The Hub does not take it, for this reason.
    Refused(String),
}

/// More bytes than the names of the fields that were left out.
const LEFT_OUT_TAKES: usize = 64;

/// What another Machine can ask for, with what its human has seen.
#[derive(Debug, Clone, PartialEq)]
pub enum ChangeAction {
    Accept(SeenReport),
    Rework {
        reason: String,
        seen: SeenReport,
    },
    Move {
        to: Status,
        seen: Status,
    },
    Block {
        reason: Option<String>,
        seen: Status,
    },
    Unblock {
        reason: Option<String>,
        seen: Status,
    },
    AddToSprint {
        sprint: String,
        seen: Status,
    },
    RemoveFromSprint {
        sprint: String,
        seen: Status,
    },
    Rank {
        place: Place,
        seen: Status,
    },
    Archive {
        seen: Status,
    },
    Unarchive {
        seen: Status,
    },
    /// Both set the same fields.
    Edit {
        edit: Box<ItemEdit>,
        seen: Box<ItemEdit>,
    },
    Create {
        sprint: Option<String>,
        new: Box<ItemEdit>,
    },
    AddDependency {
        on: String,
        seen: Status,
    },
    RemoveDependency {
        on: String,
        seen: Status,
    },
}

impl ChangeAction {
    /// The [`CHANGE`] message that asks for this, which [`ChangePayload::action`] reads. `machine`
    /// is this computer, as its Connection Code has it, and `key` is `None` for a new item.
    pub fn payload(
        &self,
        key: Option<&str>,
        machine: &str,
        expires_at: Timestamp,
    ) -> serde_json::Result<Value> {
        let (action, args, seen) = self.parts()?;
        let mut payload = json!({
            "format": MESSAGE_FORMAT,
            "machine": machine,
            "expires_at": expires_at.to_string(),
            "action": action,
            "args": args,
            "seen": seen,
        });
        if let Some(key) = key {
            payload["key"] = json!(key);
        }
        Ok(payload)
    }

    /// Its name in the protocol, with its `args` and what the human has `seen`.
    fn parts(&self) -> serde_json::Result<(&'static str, Value, Value)> {
        let status = |seen: &Status| json!({ "status": seen });
        let nothing = || json!({});
        Ok(match self {
            Self::Accept(seen) => ("accept", nothing(), serde_json::to_value(seen)?),
            Self::Rework { reason, seen } => {
                let args = json!({ "reason": reason });
                ("rework", args, serde_json::to_value(seen)?)
            }
            Self::Move { to, seen } => ("move", json!({ "to": to }), status(seen)),
            Self::Block { reason, seen } => ("block", json!({ "reason": reason }), status(seen)),
            Self::Unblock { reason, seen } => {
                ("unblock", json!({ "reason": reason }), status(seen))
            }
            Self::AddToSprint { sprint, seen } => {
                ("add_to_sprint", json!({ "sprint": sprint }), status(seen))
            }
            Self::RemoveFromSprint { sprint, seen } => {
                let args = json!({ "sprint": sprint });
                ("remove_from_sprint", args, status(seen))
            }
            Self::Rank { place, seen } => {
                let args = match place {
                    Place::Before(key) => json!({ "before": key }),
                    Place::After(key) => json!({ "after": key }),
                };
                ("rank", args, status(seen))
            }
            Self::Archive { seen } => ("archive", nothing(), status(seen)),
            Self::Unarchive { seen } => ("unarchive", nothing(), status(seen)),
            Self::Edit { edit, seen } => (
                "edit",
                json!({ "fields": edit }),
                serde_json::to_value(seen)?,
            ),
            Self::Create { sprint, new } => {
                let args = json!({ "sprint": sprint, "fields": new });
                ("create", args, nothing())
            }
            Self::AddDependency { on, seen } => {
                ("add_dependency", json!({ "on": on }), status(seen))
            }
            Self::RemoveDependency { on, seen } => {
                ("remove_dependency", json!({ "on": on }), status(seen))
            }
        })
    }

    /// The entries of the history that say that it was done, and how many there are at most. They
    /// have the name of the Machine that asks. What follows from it is the doing of the Main
    /// Machine.
    pub fn recorded_as(&self) -> (&'static [EventKind], u32) {
        let kinds: &[EventKind] = match self {
            // The first of these. An item that waits to be merged is accepted already.
            Self::Accept(_) => {
                const ACCEPTED: &[EventKind] = &[
                    EventKind::FinalizeQueued,
                    EventKind::FinalizeRequested,
                    EventKind::Moved,
                ];
                return (ACCEPTED, 1);
            }
            Self::Rework { .. } => &[EventKind::ReworkRequested],
            Self::Move { .. } => &[EventKind::Moved],
            Self::Block { .. } => &[EventKind::Blocked],
            Self::Unblock { .. } => &[EventKind::Unblocked],
            // It leaves the one that it is in.
            Self::AddToSprint { .. } => &[EventKind::RemovedFromSprint, EventKind::AddedToSprint],
            Self::RemoveFromSprint { .. } => &[EventKind::RemovedFromSprint],
            Self::Rank { .. } => &[EventKind::Ranked],
            Self::Archive { .. } => &[EventKind::Archived],
            Self::Unarchive { .. } => &[EventKind::Unarchived],
            Self::Edit { .. } => &[EventKind::Edited, EventKind::MachineChanged],
            Self::Create { .. } => &[EventKind::Created, EventKind::AddedToSprint],
            Self::AddDependency { .. } => &[EventKind::DependencyAdded],
            Self::RemoveDependency { .. } => &[EventKind::DependencyRemoved],
        };
        (kinds, u32::try_from(kinds.len()).unwrap_or(u32::MAX))
    }

    /// The sprint that the human takes for the active one.
    pub fn sprint(&self) -> Option<&str> {
        match self {
            Self::AddToSprint { sprint, .. } | Self::RemoveFromSprint { sprint, .. } => {
                Some(sprint)
            }
            Self::Create { sprint, .. } => sprint.as_deref(),
            _ => None,
        }
    }

    /// The key of another item that it is about as well.
    pub fn other_item(&self) -> Option<&str> {
        match self {
            Self::Rank {
                place: Place::Before(other) | Place::After(other),
                ..
            } => Some(other),
            Self::AddDependency { on, .. } | Self::RemoveDependency { on, .. } => Some(on),
            _ => None,
        }
    }

    /// The status in which the human has seen the item, unless they have seen more than that, or
    /// only some of its fields.
    pub fn seen_status(&self) -> Option<Status> {
        match self {
            Self::Move { seen, .. }
            | Self::Block { seen, .. }
            | Self::Unblock { seen, .. }
            | Self::AddToSprint { seen, .. }
            | Self::RemoveFromSprint { seen, .. }
            | Self::Rank { seen, .. }
            | Self::Archive { seen }
            | Self::Unarchive { seen }
            | Self::AddDependency { seen, .. }
            | Self::RemoveDependency { seen, .. } => Some(*seen),
            Self::Accept(_) | Self::Rework { .. } | Self::Edit { .. } | Self::Create { .. } => None,
        }
    }
}

/// Where an item goes among those with the same status and priority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Before(String),
    After(String),
}

/// What the human has looked at before they accept an item or return it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenReport {
    pub status: Status,
    /// When it last got to Review, as the board has it.
    #[serde(deserialize_with = "Option::deserialize")]
    pub since: Option<String>,
    /// When the Completion Report was given that the board shows.
    #[serde(deserialize_with = "Option::deserialize")]
    pub reported_at: Option<String>,
}

/// Why nothing can be done for a request, before anybody has looked at the board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unfit {
    /// This version does not know it, or something is missing.
    Unknown(String),
    /// It is known, and would be refused on this computer as well.
    Wrong(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Nothing {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reason {
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReasonIfAny {
    #[serde(deserialize_with = "Option::deserialize")]
    reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct To {
    to: Status,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InSprint {
    sprint: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum PlaceArgs {
    Before(String),
    After(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fields {
    fields: Box<ItemEdit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewFields {
    #[serde(deserialize_with = "Option::deserialize")]
    sprint: Option<String>,
    fields: Box<ItemEdit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct On {
    on: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SeenStatus {
    status: Status,
}

impl ChangePayload {
    /// Read what is to be done. Nothing that this version does not know is ignored: less would be
    /// done or checked than the human expects.
    pub fn action(&self) -> Result<ChangeAction, Unfit> {
        let action = self.known_action()?;
        let is_new = matches!(action, ChangeAction::Create { .. });
        match (&self.key, is_new) {
            (None, false) => Err(self.unknown("the request", "missing field `key`")),
            (Some(_), true) => Err(self.unknown("the request", "unknown field `key`")),
            _ => Ok(action),
        }
    }

    fn known_action(&self) -> Result<ChangeAction, Unfit> {
        use ChangeAction as Action;
        Ok(match self.action.as_str() {
            "accept" => {
                let Nothing {} = self.args()?;
                Action::Accept(self.seen()?)
            }
            "rework" => {
                let Reason { reason } = self.args()?;
                let seen = self.seen()?;
                let Some(reason) = said(Some(reason)) else {
                    return Err(Unfit::Wrong("the reason must not be empty".to_string()));
                };
                Action::Rework { reason, seen }
            }
            "move" => {
                let To { to } = self.args()?;
                let seen = self.seen_status()?;
                let instead = match to {
                    Status::Done => Some("accepted"),
                    Status::Blocked => Some("blocked"),
                    _ => None,
                };
                if let Some(instead) = instead {
                    let (to, why) = (to.label(), "not moved there");
                    return Err(Unfit::Wrong(format!(
                        "an item gets to {to} when it is {instead}, and is {why}"
                    )));
                }
                Action::Move { to, seen }
            }
            "block" => {
                let ReasonIfAny { reason } = self.args()?;
                let (reason, seen) = (said(reason), self.seen_status()?);
                Action::Block { reason, seen }
            }
            "unblock" => {
                let ReasonIfAny { reason } = self.args()?;
                let (reason, seen) = (said(reason), self.seen_status()?);
                Action::Unblock { reason, seen }
            }
            "add_to_sprint" => {
                let InSprint { sprint } = self.args()?;
                let seen = self.seen_status()?;
                Action::AddToSprint { sprint, seen }
            }
            "remove_from_sprint" => {
                let InSprint { sprint } = self.args()?;
                let seen = self.seen_status()?;
                Action::RemoveFromSprint { sprint, seen }
            }
            "rank" => {
                let place = match self.args()? {
                    PlaceArgs::Before(key) => Place::Before(key),
                    PlaceArgs::After(key) => Place::After(key),
                };
                let seen = self.seen_status()?;
                Action::Rank { place, seen }
            }
            "archive" => {
                let Nothing {} = self.args()?;
                let seen = self.seen_status()?;
                Action::Archive { seen }
            }
            "unarchive" => {
                let Nothing {} = self.args()?;
                let seen = self.seen_status()?;
                Action::Unarchive { seen }
            }
            "edit" => {
                guard_numbers(&self.args["fields"])?;
                let Fields { fields: edit } = self.args()?;
                let seen: Box<ItemEdit> = self.seen()?;
                if edit.fields().is_empty() {
                    return Err(self.unknown("args", "no field to change"));
                }
                if edit.fields() != seen.fields() {
                    return Err(self.unknown("seen", "it does not have the same fields"));
                }
                guard_title(&edit)?;
                let (edit, seen) = (Box::new(edit.trimmed()), Box::new(seen.trimmed()));
                Action::Edit { edit, seen }
            }
            "create" => {
                guard_numbers(&self.args["fields"])?;
                let NewFields {
                    sprint,
                    fields: new,
                } = self.args()?;
                let Nothing {} = self.seen()?;
                if new.title.is_none() {
                    return Err(self.unknown("args", "missing field `title`"));
                }
                guard_title(&new)?;
                let new = Box::new(new.trimmed());
                Action::Create { sprint, new }
            }
            "add_dependency" => {
                let On { on } = self.args()?;
                let seen = self.seen_status()?;
                Action::AddDependency { on, seen }
            }
            "remove_dependency" => {
                let On { on } = self.args()?;
                let seen = self.seen_status()?;
                Action::RemoveDependency { on, seen }
            }
            other => return Err(Unfit::Unknown(format!("the action {other:?}"))),
        })
    }

    fn args<T: DeserializeOwned>(&self) -> Result<T, Unfit> {
        self.read("args", &self.args)
    }

    fn seen<T: DeserializeOwned>(&self) -> Result<T, Unfit> {
        self.read("seen", &self.seen)
    }

    fn seen_status(&self) -> Result<Status, Unfit> {
        self.seen().map(|SeenStatus { status }| status)
    }

    /// A list would be read as an object whose fields have no names.
    fn read<T: DeserializeOwned>(&self, what: &str, value: &Value) -> Result<T, Unfit> {
        if !value.is_object() {
            return Err(self.unknown(what, "it is not an object"));
        }
        T::deserialize(value).map_err(|error| self.unknown(what, &error.to_string()))
    }

    fn unknown(&self, what: &str, why: &str) -> Unfit {
        Unfit::Unknown(format!("{what} of the action {:?}: {why}", self.action))
    }
}

/// A text without the blanks around it. `None` if there is nothing else.
fn said(text: Option<String>) -> Option<String> {
    let text = text?.trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// Refuse a number that no item can have. Reading it would only say that this version does not
/// know it.
fn guard_numbers(fields: &Value) -> Result<(), Unfit> {
    let minutes = (0, i64::from(u32::MAX));
    for (field, (least, most)) in [
        (EditedField::Priority, (1, 5)),
        (EditedField::Points, (0, 100)),
        (EditedField::EstimateMinutes, minutes),
        (EditedField::SpentMinutes, minutes),
    ] {
        let field = field.as_str();
        let Some(number) = fields[field].as_number().filter(|number| !number.is_f64()) else {
            continue;
        };
        if !number
            .as_i64()
            .is_some_and(|it| (least..=most).contains(&it))
        {
            return Err(Unfit::Wrong(format!(
                "{field} must be a number from {least} to {most}, not {number}"
            )));
        }
    }
    Ok(())
}

/// The board and the editor show one line.
fn guard_title(edit: &ItemEdit) -> Result<(), Unfit> {
    let title = edit.title.as_deref().unwrap_or_default();
    match title.trim().contains(['\n', '\r']) {
        true => Err(Unfit::Wrong("the title must be one line".to_string())),
        false => Ok(()),
    }
}

/// What the Main Machine says about a request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeAnswer {
    Changed(Changed),
    NotChanged(NotChanged),
}

impl ChangeAnswer {
    /// Read a [`CHANGED`] or [`NOT_CHANGED`] message. `None` if something is missing.
    pub fn read(kind: &str, payload: &Value) -> Option<Self> {
        Some(match kind {
            CHANGED => Self::Changed(Changed::deserialize(payload).ok()?),
            _ => Self::NotChanged(NotChanged::deserialize(payload).ok()?),
        })
    }

    /// The last entry that it names for what it says about the item. `None` if it says nothing about
    /// that, and `Some(None)` if it is from an older version.
    pub fn last_entry(&self) -> Option<Option<i64>> {
        match self {
            Self::Changed(changed) => Some(changed.last_entry),
            Self::NotChanged(why) => (why.code == ChangeProblem::Stale).then_some(why.last_entry),
        }
    }
}

/// It was done, or has begun.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Changed {
    pub key: String,
    /// That of the item now.
    pub status: Status,
    /// The number of the last entry in the history of the item, which is the same in every copy of
    /// the board. So it says whether a copy has what the answer is about. The Main Machine reads it
    /// when it writes the answer; an older version does not say it.
    #[serde(
        default,
        deserialize_with = "if_known",
        skip_serializing_if = "Option::is_none"
    )]
    pub last_entry: Option<i64>,
    #[serde(default, deserialize_with = "if_known")]
    pub next: Option<NextStep>,
    /// For the human, one sentence each.
    #[serde(default)]
    pub notes: Vec<String>,
}

/// What a later version may say and this one does not know counts as nothing.
fn if_known<'de, T: DeserializeOwned, D: Deserializer<'de>>(
    from: D,
) -> Result<Option<T>, D::Error> {
    Value::deserialize(from).map(|value| T::deserialize(value).ok())
}

/// What still goes on after an item was accepted or returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NextStep {
    /// The checks of the Definition of Done run, or wait until they can.
    Checking,
    /// The item is being merged, or waits in the Merge Queue.
    Merging,
    /// An agent is about to get the reason for the Rework.
    Returning,
}

/// Nothing has changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NotChanged {
    pub code: ChangeProblem,
    /// For the human, in English.
    pub reason: String,
    /// What the human has seen otherwise, if that is the reason.
    #[serde(default)]
    pub now: Option<Map<String, Value>>,
    /// The fields that are missing in `now`, because they are too long for the answer. The next
    /// copy has them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
    /// As [`Changed::last_entry`], for an item that is otherwise than the human has seen it.
    #[serde(
        default,
        deserialize_with = "if_known",
        skip_serializing_if = "Option::is_none"
    )]
    pub last_entry: Option<i64>,
}

impl NotChanged {
    pub fn new(code: ChangeProblem, reason: impl Into<String>) -> Self {
        Self {
            code,
            reason: reason.into(),
            now: None,
            left_out: Vec::new(),
            last_entry: None,
        }
    }

    /// The board has changed since the human looked at it. The fields of `now` are those of `seen`.
    pub fn stale(reason: impl Into<String>, now: Map<String, Value>) -> Self {
        Self {
            now: Some(now),
            ..Self::new(ChangeProblem::Stale, reason)
        }
    }
}

/// What the protocol has a code for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeProblem {
    /// The settings of the Main Machine do not let that Machine change the board.
    NotAllowed,
    /// The human has seen something else than what is there now.
    Stale,
    /// The rules do not allow it, on the Main Machine either.
    Refused,
    NoItem,
    NoBoard,
    /// This version does not know what is asked for.
    NotSupported,
    /// Something else, which the reason says. So it is for what only a later version knows.
    #[serde(other)]
    Failed,
}

impl SeenReport {
    /// What is different `now`. Empty if nothing is.
    pub fn stale(&self, now: &Self) -> Map<String, Value> {
        let mut differs = Map::new();
        if self.status != now.status {
            differs.insert("status".to_string(), json!(now.status));
        }
        if self.since != now.since {
            differs.insert("since".to_string(), json!(now.since));
        }
        if self.reported_at != now.reported_at {
            differs.insert("reported_at".to_string(), json!(now.reported_at));
        }
        differs
    }
}

/// What an `item` has now in the fields in which it is neither as `seen` nor as the `edit` wants
/// it. Empty if the edit replaces only what its human knows of.
pub fn edited_meanwhile(item: &Item, edit: &ItemEdit, seen: &ItemEdit) -> Map<String, Value> {
    let now = ItemEdit::of(item).trimmed();
    let still_to_do = edit.clone().without(&now).fields();
    let changed = now.without(&seen.clone().trimmed());
    // All of its fields can be written.
    let changed = serde_json::to_value(changed).unwrap_or_default();
    let Value::Object(mut changed) = changed else {
        return Map::new();
    };
    changed.retain(|field, _| still_to_do.contains(&field.as_str()));
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Difficulty, ItemKind};

    const EXPIRES_AT: &str = "2026-12-28T23:10:30Z";

    fn request(key: Option<&str>, action: &str, args: Value, seen: Value) -> ChangeRequest {
        let mut payload = json!({
            "format": 1, "machine": "macbook-pro", "expires_at": EXPIRES_AT,
            "action": action, "args": args, "seen": seen
        });
        if let Some(key) = key {
            payload["key"] = json!(key);
        }
        ChangeRequest {
            id: "6f1f7c1e-0000-4000-8000-000000000008".to_string(),
            board: "b_1".to_string(),
            from: "m_2".to_string(),
            payload: serde_json::from_value(payload).expect("understood"),
        }
    }

    fn action(action: &str, args: Value, seen: Value) -> Result<ChangeAction, Unfit> {
        let key = (action != "create").then_some("S-12");
        request(key, action, args, seen).payload.action()
    }

    fn review() -> Value {
        let at = "2026-12-28T22:47:03Z";
        json!({ "status": "review", "since": at, "reported_at": at })
    }

    fn seen_review() -> SeenReport {
        let at = Some("2026-12-28T22:47:03Z".to_string());
        SeenReport {
            status: Status::Review,
            since: at.clone(),
            reported_at: at,
        }
    }

    /// The examples of the protocol.
    #[test]
    fn every_action_of_the_protocol_is_understood() {
        use ChangeAction as Action;
        let text = |text: &str| text.to_string();
        let sprint = || json!({ "sprint": "m3-login" });
        let is = |status: &str| json!({ "status": status });
        for (name, args, seen, expected) in [
            ("accept", json!({}), review(), Action::Accept(seen_review())),
            (
                "rework",
                json!({ "reason": "60 秒内仍能重复发送" }),
                review(),
                Action::Rework {
                    reason: text("60 秒内仍能重复发送"),
                    seen: seen_review(),
                },
            ),
            (
                "move",
                json!({ "to": "ready" }),
                is("backlog"),
                Action::Move {
                    to: Status::Ready,
                    seen: Status::Backlog,
                },
            ),
            (
                "block",
                json!({ "reason": "缺少测试账号" }),
                is("in_progress"),
                Action::Block {
                    reason: Some(text("缺少测试账号")),
                    seen: Status::InProgress,
                },
            ),
            (
                "unblock",
                json!({ "reason": null }),
                is("blocked"),
                Action::Unblock {
                    reason: None,
                    seen: Status::Blocked,
                },
            ),
            (
                "add_to_sprint",
                sprint(),
                is("backlog"),
                Action::AddToSprint {
                    sprint: text("m3-login"),
                    seen: Status::Backlog,
                },
            ),
            (
                "remove_from_sprint",
                sprint(),
                is("ready"),
                Action::RemoveFromSprint {
                    sprint: text("m3-login"),
                    seen: Status::Ready,
                },
            ),
            (
                "rank",
                json!({ "before": "S-9" }),
                is("backlog"),
                Action::Rank {
                    place: Place::Before(text("S-9")),
                    seen: Status::Backlog,
                },
            ),
            (
                "archive",
                json!({}),
                is("done"),
                Action::Archive { seen: Status::Done },
            ),
            (
                "unarchive",
                json!({}),
                is("done"),
                Action::Unarchive { seen: Status::Done },
            ),
            (
                "add_dependency",
                json!({ "on": "S-11" }),
                is("ready"),
                Action::AddDependency {
                    on: text("S-11"),
                    seen: Status::Ready,
                },
            ),
            (
                "remove_dependency",
                json!({ "on": "S-11" }),
                is("ready"),
                Action::RemoveDependency {
                    on: text("S-11"),
                    seen: Status::Ready,
                },
            ),
        ] {
            let written = written(&expected);
            assert_eq!(written["action"], name);
            assert_eq!(
                (&written["args"], &written["seen"]),
                (&args, &seen),
                "{name}"
            );
            assert_eq!(action(name, args, seen), Ok(expected), "{name}");
        }

        let edited = action(
            "edit",
            json!({ "fields": {
                "title": "登录支持短信和邮件验证码", "points": null,
                "acceptance": " - 收到验证码后能登录\n"
            } }),
            json!({ "title": "登录支持短信验证码", "points": 3, "acceptance": null }),
        );
        let edit = ItemEdit {
            title: Some(text("登录支持短信和邮件验证码")),
            points: Some(None),
            acceptance: Some(Some(text("- 收到验证码后能登录"))),
            ..ItemEdit::default()
        };
        let seen = ItemEdit {
            title: Some(text("登录支持短信验证码")),
            points: Some(Some(3)),
            acceptance: Some(None),
            ..ItemEdit::default()
        };
        let (edit, seen) = (Box::new(edit), Box::new(seen));
        let edits = Action::Edit { edit, seen };
        assert_eq!(read_again(&edits).as_ref(), Ok(&edits));
        assert_eq!(edited, Ok(edits));

        let created = action(
            "create",
            json!({ "sprint": "m3-login", "fields": {
                "title": "验证码错误时说明还能试几次", "kind": "story", "priority": 2,
                "difficulty": "hard", "labels": ["web", " "]
            } }),
            json!({}),
        );
        let new = Box::new(ItemEdit {
            title: Some(text("验证码错误时说明还能试几次")),
            kind: Some(ItemKind::Story),
            priority: Some(2),
            difficulty: Some(Some(Difficulty::Hard)),
            labels: Some(vec![text("web")]),
            ..ItemEdit::default()
        });
        let sprint = Some(text("m3-login"));
        let creates = Action::Create { sprint, new };
        assert_eq!(read_again(&creates).as_ref(), Ok(&creates));
        assert_eq!(created, Ok(creates));
    }

    /// The message with which another Machine asks for it.
    fn written(action: &ChangeAction) -> Value {
        let key = (!matches!(action, ChangeAction::Create { .. })).then_some("S-12");
        let expires_at = EXPIRES_AT.parse().expect("time");
        let written = action.payload(key, "macbook-pro", expires_at);
        let written = written.expect("json");
        assert_eq!(written.get("key"), key.map(Value::from).as_ref());
        for (field, expected) in [
            ("format", json!(1)),
            ("machine", json!("macbook-pro")),
            ("expires_at", json!(EXPIRES_AT)),
        ] {
            assert_eq!(written[field], expected);
        }
        written
    }

    fn read_again(action: &ChangeAction) -> Result<ChangeAction, Unfit> {
        let payload: ChangePayload = serde_json::from_value(written(action)).expect("understood");
        payload.action()
    }

    /// Those of the protocol, and what only a later version says.
    #[test]
    fn answers_are_understood_even_if_they_say_something_new() {
        let changed = |next: Value| {
            let answer = json!({
                "format": 1, "key": "S-12", "message": "1", "status": "review", "next": next,
                "last_entry": 4182, "notes": ["one remark"]
            });
            ChangeAnswer::read(CHANGED, &answer)
        };
        for (next, expected) in [
            (json!("checking"), Some(NextStep::Checking)),
            (json!("returning"), Some(NextStep::Returning)),
            (json!("celebrating"), None),
            (json!(null), None),
        ] {
            let answer = ChangeAnswer::Changed(Changed {
                key: "S-12".to_string(),
                status: Status::Review,
                last_entry: Some(4182),
                next: expected,
                notes: vec!["one remark".to_string()],
            });
            assert_eq!(changed(next), Some(answer));
        }
        let not_changed = |answer: Value| ChangeAnswer::read(NOT_CHANGED, &answer);
        for (code, expected) in [
            ("stale", ChangeProblem::Stale),
            ("not_allowed", ChangeProblem::NotAllowed),
            ("failed", ChangeProblem::Failed),
            ("on_holiday", ChangeProblem::Failed),
        ] {
            let answer =
                json!({ "code": code, "reason": "not today", "now": { "status": "ready" } });
            let now = answer["now"].as_object().cloned();
            let reason = "not today".to_string();
            let expected = NotChanged {
                code: expected,
                reason,
                now,
                left_out: Vec::new(),
                last_entry: None,
            };
            assert_eq!(
                not_changed(answer),
                Some(ChangeAnswer::NotChanged(expected))
            );
        }
        assert_eq!(not_changed(json!({ "code": "stale" })), None);
        let too_long = json!({ "code": "stale", "reason": "-", "now": {}, "left_out": ["title"] });
        let Some(ChangeAnswer::NotChanged(answer)) = not_changed(too_long) else {
            panic!("an answer");
        };
        assert_eq!(answer.left_out, ["title"]);

        // An older version says none, and this one does not understand every one.
        for (last_entry, expected) in [
            (json!(4183), Some(4183)),
            (json!("the last"), None),
            (json!(null), None),
        ] {
            let stale = json!({ "code": "stale", "reason": "-", "last_entry": last_entry });
            let Some(ChangeAnswer::NotChanged(answer)) = not_changed(stale) else {
                panic!("an answer");
            };
            assert_eq!(answer.last_entry, expected);
        }
    }

    /// Less would be done or checked than the human expects.
    #[test]
    fn what_this_version_does_not_know_is_not_ignored() {
        let ready = || json!({ "status": "ready" });
        for (name, args, seen, expected) in [
            ("transfer", json!({}), ready(), "the action \"transfer\""),
            ("accept", json!({ "force": true }), review(), "`force`"),
            ("accept", json!([]), review(), "args of the action"),
            ("accept", json!({}), ready(), "missing field `since`"),
            ("rework", json!({}), review(), "missing field `reason`"),
            ("move", json!({ "to": "paused" }), ready(), "`paused`"),
            (
                "move",
                json!({ "to": "ready" }),
                json!({ "status": "ready", "column": "blocked" }),
                "seen of the action \"move\": unknown field `column`",
            ),
            ("block", json!({}), ready(), "missing field `reason`"),
            ("rank", json!({}), ready(), "args of the action \"rank\""),
            (
                "rank",
                json!({ "before": "S-1", "after": "S-2" }),
                ready(),
                "args of the action \"rank\"",
            ),
            ("edit", json!({ "fields": {} }), json!({}), "no field"),
            (
                "edit",
                json!({ "fields": { "parent": "S-1" } }),
                json!({ "parent": null }),
                "`parent`",
            ),
            (
                "edit",
                json!({ "fields": { "base_branch": "main" } }),
                json!({ "base_branch": null }),
                "`base_branch`",
            ),
            (
                "edit",
                json!({ "fields": { "title": "a" } }),
                json!({ "priority": 1 }),
                "the same fields",
            ),
            (
                "edit",
                json!({ "fields": { "title": null } }),
                json!({ "title": "a" }),
                "null",
            ),
            (
                "create",
                json!({ "fields": { "title": "a" } }),
                json!({}),
                "missing field `sprint`",
            ),
            (
                "create",
                json!({ "sprint": null, "fields": { "priority": 1 } }),
                json!({}),
                "missing field `title`",
            ),
        ] {
            let Err(Unfit::Unknown(why)) = action(name, args.clone(), seen) else {
                panic!("{name} {args} was understood");
            };
            assert!(why.contains(expected), "{why}");
        }

        let without_key = request(None, "archive", json!({}), ready());
        assert!(matches!(
            without_key.payload.action(),
            Err(Unfit::Unknown(_))
        ));
        let new = json!({ "sprint": null, "fields": { "title": "a" } });
        let with_key = request(Some("S-1"), "create", new, json!({}));
        assert!(matches!(with_key.payload.action(), Err(Unfit::Unknown(_))));
    }

    #[test]
    fn a_value_that_no_item_can_have_is_wrong() {
        let edit = |field: &str, value: Value| {
            action(
                "edit",
                json!({ "fields": { field: value } }),
                json!({ field: 1 }),
            )
        };
        let ready = json!({ "status": "ready" });
        for (result, expected) in [
            (edit("priority", json!(9)), "priority must be"),
            (edit("points", json!(-1)), "points must be"),
            (edit("points", json!(101)), "points must be"),
            (edit("spent_minutes", json!(-5)), "spent_minutes must be"),
            (
                action(
                    "edit",
                    json!({ "fields": { "title": "a\nb" } }),
                    json!({ "title": "a" }),
                ),
                "one line",
            ),
            (
                action("move", json!({ "to": "done" }), ready.clone()),
                "accepted",
            ),
            (action("move", json!({ "to": "blocked" }), ready), "blocked"),
            (
                action("rework", json!({ "reason": " \n" }), review()),
                "must not be empty",
            ),
        ] {
            let Err(Unfit::Wrong(why)) = result else {
                panic!("{result:?}");
            };
            assert!(why.contains(expected), "{why}");
        }
    }

    /// The examples of the protocol.
    #[test]
    fn the_answers_are_those_of_the_protocol() {
        let request = request(Some("S-12"), "accept", json!({}), review());
        let changed = ChangeAnswer::Changed(Changed {
            key: "S-12".to_string(),
            status: Status::Review,
            last_entry: Some(4182),
            next: Some(NextStep::Checking),
            notes: Vec::new(),
        });
        let expected = json!({
            "format": 1, "key": "S-12", "message": "6f1f7c1e-0000-4000-8000-000000000008",
            "status": "review", "last_entry": 4182, "next": "checking", "notes": []
        });
        assert_eq!(request.answer(&changed), (CHANGED, expected));

        let refused = NotChanged::new(ChangeProblem::Refused, "S-12 is blocked by S-11");
        let expected = json!({
            "format": 1, "key": "S-12", "message": "6f1f7c1e-0000-4000-8000-000000000008",
            "code": "refused", "reason": "S-12 is blocked by S-11"
        });
        let refused = ChangeAnswer::NotChanged(refused);
        assert_eq!(request.answer(&refused), (NOT_CHANGED, expected));

        let reported_at = "2026-12-28T23:09:41Z";
        let now = SeenReport {
            reported_at: Some(reported_at.to_string()),
            ..seen_review()
        };
        let why = format!("S-12 was reported again at {reported_at}");
        let stale = NotChanged {
            last_entry: Some(4183),
            ..NotChanged::stale(why.clone(), seen_review().stale(&now))
        };
        let expected = json!({
            "format": 1, "key": "S-12", "message": "6f1f7c1e-0000-4000-8000-000000000008",
            "code": "stale", "reason": why, "now": { "reported_at": reported_at },
            "last_entry": 4183
        });
        let stale = ChangeAnswer::NotChanged(stale);
        assert_eq!(request.answer(&stale), (NOT_CHANGED, expected));
    }

    #[test]
    fn a_text_that_does_not_fit_into_an_answer_is_left_out() {
        let request = request(Some("S-12"), "edit", json!({}), json!({}));
        let answer = |description: usize, acceptance: usize| {
            let text = |length: usize| json!("字".repeat(length / 3));
            let now = Map::from_iter([
                ("title".to_string(), json!("a")),
                ("description".to_string(), text(description)),
                ("acceptance".to_string(), text(acceptance)),
            ]);
            let stale = NotChanged {
                last_entry: Some(i64::MAX),
                ..NotChanged::stale("changed", now)
            };
            let (_, payload) = request.answer(&ChangeAnswer::NotChanged(stale));
            assert!(payload.to_string().len() <= LARGEST_PAYLOAD);
            assert_eq!(payload["now"]["title"], "a");
            payload["left_out"].clone()
        };
        let most = LARGEST_PAYLOAD;
        assert_eq!(answer(1000, 1000), Value::Null);
        assert_eq!(answer(most, 1000), json!(["description"]));
        assert_eq!(answer(most, most), json!(["description", "acceptance"]));
    }
}
