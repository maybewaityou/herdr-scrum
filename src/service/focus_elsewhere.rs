//! Showing an agent that works on another Machine.
//!
//! Herdr can move its focus only on the Machine that it runs on. So this computer asks that one
//! through the Hub, and tells the human which Machine to select in Herdr. On a Joined Board it asks
//! the Main Machine, which knows where the agent is and passes that on.
//!
//! A human waits for this, so it has an effect for [`FOCUS_VALID_FOR`] only. What happens on the
//! other Machine is in [`super::focus_requests`].

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use anyhow::Context;
use jiff::{SignedDuration, Timestamp};
use serde::Serialize;

use super::focus::Nowhere;
use super::{hub, live_connection};
use crate::config::Config;
use crate::domain::facilitator::format_lasted;
use crate::domain::{
    ANSWER_MAY_TAKE, AskedFocus, AskedState, Board, FOCUS_VALID_FOR, FocusEnd, FocusProblem,
    JoinedBoard, Message, NotFocused, Presence,
};
use crate::store::{Store, StoreError};

/// How often to look for the answer.
const LOOK_EVERY: Duration = Duration::from_millis(100);

/// How often to ask the Hub when there is no Live Connection that does it.
const ASK_EVERY: Duration = Duration::from_secs(1);

/// The board on which the human has selected the item.
#[derive(Debug, Clone, Copy)]
pub enum SeenOn<'a> {
    /// This computer is its Main Machine.
    OwnBoard(&'a Board),
    /// The copy of a board of another Machine.
    Copy(&'a JoinedBoard),
}

/// A request that is on its way to another Machine. [`wait`] says how it ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asking {
    /// The id of the message.
    id: String,
    about: Elsewhere,
}

/// The agent that the human wants to see.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Elsewhere {
    /// What there is to say if nobody can be asked: on which Machine the agent is.
    nowhere: Nowhere,
    key: String,
    /// The Machine that it is on, as far as this computer knows.
    machine: String,
    agent: Option<String>,
    /// The Machine that is asked. For a third one that is the Main Machine.
    asked: String,
}

/// Herdr shows the agent on another Machine, where the human still has to go. As JSON, it looks like
/// a [`Focused`](super::focus::Focused) with one more place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "place", rename = "machine")]
pub struct ShownElsewhere {
    pub key: String,
    #[serde(rename = "target")]
    pub machine: String,
}

impl ShownElsewhere {
    pub fn message(&self) -> Message {
        Message::new(
            "{} shows the agent of {} now; select that machine in the sidebar of Herdr",
            [self.machine.clone(), self.key.clone()],
        )
    }
}

/// Why the human does not get to see the agent.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.message())]
pub struct NotShown {
    about: Elsewhere,
    why: Why,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Why {
    /// This computer has no connection to the Machine.
    CannotAsk,
    /// The Machine that would be asked is Offline.
    Offline(SignedDuration),
    /// The Hub has not taken the request in time.
    NotSent,
    /// The Machine that was asked has not picked it up in time.
    NotPickedUp {
        /// It has no Live Connection, so it looks for messages only once a minute.
        is_late: bool,
    },
    NoAnswer,
    /// The Hub does not take the request.
    Refused(String),
    /// The herdr-scrum of the Machine that was asked knows no such requests.
    TooOld,
    Answered(Option<String>, NotFocused),
}

impl Asking {
    /// What to tell the human until there is an answer.
    pub fn message(&self) -> Message {
        let Elsewhere { key, machine, .. } = &self.about;
        Message::new(
            "asking {} to show the agent of {}…",
            [machine.clone(), key.clone()],
        )
    }

    /// The id of the message.
    #[cfg(test)]
    pub fn id(&self) -> &str {
        &self.id
    }

    fn fails(&self, why: Why) -> NotShown {
        NotShown {
            about: self.about.clone(),
            why,
        }
    }
}

impl NotShown {
    /// Kept short: the TUI has one line for it.
    pub fn message(&self) -> Message {
        let Elsewhere {
            nowhere,
            key,
            machine,
            agent,
            asked,
        } = &self.about;
        let is_passed_on = asked != machine;
        let (key, machine, asked) = (key.clone(), machine.clone(), asked.clone());
        match &self.why {
            Why::CannotAsk => nowhere.message(),
            Why::Offline(lasted) if is_passed_on => Message::new(
                "the agent of {} is on {}; {}, which has to pass that on, has been offline for {}",
                [key, machine, asked, format_lasted(*lasted)],
            ),
            Why::Offline(lasted) => Message::new(
                "the agent of {} is on {}, which has been offline for {}",
                [key, machine, format_lasted(*lasted)],
            ),
            Why::NotSent => Message::new(
                "the agent of {} is on {}; the hub could not be reached in time to ask for it",
                [key, machine],
            ),
            Why::NotPickedUp { is_late: true } => Message::new(
                "the agent of {} is on {}; {} has no live connection and did not notice in time, \
                 so nothing has moved",
                [key, machine, asked],
            ),
            Why::NotPickedUp { is_late: false } => Message::new(
                "the agent of {} is on {}; {} did not react in time, so nothing has moved",
                [key, machine, asked],
            ),
            Why::NoAnswer => Message::new(
                "the agent of {} is on {}; no answer came from {}, where the focus may have moved",
                [key, machine, asked],
            ),
            Why::Refused(why) => Message::new(
                "the agent of {} is on {}; the hub does not ask {} for it: {}",
                [key, machine, asked, why.clone()],
            ),
            Why::TooOld if is_passed_on => Message::new(
                "the agent of {} is on {}; update herdr-scrum on {}, which is too old to pass \
                 that on",
                [key, machine, asked],
            ),
            Why::TooOld => is_too_old(key, machine, agent.clone()),
            Why::Answered(at, why) => {
                let machine = at.clone().unwrap_or(machine);
                match why.problem() {
                    Some(FocusProblem::NoSession) => Message::new(
                        "the agent of {} is on {}, where Herdr is not running",
                        [key, machine],
                    ),
                    Some(FocusProblem::AgentGone) => {
                        Message::new("the agent of {} on {} has exited", [key, machine])
                    }
                    Some(FocusProblem::NotStarted) if at.is_none() => {
                        Message::new("{} has not been started yet", [key])
                    }
                    Some(FocusProblem::NotStarted) => {
                        Message::new("the agent of {} on {} has not started yet", [key, machine])
                    }
                    Some(FocusProblem::Ended) => Message::new("nobody works on {} any more", [key]),
                    Some(FocusProblem::Offline) => {
                        Message::new("the agent of {} is on {}, which is offline", [key, machine])
                    }
                    Some(FocusProblem::TooOld) => is_too_old(key, machine, agent.clone()),
                    Some(FocusProblem::Failed) | None => Message::new(
                        "{} could not show the agent of {}: {}",
                        [machine, key, why.reason.clone()],
                    ),
                }
            }
        }
    }
}

fn is_too_old(key: String, machine: String, agent: Option<String>) -> Message {
    match agent {
        Some(agent) => Message::new(
            "the agent of {} is on {}; update herdr-scrum there, or run `herdr agent focus {}` \
             there",
            [key, machine, agent],
        ),
        None => Message::new(
            "the agent of {} is on {}; update herdr-scrum there to get to it from here",
            [key, machine],
        ),
    }
}

/// How long a request is valid. Integration tests make that short; only a debug build reads the
/// setting.
fn valid_for() -> SignedDuration {
    let test = std::env::var("HERDR_SCRUM_TEST_FOCUS_MS").ok();
    let test = test.filter(|_| cfg!(debug_assertions));
    let test = test.and_then(|ms| ms.parse().ok());
    test.map_or(FOCUS_VALID_FOR, SignedDuration::from_millis)
}

/// Ask for the agent that is on another Machine, as `nowhere` says. `store` is the database of this
/// computer, not a copy. The error is a [`NotShown`] if there is nobody to ask.
///
/// This does not wait for the other Machine.
pub fn ask(store: &mut Store, seen_on: SeenOn<'_>, nowhere: Nowhere) -> anyhow::Result<Asking> {
    let (key, machine, agent) = match &nowhere {
        Nowhere::AtMachine {
            key,
            machine,
            agent,
        } => (key.clone(), machine.clone(), agent.clone()),
        Nowhere::OnItsWay { key, machine } => (key.clone(), machine.clone(), None),
        _ => anyhow::bail!(nowhere.message().to_string()),
    };
    let request = whom_to_ask(store, seen_on, &key)?;
    let asked = match &request {
        Some(request) => request.name.clone(),
        None => machine.clone(),
    };
    let about = Elsewhere {
        nowhere,
        key,
        machine,
        agent,
        asked,
    };
    let fails = |why| {
        let about = about.clone();
        Err(NotShown { about, why }.into())
    };
    let hub = store.hub()?.filter(|hub| hub.stopped.is_none());
    let (Some(request), Some(hub)) = (request, hub) else {
        return fails(Why::CannotAsk);
    };
    match hub.presence(&request.name, Timestamp::now()) {
        Presence::Offline(lasted) => return fails(Why::Offline(lasted)),
        Presence::Here | Presence::NeverConnected | Presence::NotRegistered => {
            return fails(Why::CannotAsk);
        }
        // Whoever has not heard from the Hub lately finds out by asking.
        Presence::Online | Presence::Unknown => {}
    }
    let id = store.in_one_transaction(|handling| {
        let until = handling.hub_time()? + valid_for();
        let item = (about.key.as_str(), request.dispatch.as_deref());
        handling.ask_for_focus(&request.board, &request.machine, item, until, None)
    })?;
    live_connection::wake(store);
    Ok(Asking { id, about })
}

struct Request {
    /// What the Hub calls the board.
    board: String,
    /// The id of the Machine that is asked, and its name.
    machine: String,
    name: String,
    dispatch: Option<String>,
}

/// `None` if the board has nothing to do with the Hub any more, or the agent is not elsewhere.
fn whom_to_ask(
    store: &Store,
    seen_on: SeenOn<'_>,
    key: &str,
) -> Result<Option<Request>, StoreError> {
    let board = match seen_on {
        SeenOn::Copy(joined) => {
            return Ok(Some(Request {
                board: joined.hub_id.clone(),
                machine: joined.main_machine_id.clone(),
                name: joined.main_machine.clone(),
                dispatch: None,
            }));
        }
        SeenOn::OwnBoard(board) => board,
    };
    let Some(shared) = store.shared_board(board.id)? else {
        return Ok(None);
    };
    let item = store.get_item(board.id, key)?;
    let dispatch = item.map(|item| store.open_dispatch(item.id)).transpose()?;
    Ok(dispatch.flatten().map(|dispatch| Request {
        board: shared.hub_id,
        machine: dispatch.machine_id,
        name: dispatch.machine,
        dispatch: Some(dispatch.id),
    }))
}

/// Wait until the other Machine shows the agent, or until it is certain that it does not. The error
/// is a [`NotShown`] then. This takes no longer than the request is valid, and
/// [`ANSWER_MAY_TAKE`].
pub fn wait(store: &mut Store, config: &Config, asking: &Asking) -> anyhow::Result<ShownElsewhere> {
    let _steps = Steps::instead_of_live_connection(store, config);
    let mut is_stopped = false;
    loop {
        let asked = store.asked_focus(&asking.id)?;
        // Somebody has ended the connection, or the board is not shared any more.
        let asked = asked.with_context(|| asking.fails(Why::CannotAsk))?;
        if let Some(end) = end_of(store, asking, &asked)? {
            return Ok(end?);
        }
        let late = store.hub_time()?.duration_since(asked.expires_at);
        if !is_stopped && !late.is_negative() {
            // The step does the same and withdraws what the Hub has, but may be busy.
            store.stop_asking_for_focus(&asking.id)?;
            live_connection::wake(store);
            is_stopped = true;
            continue;
        }
        thread::sleep(LOOK_EVERY);
    }
}

/// How the request has ended. `None` if there can still be an answer.
fn end_of(
    store: &Store,
    asking: &Asking,
    asked: &AskedFocus,
) -> Result<Option<Result<ShownElsewhere, NotShown>>, StoreError> {
    let late = store.hub_time()?.duration_since(asked.expires_at);
    let why = match &asked.state {
        AskedState::Over(FocusEnd::Focused(machine)) => {
            return Ok(Some(Ok(ShownElsewhere {
                key: asking.about.key.clone(),
                machine: machine.clone(),
            })));
        }
        AskedState::Open | AskedState::Late if late < ANSWER_MAY_TAKE => return Ok(None),
        AskedState::Open | AskedState::Late => Why::NoAnswer,
        AskedState::Over(FocusEnd::NotFocused(at, why)) => Why::Answered(at.clone(), why.clone()),
        AskedState::Over(FocusEnd::NotUnderstood) => Why::TooOld,
        AskedState::Over(FocusEnd::NotSent) => Why::NotSent,
        AskedState::Over(FocusEnd::NotPickedUp) => {
            let hub = store.hub()?;
            let machine = hub
                .as_ref()
                .and_then(|hub| hub.machine(&asking.about.asked));
            Why::NotPickedUp {
                is_late: machine.is_some_and(|machine| machine.without_live_since.is_some()),
            }
        }
        AskedState::Over(FocusEnd::Refused(why)) => Why::Refused(why.clone()),
    };
    Ok(Some(Err(asking.fails(why))))
}

#[cfg(test)]
pub fn state_of(
    store: &Store,
    asking: &Asking,
) -> Result<Option<Result<ShownElsewhere, NotShown>>, StoreError> {
    match store.asked_focus(&asking.id)? {
        Some(asked) => end_of(store, asking, &asked),
        None => Ok(Some(Err(asking.fails(Why::CannotAsk)))),
    }
}

/// The steps that this process does while somebody waits, because no Live Connection does them.
struct Steps {
    is_over: Arc<AtomicBool>,
}

impl Steps {
    fn instead_of_live_connection(store: &Store, config: &Config) -> Self {
        let is_over = Arc::new(AtomicBool::new(false));
        if let Some(database) = store.path().map(PathBuf::from) {
            let (is_over, config) = (Arc::clone(&is_over), config.clone());
            // One step can take longer than anybody wants to wait. It goes on until its end, or
            // until that of this process, which harms nothing.
            thread::spawn(move || {
                while !is_over.load(Ordering::Relaxed) {
                    if !live_connection::runs(&database)
                        && let Ok(mut store) = Store::open(&database)
                    {
                        // Whoever waits hears that there was no answer.
                        let _ = hub::check_in(&mut store, &config);
                    }
                    thread::sleep(ASK_EVERY);
                }
            });
        }
        Self { is_over }
    }
}

impl Drop for Steps {
    fn drop(&mut self) {
        self.is_over.store(true, Ordering::Relaxed);
    }
}

/// What the Machines tell each other is in `messages/focus_tests.rs`.
#[cfg(test)]
mod tests {
    use super::*;

    /// Which Machine it is about, and what to do there, has to be in each of them.
    #[test]
    fn the_human_hears_where_the_agent_is_whatever_went_wrong() {
        let about = |asked: &str, agent: Option<&str>| Elsewhere {
            nowhere: Nowhere::OnItsWay {
                key: "S-12".to_string(),
                machine: "mini".to_string(),
            },
            key: "S-12".to_string(),
            machine: "mini".to_string(),
            agent: agent.map(str::to_string),
            asked: asked.to_string(),
        };
        let answered = |at: &str, code: &str, reason: &str| {
            let (code, reason) = (code.to_string(), reason.to_string());
            Why::Answered(Some(at.to_string()), NotFocused { code, reason })
        };
        let agent = Some("scrum-shop-s-12");
        for (asked, agent, why, expected) in [
            (
                "mini",
                agent,
                Why::CannotAsk,
                "S-12 has been dispatched to mini, where its agent has not started yet",
            ),
            (
                "mini",
                agent,
                Why::NotPickedUp { is_late: false },
                "the agent of S-12 is on mini; mini did not react in time, so nothing has moved",
            ),
            (
                "mac",
                agent,
                Why::NotPickedUp { is_late: true },
                "the agent of S-12 is on mini; mac has no live connection and did not notice in \
                 time, so nothing has moved",
            ),
            (
                "mini",
                None,
                Why::TooOld,
                "the agent of S-12 is on mini; update herdr-scrum there to get to it from here",
            ),
            (
                "mac",
                agent,
                Why::TooOld,
                "the agent of S-12 is on mini; update herdr-scrum on mac, which is too old to \
                 pass that on",
            ),
            (
                "mac",
                agent,
                answered("mini", "too_old", "herdr-scrum there is too old for that"),
                "the agent of S-12 is on mini; update herdr-scrum there, or run `herdr agent \
                 focus scrum-shop-s-12` there",
            ),
            (
                "mini",
                agent,
                answered("mini", "no_session", "Herdr is not running there"),
                "the agent of S-12 is on mini, where Herdr is not running",
            ),
            // From a later version. The copy here was old as well.
            (
                "mac",
                agent,
                answered("air", "do_not_disturb", "somebody is typing there"),
                "air could not show the agent of S-12: somebody is typing there",
            ),
        ] {
            let about = about(asked, agent);
            assert_eq!(NotShown { about, why }.to_string(), expected);
        }
    }

    #[test]
    fn success_is_one_more_place_in_the_json() {
        let shown = ShownElsewhere {
            key: "S-12".to_string(),
            machine: "mini".to_string(),
        };
        let expected = serde_json::json!({ "key": "S-12", "place": "machine", "target": "mini" });
        assert_eq!(serde_json::to_value(shown).expect("json"), expected);
    }
}
