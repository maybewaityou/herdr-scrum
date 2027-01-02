//! Changing a Joined Board: this computer asks its Main Machine to do it.
//!
//! Only the Main Machine changes a board. So what the human does here to a copy becomes a request,
//! which it carries out with [`super::changes`] if its settings allow that. Nothing shows as done
//! before there is an answer, and the item moves with the next copy.
//!
//! Only a human in front of the board may send one, so no command does (ADR 0008).
//!
//! A human waits for the answer, see [`super::awaited`]. Nothing is ever sent a second time: the
//! human looks at the board first and decides again.

use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context;
use jiff::{SignedDuration, Timestamp};
use serde_json::Value as Json;

use super::awaited::{self, Look, WithoutHub, can_be_answered, is_slow, valid_for};
use super::joined_boards::MayChange;
use super::live_connection::{self, LiveState};
use crate::config::Config;
use crate::domain::facilitator::format_lasted;
use crate::domain::{
    AskedChange, AskedState, ChangeAction, ChangeAnswer, ChangeEnd, ChangeProblem, Changed,
    JoinedBoard, Message, NextStep, NotChanged, Presence, Status, Value,
};
use crate::store::{Store, StoreError};

/// How long an answer that comes late is still of use. After that, the next copy has said more.
const LATE_FOR: Duration = Duration::from_secs(5 * 60);

const LOOK_LATE_EVERY: Duration = Duration::from_secs(1);

/// What the human wants the Main Machine to do.
#[derive(Debug, Clone, PartialEq)]
struct Wanted {
    /// `None` for an item that is to be created.
    key: Option<String>,
    action: ChangeAction,
    /// The name of the Main Machine.
    machine: String,
}

/// A request that is on its way. [`wait`] says how it ends.
#[derive(Debug, Clone, PartialEq)]
pub struct Asking {
    /// The id of the message.
    id: String,
    wanted: Wanted,
}

/// The Main Machine has done it, or has begun with it.
#[derive(Debug, Clone, PartialEq)]
pub struct Done {
    wanted: Wanted,
    changed: Changed,
}

/// Why it is not known to be done.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{}", self.message())]
pub struct NotDone {
    wanted: Wanted,
    why: Why,
}

#[derive(Debug, Clone, PartialEq)]
enum Why {
    /// This computer has no connection to the Main Machine.
    CannotAsk,
    /// It has not answered an earlier request about the same item.
    AlreadyAsked,
    /// The Main Machine is Offline.
    Offline(SignedDuration),
    /// The Hub could not be reached, so nothing was sent.
    HubAway,
    /// More than one message can have.
    TooLong(String),
    /// The Main Machine has not picked it up in time.
    NotPickedUp {
        /// It has no Live Connection, so it looks for messages only once a minute.
        is_late: bool,
    },
    /// It may have been done or not.
    NoAnswer,
    /// The Hub does not take the request.
    Refused(String),
    /// The herdr-scrum of the Main Machine knows no such requests.
    TooOld,
    Answered(NotChanged),
}

/// The name of a status, which the TUI translates.
fn status(status: Status) -> Value {
    Message::parts(status.label(), Vec::new()).into()
}

impl Wanted {
    /// What it is about.
    fn item(&self) -> Value {
        match &self.key {
            Some(key) => key.clone().into(),
            None => Message::parts("the new item", Vec::new()).into(),
        }
    }

    /// What is to be done with the item, in a few words.
    fn what(&self) -> Message {
        let (template, other) = match &self.action {
            ChangeAction::Accept(_) => ("accept {}", None),
            ChangeAction::Rework { .. } => ("return {}", None),
            ChangeAction::Move { to, .. } => ("move {} to {}", Some(status(*to))),
            ChangeAction::Block { .. } => ("block {}", None),
            ChangeAction::Unblock { .. } => ("unblock {}", None),
            ChangeAction::AddToSprint { sprint, .. } => {
                ("put {} into {}", Some(sprint.clone().into()))
            }
            ChangeAction::RemoveFromSprint { sprint, .. } => {
                ("take {} out of {}", Some(sprint.clone().into()))
            }
            ChangeAction::Rank { .. } => ("reorder {}", None),
            ChangeAction::Archive { .. } => ("archive {}", None),
            ChangeAction::Unarchive { .. } => ("restore {}", None),
            ChangeAction::Edit { .. } => ("edit {}", None),
            ChangeAction::Create { .. } => ("create {}", None),
            ChangeAction::AddDependency { on, .. } => {
                ("let {} depend on {}", Some(on.clone().into()))
            }
            ChangeAction::RemoveDependency { on, .. } => {
                ("let {} no longer depend on {}", Some(on.clone().into()))
            }
        };
        let values = [self.item()].into_iter().chain(other).collect();
        Message::parts(template, values)
    }

    fn fails(&self, why: Why) -> NotDone {
        NotDone {
            wanted: self.clone(),
            why,
        }
    }
}

impl Asking {
    /// What to tell the human until there is an answer.
    pub fn message(&self) -> Message {
        let machine = self.wanted.machine.clone().into();
        Message::parts("{}: sent to {}…", vec![self.wanted.what().into(), machine])
    }

    /// The id of the message.
    pub fn id(&self) -> &str {
        &self.id
    }

    fn ends(&self, end: ChangeEnd, hub_is_slow: bool) -> anyhow::Result<Done> {
        let why = match end {
            ChangeEnd::Answered(ChangeAnswer::Changed(changed)) => {
                return Ok(Done {
                    wanted: self.wanted.clone(),
                    changed,
                });
            }
            ChangeEnd::Answered(ChangeAnswer::NotChanged(why)) => Why::Answered(why),
            ChangeEnd::NotUnderstood => Why::TooOld,
            ChangeEnd::NotSent => Why::HubAway,
            ChangeEnd::NotPickedUp => Why::NotPickedUp {
                is_late: hub_is_slow,
            },
            ChangeEnd::Refused(why) => Why::Refused(why),
        };
        Err(self.wanted.fails(why).into())
    }
}

impl Done {
    /// What the board says on the Main Machine after the same, and what else there is to say, one
    /// sentence each.
    pub fn messages(&self) -> Vec<Message> {
        let key = self.changed.key.clone();
        let done = match (&self.wanted.action, self.changed.next) {
            (_, Some(NextStep::Checking)) => {
                Message::new("{} accepted; it is being checked", [key])
            }
            (_, Some(NextStep::Merging)) => Message::new("{} accepted; it is being merged", [key]),
            (ChangeAction::Accept(_), _) => Message::new("{} accepted as Done", [key]),
            (ChangeAction::Rework { .. }, _) => Message::new("{} returned for a Rework", [key]),
            (ChangeAction::Move { to, .. }, _) => {
                Message::parts("{} -> {}", vec![key.into(), status(*to)])
            }
            (ChangeAction::Block { .. }, _) => Message::new("{} blocked", [key]),
            (ChangeAction::Unblock { .. }, _) => Message::new("{} unblocked", [key]),
            (ChangeAction::AddToSprint { sprint, .. }, _) => {
                Message::new("{} planned into {}", [key, sprint.clone()])
            }
            (ChangeAction::RemoveFromSprint { .. }, _) => {
                Message::new("{} returned to backlog", [key])
            }
            (ChangeAction::Rank { .. }, _) => Message::new("{} moved", [key]),
            (ChangeAction::Archive { .. }, _) => {
                Message::new("archived {} item(s)", ["1".to_string()])
            }
            (ChangeAction::Unarchive { .. }, _) => {
                Message::new("restored {} item(s)", ["1".to_string()])
            }
            (ChangeAction::Edit { .. }, _) => Message::new("{} updated", [key]),
            (ChangeAction::Create { .. }, _) => Message::new("created {}", [key]),
            (ChangeAction::AddDependency { on, .. }, _) => {
                Message::new("{} now depends on {}", [key, on.clone()])
            }
            (ChangeAction::RemoveDependency { on, .. }, _) => {
                Message::new("{} no longer depends on {}", [key, on.clone()])
            }
        };
        let notes = self.changed.notes.iter().cloned();
        let notes = notes.map(|note| Message::parts("{}", vec![Value::Written(note)]));
        [done].into_iter().chain(notes).collect()
    }
}

impl NotDone {
    /// Kept short: the TUI has one line for it.
    pub fn message(&self) -> Message {
        let (item, machine) = (self.wanted.item(), Value::from(self.wanted.machine.clone()));
        match &self.why {
            Why::CannotAsk => Message::parts(
                "{} was not changed: this computer has no connection to {}",
                vec![item, machine],
            ),
            Why::AlreadyAsked => Message::parts(
                "{} was not changed again: {} has not answered yet",
                vec![item, machine],
            ),
            Why::Offline(lasted) => Message::parts(
                "{} was not changed: {} has been offline for {}",
                vec![item, machine, format_lasted(*lasted).into()],
            ),
            Why::HubAway => {
                Message::parts("{} was not changed: the hub cannot be reached", vec![item])
            }
            Why::TooLong(why) => Message::parts(
                "{} was not changed: {}",
                vec![item, Value::Written(why.clone())],
            ),
            Why::NotPickedUp { is_late: true } => Message::parts(
                "{} was not changed: {} has no live connection and did not notice in time",
                vec![item, machine],
            ),
            Why::NotPickedUp { is_late: false } => Message::parts(
                "{} was not changed: {} did not react in time",
                vec![item, machine],
            ),
            Why::NoAnswer => Message::parts(
                "no answer from {}: whether {} was changed shows in the next copy",
                vec![machine, item],
            ),
            Why::Refused(why) => Message::parts(
                "{} was not changed: the hub does not ask {}: {}",
                vec![item, machine, Value::Written(why.clone())],
            ),
            Why::TooOld => Message::parts(
                "{} was not changed: herdr-scrum on {} is too old; update it there",
                vec![item, machine],
            ),
            Why::Answered(why) => self.answered(why, item, machine),
        }
    }

    fn answered(&self, why: &NotChanged, item: Value, machine: Value) -> Message {
        let reason = Value::Written(why.reason.clone());
        match why.code {
            ChangeProblem::Stale => is_stale(why, item),
            ChangeProblem::NotAllowed => Message::parts(
                "{} was not changed: the settings of {} do not let this computer do that; set \
                 may_change = true there",
                vec![item, machine],
            ),
            ChangeProblem::NotSupported => Message::parts(
                "{} was not changed: herdr-scrum on {} is too old for that; update it there",
                vec![item, machine],
            ),
            // The same as on the Main Machine.
            ChangeProblem::Refused | ChangeProblem::NoItem | ChangeProblem::NoBoard => {
                Message::parts("{}", vec![reason])
            }
            ChangeProblem::Failed => Message::parts("{} was not changed: {}", vec![item, reason]),
        }
    }

    /// How this computer stands to the board from now on, if the Main Machine takes no changes
    /// from here at all.
    pub fn may_change_now(&self) -> Option<MayChange> {
        match &self.why {
            Why::TooOld => Some(MayChange::MainIsTooOld),
            Why::Answered(why) if why.code == ChangeProblem::NotAllowed => Some(MayChange::No),
            _ => None,
        }
    }

    /// Whether it may have been done all the same. [`wait_for_late_answer`] can still say so.
    pub fn is_unknown(&self) -> bool {
        self.why == Why::NoAnswer
    }
}

/// How the item is otherwise than the human has seen it.
fn is_stale(why: &NotChanged, item: Value) -> Message {
    let empty = serde_json::Map::new();
    let now = why.now.as_ref().unwrap_or(&empty);
    let text = |name: &str| now.get(name).and_then(Json::as_str);
    let is_status = |text: &str| serde_json::from_value::<Status>(Json::from(text)).ok();
    if now.get("archived") == Some(&Json::Bool(true)) {
        return Message::parts("nothing was changed: {} is archived now", vec![item]);
    }
    match (now.contains_key("sprint"), text("sprint")) {
        (true, Some(sprint)) => {
            let sprint = sprint.to_string();
            return Message::new("nothing was changed: the active sprint is {} now", [sprint]);
        }
        (true, None) => {
            let text = "nothing was changed: there is no active sprint any more";
            return Message::parts(text, Vec::new());
        }
        (false, _) => {}
    }
    if let Some(is_now) = text("status").and_then(is_status) {
        let values = vec![item, status(is_now)];
        return Message::parts("nothing was changed: {} is {} now", values);
    }
    match (now.contains_key("reported_at"), text("reported_at")) {
        (true, Some(_)) => {
            return Message::parts(
                "nothing was changed: {} was reported again; look at the new report first",
                vec![item],
            );
        }
        (true, None) => {
            let text = "nothing was changed: {} has no Completion Report any more";
            return Message::parts(text, vec![item]);
        }
        (false, _) => {}
    }
    if now.contains_key("since") {
        let text = "nothing was changed: {} came to Review again meanwhile";
        return Message::parts(text, vec![item]);
    }
    let reason = Value::Written(why.reason.clone());
    Message::parts("nothing was changed: {}", vec![reason])
}

/// Ask the Main Machine of a Joined Board to change the item `key`, or to create one. `store` is
/// the database of this computer, not a copy. The error is a [`NotDone`] if nothing was sent.
///
/// This does not wait for the other Machine.
pub fn ask(
    store: &mut Store,
    joined: &JoinedBoard,
    key: Option<&str>,
    action: ChangeAction,
) -> anyhow::Result<Asking> {
    let wanted = Wanted {
        key: key.map(ToString::to_string),
        action,
        machine: joined.main_machine.clone(),
    };
    let Some(hub) = store.hub()?.filter(|hub| hub.stopped.is_none()) else {
        return Err(wanted.fails(Why::CannotAsk).into());
    };
    if live_connection::status(store).state == LiveState::Disconnected {
        return Err(wanted.fails(Why::HubAway).into());
    }
    match hub.presence(&joined.main_machine, Timestamp::now()) {
        Presence::Offline(lasted) => return Err(wanted.fails(Why::Offline(lasted)).into()),
        Presence::Here | Presence::NeverConnected | Presence::NotRegistered => {
            return Err(wanted.fails(Why::CannotAsk).into());
        }
        // Whoever has not heard from the Hub lately finds out by asking.
        Presence::Online | Presence::Unknown => {}
    }
    let asked = store.in_one_transaction(|handling| {
        let until = handling.hub_time()? + valid_for();
        handling.ask_for_change(joined, key, &wanted.action, until)
    });
    let id = match asked {
        Ok(Some(id)) => id,
        Ok(None) => return Err(wanted.fails(Why::AlreadyAsked).into()),
        Err(error @ StoreError::MessageTooLong { .. }) => {
            return Err(wanted.fails(Why::TooLong(error.to_string())).into());
        }
        Err(error) => return Err(error.into()),
    };
    live_connection::wake(store);
    Ok(Asking { id, wanted })
}

/// Wait until the Main Machine has answered, or until it is certain that no answer comes in time.
/// The error is a [`NotDone`] then.
pub fn wait(store: &mut Store, config: &Config, asking: &Asking) -> anyhow::Result<Done> {
    let look = |store: &Store| {
        let asked = store.asked_change(&asking.id)?;
        // Somebody has ended the connection, or has left the board.
        let asked = asked.with_context(|| asking.wanted.fails(Why::CannotAsk))?;
        let until = asked.expires_at;
        Ok(match end_of(store, asking, asked)? {
            Some(end) => Look::Over(end),
            None => Look::Open(until),
        })
    };
    awaited::wait(store, config, &asking.id, WithoutHub::GiveUp, look)?
}

/// How the request has ended. `None` if there can still be an answer in time.
fn end_of(
    store: &Store,
    asking: &Asking,
    asked: AskedChange,
) -> Result<Option<anyhow::Result<Done>>, StoreError> {
    if can_be_answered(store, &asked.state, asked.expires_at)? {
        return Ok(None);
    }
    let AskedState::Over(end) = asked.state else {
        return Ok(Some(Err(asking.wanted.fails(Why::NoAnswer).into())));
    };
    let is_slow = is_slow(store.hub()?.as_ref(), &asking.wanted.machine);
    Ok(Some(asking.ends(end, is_slow)))
}

/// What the Main Machine says after all, if [`wait`] did not know whether it was done. This takes
/// some minutes if nothing comes. Whoever exchanges messages gets it, not this.
pub fn wait_for_late_answer(store: &Store, asking: &Asking) -> Option<anyhow::Result<Done>> {
    let begun = Instant::now();
    while begun.elapsed() < LATE_FOR {
        // If it cannot be read now, it can be the next time.
        let asked = store.asked_change(&asking.id).ok().flatten();
        if let Some(AskedState::Over(end)) = asked.map(|asked| asked.state) {
            return Some(asking.ends(end, false));
        }
        thread::sleep(LOOK_LATE_EVERY);
    }
    None
}

#[cfg(test)]
pub fn state_of(
    store: &Store,
    asking: &Asking,
) -> Result<Option<anyhow::Result<Done>>, StoreError> {
    match store.asked_change(&asking.id)? {
        Some(asked) => end_of(store, asking, asked),
        None => Ok(Some(Err(asking.wanted.fails(Why::CannotAsk).into()))),
    }
}

/// Every way in which a request can end, for the tests of what the board says then. All of them
/// are about S-12 on a board of `mac`.
#[cfg(test)]
pub mod samples {
    use super::*;
    use crate::domain::{Place, SeenReport};

    pub fn asking(action: ChangeAction) -> Asking {
        let is_new = matches!(action, ChangeAction::Create { .. });
        Asking {
            id: "msg_1".to_string(),
            wanted: Wanted {
                key: (!is_new).then(|| "S-12".to_string()),
                action,
                machine: "mac".to_string(),
            },
        }
    }

    /// One of each kind.
    pub fn actions() -> Vec<ChangeAction> {
        let report = SeenReport {
            status: Status::Review,
            since: None,
            reported_at: None,
        };
        let text = |text: &str| text.to_string();
        let seen = Status::InProgress;
        let edit = Box::<crate::domain::ItemEdit>::default;
        vec![
            ChangeAction::Accept(report.clone()),
            ChangeAction::Rework {
                reason: text("no"),
                seen: report,
            },
            ChangeAction::Move {
                to: Status::Review,
                seen,
            },
            ChangeAction::Block { reason: None, seen },
            ChangeAction::Unblock { reason: None, seen },
            ChangeAction::AddToSprint {
                sprint: text("m3"),
                seen,
            },
            ChangeAction::RemoveFromSprint {
                sprint: text("m3"),
                seen,
            },
            ChangeAction::Rank {
                place: Place::After(text("S-3")),
                seen,
            },
            ChangeAction::Archive { seen },
            ChangeAction::Unarchive { seen },
            ChangeAction::Edit {
                edit: edit(),
                seen: edit(),
            },
            ChangeAction::Create {
                sprint: None,
                new: edit(),
            },
            ChangeAction::AddDependency {
                on: text("S-3"),
                seen,
            },
            ChangeAction::RemoveDependency {
                on: text("S-3"),
                seen,
            },
        ]
    }

    pub fn done(action: ChangeAction, next: Option<NextStep>, notes: &[&str]) -> Done {
        Done {
            wanted: asking(action).wanted,
            changed: Changed {
                key: "S-12".to_string(),
                status: Status::Review,
                next,
                notes: notes.iter().map(ToString::to_string).collect(),
            },
        }
    }

    fn not_done(why: Why) -> NotDone {
        let wanted = asking(ChangeAction::Block {
            reason: None,
            seen: Status::InProgress,
        });
        wanted.wanted.fails(why)
    }

    pub fn no_answer() -> NotDone {
        not_done(Why::NoAnswer)
    }

    /// What the Main Machine has answered with this code. `now` is how the item is there.
    pub fn answered(code: ChangeProblem, reason: &str, now: Json) -> NotDone {
        let why = NotChanged {
            code,
            reason: reason.to_string(),
            now: now.as_object().cloned(),
        };
        not_done(Why::Answered(why))
    }

    /// What this computer finds out without an answer.
    pub fn unanswered() -> Vec<NotDone> {
        let whys = vec![
            Why::CannotAsk,
            Why::AlreadyAsked,
            Why::Offline(SignedDuration::from_hours(3)),
            Why::HubAway,
            Why::TooLong(StoreError::MessageTooLong { size: 300 }.to_string()),
            Why::NotPickedUp { is_late: true },
            Why::NotPickedUp { is_late: false },
            Why::NoAnswer,
            Why::Refused("it has left the board, or that is not shared any more".to_string()),
            Why::TooOld,
        ];
        whys.into_iter().map(not_done).collect()
    }
}
