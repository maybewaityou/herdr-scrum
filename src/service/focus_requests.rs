//! What other Machines ask of this computer: that Herdr shows the agent of an item.
//!
//! Every step calls [`begin`]. If the agent is on another Machine, the Main Machine passes the
//! request on there. Otherwise a process of its own has Herdr move the focus with [`show`], because
//! Herdr can take a while, and other messages must not wait for that.
//!
//! The focus moves only while the request is valid, and once at most: whoever moves it has taken
//! the request out of the database before. A focus that moves later than that would only disturb a
//! human who does something else by then.

use anyhow::Context;
use jiff::{SignedDuration, Timestamp};

use super::auto_review::tab::Alive;
use super::boot::waiting_agent;
use super::focus::FocusError;
use super::live_connection;
use crate::config::session_name;
use crate::domain::dispatch::Dispatch;
use crate::domain::facilitator::format_lasted;
use crate::domain::{FocusProblem, FocusRequest, HubLink, Item, NotFocused, Presence, Status};
use crate::herdr::{Herdr, HerdrError};
use crate::store::{FocusedDispatch, Store, StoreError};

/// The lock of the process that moves the focus.
const LOCK: &str = "focus";

/// Do what needs no Herdr for the requests that have arrived, and have another process do the
/// rest. What cannot be read or written now can be at the next step, if it is not too late then.
pub(super) fn begin(store: &mut Store) {
    let mut to_show = store.focus_requests().unwrap_or_default();
    to_show.retain(|request| look_into(store, request).is_ok_and(|item| item.is_some()));
    if to_show.is_empty() || Alive::is_held(store, LOCK) {
        return;
    }
    if let Err(error) = start(store) {
        let why = NotFocused::new(FocusProblem::Failed, format!("{error:#}"));
        for request in to_show {
            let _ = answer(store, &request, Machine::This, Some(&why));
        }
    }
}

/// Have another process call [`show`]. It goes on when this one ends, as the Background Timer does
/// after each step.
#[cfg(not(test))]
fn start(_store: &mut Store) -> anyhow::Result<()> {
    Ok(crate::process::begin_apart(&["hub", "show-agent"])?)
}

/// The test binary would run all tests once more.
#[cfg(test)]
fn start(store: &mut Store) -> anyhow::Result<()> {
    show(store)
}

/// Move the focus to the agents that others have asked for, one after the other. If another
/// process does that already, this one has nothing to do.
pub fn show(store: &mut Store) -> anyhow::Result<()> {
    loop {
        let alive = Alive::hold_in_turn(store, LOCK).context("lock the requests for a focus")?;
        let Some(alive) = alive else {
            return Ok(());
        };
        while let Some(request) = store.focus_requests()?.into_iter().next() {
            if let Some(shown) = look_into(store, &request)? {
                show_one(store, &request, &shown)?;
            }
            live_connection::wake(store);
        }
        drop(alive);
        // Whoever has recorded another one since then has left it to this process.
        if store.focus_requests()?.is_empty() {
            return Ok(());
        }
    }
}

/// An item whose agent is to be shown here.
struct Shown {
    item: Item,
    /// A name, or the pane the agent is in.
    agent: Option<String>,
    /// The socket of the Herdr session that it is in, if that is another one.
    elsewhere: Option<String>,
    /// The Main Machine has dispatched it to this computer.
    is_dispatched: bool,
    /// Another agent is about to start for it.
    is_returned: bool,
}

/// Which Machine an answer is about.
enum Machine<'a> {
    This,
    Other(&'a str),
    /// The item is at none.
    None,
}

/// Find out whose agent a request is about. If it is not for this computer to show it, that is
/// done here as well, and there is nothing left to do.
fn look_into(store: &mut Store, request: &FocusRequest) -> Result<Option<Shown>, FocusError> {
    if !request.is_valid(store.hub_time()?) {
        store.in_one_transaction(|handling| handling.take_focus_request(request))?;
        return Ok(None);
    }
    let shared = store.shared_boards()?;
    let shared = shared.iter().find(|shared| shared.hub_id == request.board);
    let (item, is_returned) = match shared {
        Some(shared) => {
            let Some(item) = store.get_item(shared.board_id, &request.key)? else {
                let why = format!("{} is not on the board any more", request.key);
                let why = NotFocused::new(FocusProblem::Ended, why);
                answer(store, request, Machine::None, Some(&why))?;
                return Ok(None);
            };
            (item, false)
        }
        None => match store.focused_dispatch(request)? {
            FocusedDispatch::Item { item, is_returned } => (*item, is_returned),
            FocusedDispatch::NotStarted => {
                let why = format!("this computer has not begun to prepare {}", request.key);
                let why = NotFocused::new(FocusProblem::NotStarted, why);
                answer(store, request, Machine::This, Some(&why))?;
                return Ok(None);
            }
            FocusedDispatch::Ended => {
                let why = format!("{} is not worked on there any more", request.key);
                let why = NotFocused::new(FocusProblem::Ended, why);
                answer(store, request, Machine::This, Some(&why))?;
                return Ok(None);
            }
        },
    };
    Ok(match whereabouts(store, &item)? {
        Whereabouts::Here { agent, elsewhere } => Some(Shown {
            item,
            agent,
            elsewhere,
            is_dispatched: shared.is_none(),
            is_returned,
        }),
        Whereabouts::At(dispatch) => {
            pass_on(store, request, &dispatch)?;
            None
        }
    })
}

enum Whereabouts {
    Here {
        agent: Option<String>,
        elsewhere: Option<String>,
    },
    At(Dispatch),
}

// TODO(S-194): replace by `Seat::of` once that is on main.
fn whereabouts(store: &Store, item: &Item) -> Result<Whereabouts, FocusError> {
    use crate::domain::{AgentRole, ItemFinalize, ItemReview};
    let waiting = item.agent_wait().map(|wait| wait.role);
    let is_wanted = |role| waiting.is_none_or(|waiting| waiting == role);
    let finalize = store.current_finalize(item.id)?;
    let finalize = finalize.filter(|_| is_wanted(AgentRole::Finalizer));
    if let Some(finalize) = finalize.filter(ItemFinalize::is_pending) {
        return Ok(Whereabouts::Here {
            agent: Some(finalize.agent),
            elsewhere: store.other_session_of_finalize(finalize.id)?,
        });
    }
    let review = store.current_review(item.id)?;
    let review = review.filter(|_| is_wanted(AgentRole::Reviewer));
    if let Some(review) = review.filter(ItemReview::is_pending) {
        return Ok(Whereabouts::Here {
            agent: Some(review.reviewer_agent),
            elsewhere: store.other_session_of_review(review.id)?,
        });
    }
    if let Some(dispatch) = store.open_dispatch(item.id)? {
        return Ok(Whereabouts::At(dispatch));
    }
    Ok(Whereabouts::Here {
        agent: item.agent_name.clone().or_else(|| item.pane_id.clone()),
        elsewhere: store.other_session_of_item(item.id)?,
    })
}

/// Ask the Machine that works on the item, for as long as the first request is valid. Machines
/// that have joined a board can only send messages to its Main Machine.
fn pass_on(
    store: &mut Store,
    request: &FocusRequest,
    dispatch: &Dispatch,
) -> Result<(), StoreError> {
    let hub: Option<HubLink> = store.hub()?;
    let presence = hub.map(|hub| hub.presence(&dispatch.machine, Timestamp::now()));
    // The one that asks may see an old copy of the board. It has just been heard from.
    let is_asking = dispatch.machine_id == request.from;
    if let Some(Presence::Offline(lasted)) = presence.filter(|_| !is_asking) {
        let why = is_offline(&dispatch.machine, lasted);
        return answer(
            store,
            request,
            Machine::Other(&dispatch.machine),
            Some(&why),
        );
    }
    store.in_one_transaction(|handling| {
        if handling.take_focus_request(request)? {
            let about = (request.key.as_str(), Some(dispatch.id.as_str()));
            let (board, until) = (&request.board, request.expires_at);
            handling.ask_for_focus(board, &dispatch.machine_id, about, until, Some(request))?;
        }
        Ok(())
    })
}

fn is_offline(machine: &str, lasted: SignedDuration) -> NotFocused {
    let lasted = format_lasted(lasted);
    let why = format!("{machine} has been offline for {lasted}");
    NotFocused::new(FocusProblem::Offline, why)
}

fn show_one(store: &mut Store, request: &FocusRequest, shown: &Shown) -> anyhow::Result<()> {
    if !store.in_one_transaction(|handling| handling.take_focus_request(request))? {
        return Ok(());
    }
    let (machine, why) = match move_focus(store, request, shown) {
        Ok(Moved::TooLate) => return Ok(()),
        Ok(Moved::ToAgent) => (Machine::This, None),
        Ok(Moved::Not(machine, why)) => (machine, Some(why)),
        Err(error) => {
            let why = NotFocused::new(FocusProblem::Failed, format!("{error:#}"));
            (Machine::This, Some(why))
        }
    };
    let name = this_or(store, machine)?;
    store.in_one_transaction(|handling| {
        handling.answer_focus_request(request, name.as_deref(), why.as_ref())
    })?;
    Ok(())
}

enum Moved {
    ToAgent,
    Not(Machine<'static>, NotFocused),
    /// The request was valid when somebody began with it, and is not any more.
    TooLate,
}

/// Nothing but the agent gets the focus. Its tab or worktree, which `f` shows here if the agent has
/// exited, would not be what the other Machine tells its human.
fn move_focus(store: &Store, request: &FocusRequest, shown: &Shown) -> anyhow::Result<Moved> {
    let item = &shown.item;
    let board = store.board_by_id(item.board_id)?;
    let board = board.context("the board of the item is gone")?;
    let mut herdr = Herdr::new();
    // Nothing goes on before that one has an answer.
    let waiting = waiting_agent(&herdr, &board, item).and_then(|agent| agent.name);
    let agent = match (waiting, &shown.elsewhere) {
        (Some(waiting), _) => Some(waiting),
        (None, elsewhere) => {
            if let Some(socket) = elsewhere {
                herdr = Herdr::in_session(socket);
            }
            shown.agent.clone()
        }
    };
    if !request.is_valid(store.hub_time()?) {
        return Ok(Moved::TooLate);
    }
    let result = agent.map(|agent| herdr.agent_focus(&agent));
    Ok(match result {
        Some(Ok(())) => Moved::ToAgent,
        Some(Err(error)) if !error.is_not_found() => {
            Moved::Not(Machine::This, not_moved(&error, shown))
        }
        _ => is_gone(shown),
    })
}

fn not_moved(error: &HerdrError, shown: &Shown) -> NotFocused {
    if !error.is_not_running() {
        return NotFocused::new(FocusProblem::Failed, error.reason());
    }
    match &shown.elsewhere {
        Some(socket) => {
            let session = session_name(socket);
            let why = format!("the Herdr session {session}, where the agent was, has ended");
            NotFocused::new(FocusProblem::AgentGone, why)
        }
        None => NotFocused::new(FocusProblem::NoSession, "Herdr is not running there"),
    }
}

/// There is no agent for the item, for a reason that depends on how far that has come.
fn is_gone(shown: &Shown) -> Moved {
    let key = &shown.item.key;
    let nowhere = match shown.is_dispatched {
        true => Machine::This,
        false => Machine::None,
    };
    let (machine, problem, why) = match shown.item.status {
        _ if shown.is_returned => {
            let why = format!("the agent for the rework of {key} has not started yet");
            (Machine::This, FocusProblem::NotStarted, why)
        }
        Status::Backlog | Status::Ready => {
            let why = format!("the agent of {key} has not started yet");
            (nowhere, FocusProblem::NotStarted, why)
        }
        Status::Done | Status::Cancelled => {
            let why = format!("{key} is not worked on any more");
            (nowhere, FocusProblem::Ended, why)
        }
        Status::InProgress | Status::Blocked | Status::Review => {
            let why = format!("the agent of {key} has exited");
            (Machine::This, FocusProblem::AgentGone, why)
        }
    };
    Moved::Not(machine, NotFocused::new(problem, why))
}

/// Answer a request, which is over with that. If somebody has taken it before, they answer.
fn answer(
    store: &mut Store,
    request: &FocusRequest,
    machine: Machine<'_>,
    not_focused: Option<&NotFocused>,
) -> Result<(), StoreError> {
    let name = this_or(store, machine)?;
    store.in_one_transaction(|handling| {
        if handling.take_focus_request(request)? {
            handling.answer_focus_request(request, name.as_deref(), not_focused)?;
        }
        Ok(())
    })
}

fn this_or(store: &Store, machine: Machine<'_>) -> Result<Option<String>, StoreError> {
    Ok(match machine {
        Machine::This => store.hub()?.map(|hub| hub.name),
        Machine::Other(name) => Some(name.to_string()),
        Machine::None => None,
    })
}
