//! What the human tells an agent on another Machine.
//!
//! The Main Machine writes the message `prompt`. The other one keeps the text when that arrives,
//! and a process of its own hands it to the agent, because Herdr can take a minute and a half
//! for that. Only if the agent does not get it, the Main Machine gets the answer
//! `not_delivered`.
//!
//! An agent gets each text once, and in the order in which they were written, wherever a process
//! is killed: one process at a time serves an item, and a [`PromptRecord`] next to the database
//! says what Herdr has done with the last text.

use anyhow::Context;
use jiff::Timestamp;

use crate::config::Config;
use crate::domain::facilitator::format_lasted;
use crate::domain::{
    HubLink, Incoming, Item, Message, NotDeliveredPayload, Outcome, Outgoing, PROMPT, Presence,
    PromptPayload, Undeliverable,
};
use crate::herdr::{Handover, Herdr, PromptRecord};
use crate::hub::HubError;
use crate::service::auto_review::tab::Alive;
use crate::service::live_connection;
use crate::service::notify::{Undelivered, announce};
use crate::service::prompt::{agent_of, preview};
use crate::service::refusal::Refusal;
use crate::store::{Handling, ReceivedPrompt, Store, StoreError};

/// What was written for an agent on another Machine, and is on its way there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassedOn {
    pub key: String,
    pub agent_name: Option<String>,
    pub machine: String,
    /// How the Machine is now.
    pub presence: Presence,
    pub chars: usize,
    pub preview: String,
}

impl PassedOn {
    pub fn message(&self) -> Message {
        let (machine, key) = (self.machine.clone(), self.key.clone());
        match self.presence {
            Presence::Online | Presence::Here => {
                Message::new("sent to {}, where the agent of {} works", [machine, key])
            }
            Presence::Offline(lasted) => Message::new(
                "sent to {}, which has been offline for {}; the agent of {} gets it once that \
                 machine is back",
                [machine, format_lasted(lasted), key],
            ),
            Presence::Unknown | Presence::NeverConnected | Presence::NotRegistered => Message::new(
                "kept for {}, where the agent of {} works; this computer has not heard from the \
                 hub lately, and sends it once it does",
                [machine, key],
            ),
        }
    }
}

/// Pass `text` on to the agent of an item that is at another Machine. This does not wait for
/// the Machine, which may be Offline.
pub(in crate::service) fn pass_on(
    store: &mut Store,
    item: &Item,
    text: &str,
) -> anyhow::Result<PassedOn> {
    let preview = preview(text);
    let dispatch = store.in_one_transaction(|handling| {
        // Whatever the caller has seen may have changed since.
        let dispatch = handling.open_dispatch(item.id)?;
        let dispatch = dispatch.filter(|dispatch| !dispatch.is_starting());
        if let Some(dispatch) = &dispatch {
            handling.send_prompt(item, dispatch, text, &preview)?;
        }
        Ok(dispatch)
    })?;
    let Some(dispatch) = dispatch else {
        let (key, machine) = (item.key.clone(), item.machine.clone().unwrap_or_default());
        return Err(Refusal::DispatchEnded { key, machine }.into());
    };
    live_connection::wake(store);
    // It is on its way whether or not this can be read.
    let hub: Option<HubLink> = store.hub().ok().flatten();
    let presence = hub.map(|hub| hub.presence(&dispatch.machine, Timestamp::now()));
    Ok(PassedOn {
        key: item.key.clone(),
        agent_name: item.agent_name.clone(),
        machine: dispatch.machine,
        presence: presence.unwrap_or(Presence::Unknown),
        chars: text.chars().count(),
        preview,
    })
}

/// The message `prompt` has arrived.
pub(super) fn received(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    let prompt = serde_json::from_value::<PromptPayload>(message.payload.clone());
    let Some(text) = prompt.ok().map(|prompt| prompt.text.trim().to_string()) else {
        return Ok(Outcome::NotUnderstood);
    };
    let Some(dispatch) = handling.current_received(message)? else {
        let why = "only the main machine of a board has messages for the agents of others";
        return Ok(Outcome::Ignored(why.to_string()));
    };
    // The Main Machine knows that the agent has started, so there is an item.
    let Some(item) = dispatch.item_id.filter(|_| !text.is_empty()) else {
        return Ok(Outcome::NotUnderstood);
    };
    handling.keep_prompt(&message.id, &dispatch, item, &text)?;
    Ok(Outcome::Done)
}

/// The message `not_delivered` has arrived.
pub(super) fn not_delivered(
    message: &Incoming,
    handling: &Handling<'_>,
) -> Result<Outcome, StoreError> {
    let answer = serde_json::from_value::<NotDeliveredPayload>(message.payload.clone());
    let Ok(answer) = answer else {
        return Ok(Outcome::NotUnderstood);
    };
    if !handling.is_main_machine(&message.board)? {
        let why = "this computer is not the main machine of the board";
        return Ok(Outcome::Ignored(why.to_string()));
    }
    let reason = Undeliverable::from_reason(&answer.reason);
    let recorded = handling.prompt_not_delivered(&answer.dispatch, &answer.message, &reason)?;
    Ok(match recorded {
        Some(note) => Outcome::Problem(format!(
            "the message to the agent of {}: {note}",
            answer.key
        )),
        None => Outcome::Ignored("it is about no message from here, or came before".to_string()),
    })
}

/// Another Machine does not know what a message means. If the human has written that for an
/// agent, they have to hear that it did not get there.
pub(super) fn not_understood(
    message: &Incoming,
    handling: &Handling<'_>,
) -> Result<(), StoreError> {
    let about = message.payload["message"].as_str();
    if let (Some(dispatch), Some(about)) = (message.dispatch(), about) {
        let why = "herdr-scrum there is too old for that".to_string();
        handling.prompt_not_delivered(dispatch, about, &Undeliverable::Other(why))?;
    }
    Ok(())
}

/// The Hub does not take a message, and nobody tries again. The same as with
/// [`not_understood`].
pub(super) fn refused(
    store: &mut Store,
    message: &Outgoing,
    error: &HubError,
) -> Result<(), StoreError> {
    let payload = serde_json::from_str::<PromptPayload>(&message.payload);
    let Some(prompt) = payload.ok().filter(|_| message.kind == PROMPT) else {
        return Ok(());
    };
    let reason = Undeliverable::from_reason(&match error {
        HubError::NotJoined => "it has left the board, or that is not shared any more".to_string(),
        error => error.to_string(),
    });
    store.in_one_transaction(|handling| {
        handling.prompt_not_delivered(&prompt.dispatch, &message.id, &reason)
    })?;
    Ok(())
}

/// Have what has arrived handed to the agents, and tell the human what one did not get. What
/// fails is done by the next step.
pub(super) fn begin_work(store: &mut Store, config: &Config) {
    for item in store.items_with_prompts().unwrap_or_default() {
        if !Alive::is_held(store, &lock_name(item)) {
            let _ = start(store, item);
        }
    }
    for shared in store.shared_boards().unwrap_or_default() {
        let is_news = store.unannounced_prompts(shared.board_id);
        if is_news.is_ok_and(|prompts| !prompts.is_empty())
            && let Ok(Some(board)) = store.board_by_id(shared.board_id)
        {
            // `hub status` and the history have it as well.
            let _ = announce(store, &board, config, Undelivered::Drop);
        }
    }
}

/// The lock of whoever hands something to the agent of an item.
fn lock_name(item: i64) -> String {
    format!("prompt-{item}")
}

/// Have another process call [`deliver_prompts`]. It goes on when this one ends, as the
/// Background Timer does after each step, and a board when its pane is closed.
#[cfg(not(test))]
fn start(_store: &mut Store, item: i64) -> anyhow::Result<()> {
    let mut command = std::process::Command::new(std::env::current_exe()?);
    command.args(["hub", "deliver", &item.to_string()]);
    Ok(crate::process::start_detached(&mut command)?)
}

/// The test binary would run all tests once more.
#[cfg(test)]
fn start(store: &mut Store, item: i64) -> anyhow::Result<()> {
    deliver_prompts(store, item)
}

/// Hand to the agent of an item what has arrived for it. If another process does that already,
/// this one has nothing to do.
pub fn deliver_prompts(store: &mut Store, item: i64) -> anyhow::Result<()> {
    let herdr = Herdr::new();
    loop {
        let alive = Alive::hold_in_turn(store, &lock_name(item));
        let Some(alive) = alive.context("lock the messages for the agent")? else {
            return Ok(());
        };
        while let Some(prompt) = store.next_prompt(item)? {
            deliver(store, &herdr, &alive, &prompt)?;
        }
        drop(alive);
        // Whoever has recorded another one since then has left it to this process.
        if !store.items_with_prompts()?.contains(&item) {
            return Ok(());
        }
    }
}

fn deliver(
    store: &mut Store,
    herdr: &Herdr,
    alive: &Alive,
    prompt: &ReceivedPrompt,
) -> anyhow::Result<()> {
    let record = store.path().context("the messages belong to a file")?;
    let record = record.with_extension(format!("{}.answer", lock_name(prompt.item_id)));
    let record = PromptRecord::new(record);
    let known = record.read(&prompt.id);
    let outcome = match known.context("read what Herdr has said")? {
        Handover::NotBegun => hand_over(store, herdr, alive, prompt, &record)?,
        // A process was killed that had handed it over, and this is the answer that it missed.
        known => outcome(known),
    };
    match outcome {
        Ok(()) => store.prompt_is_delivered(prompt, &preview(&prompt.text))?,
        Err(reason) => {
            store.prompt_is_not_delivered(prompt, &reason)?;
            live_connection::wake(store);
        }
    }
    record.forget();
    Ok(())
}

/// An error is about this computer, and the next step tries again: Herdr was not called.
fn hand_over(
    store: &mut Store,
    herdr: &Herdr,
    alive: &Alive,
    prompt: &ReceivedPrompt,
    record: &PromptRecord,
) -> anyhow::Result<Result<(), Undeliverable>> {
    let item = store.item_of_prompt(prompt)?;
    if item.agent_name.is_none() {
        let why = "no agent is linked to the item there";
        return Ok(Err(Undeliverable::Other(why.to_string())));
    }
    let agent = match agent_of(store, herdr, &item) {
        Ok(agent) => agent,
        Err(error) => match error.downcast_ref() {
            Some(Refusal::SessionEnded { .. }) => return Ok(Err(Undeliverable::NoSession)),
            Some(refusal) => return Ok(Err(Undeliverable::Other(refusal.to_string()))),
            None => return Err(error),
        },
    };
    let handover =
        herdr.agent_prompt_on_record(&agent, &prompt.text, &prompt.id, record, alive.file()?);
    Ok(outcome(handover.context("take down what Herdr says")?))
}

fn outcome(handover: Handover) -> Result<(), Undeliverable> {
    let error = match handover {
        Handover::Answered(Ok(())) => return Ok(()),
        Handover::Answered(Err(error)) => error,
        Handover::Unclear | Handover::NotBegun => return Err(Undeliverable::Unclear),
    };
    Err(if error.is_agent_blocked() || error.is_blocked_at_start() {
        Undeliverable::WaitsForApproval
    } else if error.is_not_found() {
        Undeliverable::Exited
    } else if error.is_not_running() {
        Undeliverable::NoSession
    } else {
        Undeliverable::from_reason(&error.reason())
    })
}

/// The way of a message from one computer to the other is in
/// `tests/integration/prompt_elsewhere.rs`.
#[cfg(test)]
mod tests {
    use super::*;

    use jiff::SignedDuration;
    use serde_json::json;

    use crate::domain::{NOT_DELIVERED, NOT_UNDERSTOOD};
    use crate::herdr::HerdrError;
    use crate::service::messages::{Handler, Handlers};
    use crate::store::{dispatched_to_mini, received_from_mac};
    use crate::test_dispatch::TestDispatch;

    #[test]
    fn whoever_writes_a_message_hears_where_it_goes_and_how_long_that_may_take() {
        let text = |presence| {
            let sent = PassedOn {
                key: "S-12".to_string(),
                agent_name: None,
                machine: "mini".to_string(),
                presence,
                chars: 5,
                preview: "go on".to_string(),
            };
            sent.message().to_string()
        };
        assert_eq!(
            text(Presence::Online),
            "sent to mini, where the agent of S-12 works"
        );
        assert_eq!(
            text(Presence::Offline(SignedDuration::from_mins(200))),
            "sent to mini, which has been offline for 3h 20m; the agent of S-12 gets it once that \
             machine is back"
        );
        assert_eq!(
            text(Presence::Unknown),
            "kept for mini, where the agent of S-12 works; this computer has not heard from the \
             hub lately, and sends it once it does"
        );
    }

    /// The Main Machine, with its item at `mini`.
    fn main_machine() -> (Store, Item, TestDispatch) {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None);
        let board = board.expect("board");
        let dispatch = dispatched_to_mini(&mut store, &board);
        let item = store.get_item(board.id, &dispatch.key).expect("look up");
        (store, item.expect("the item"), dispatch)
    }

    fn handle(store: &mut Store, message: &Incoming) -> Outcome {
        let outcome = store.in_one_transaction(|handling| Handlers.handle(message, handling));
        outcome.expect("handle")
    }

    /// From `mini` to the Main Machine.
    fn answer(dispatch: &TestDispatch, kind: &str, about: &str) -> Incoming {
        let mut payload = dispatch.payload();
        payload["message"] = json!(about);
        payload["reason"] = json!("no");
        Incoming {
            id: "answer".to_string(),
            board: dispatch.board.clone(),
            from: "m_mini".to_string(),
            kind: kind.to_string(),
            sent_at: Timestamp::now().to_string(),
            payload,
            ..Incoming::default()
        }
    }

    /// The history says that it was sent, so it also has to say that it did not get there.
    #[test]
    fn a_message_that_never_gets_to_the_agent_is_not_delivered_whoever_says_so() {
        let (mut store, item, dispatch) = main_machine();
        let written = |store: &mut Store, text: &str| {
            pass_on(store, &item, text).expect("pass on");
            store.outgoing_messages().expect("list").pop().expect("one")
        };
        let to_the_hub = written(&mut store, "first");
        for _ in 0..2 {
            refused(&mut store, &to_the_hub, &HubError::NotJoined).expect("record");
        }
        let too_new = written(&mut store, "second");
        let outcome = handle(&mut store, &answer(&dispatch, NOT_UNDERSTOOD, &too_new.id));
        assert!(matches!(outcome, Outcome::Problem(_)), "{outcome:?}");
        let undelivered = written(&mut store, "third");
        let from_mini = answer(&dispatch, NOT_DELIVERED, &undelivered.id);
        let from_another = Incoming {
            from: "m_air".to_string(),
            ..from_mini.clone()
        };
        let outcome = handle(&mut store, &from_another);
        assert!(matches!(outcome, Outcome::Ignored(_)), "{outcome:?}");
        let note = "not delivered by mini (no): third";
        let text = format!("the message to the agent of {}: {note}", item.key);
        assert_eq!(handle(&mut store, &from_mini), Outcome::Problem(text));
        let outcome = handle(&mut store, &from_mini);
        assert!(matches!(outcome, Outcome::Ignored(_)), "{outcome:?}");

        let prompts = store.undelivered_prompts_after(item.board_id, 0);
        let notes = prompts.expect("list").into_iter().map(|prompt| prompt.note);
        assert_eq!(
            notes.collect::<Vec<_>>(),
            [
                "not delivered by mini (it has left the board, or that is not shared any more): \
                 first",
                "not delivered by mini (herdr-scrum there is too old for that): second",
                note
            ]
        );
    }

    #[test]
    fn only_a_text_from_the_main_machine_is_kept_for_an_agent() {
        let (mut mac, _, dispatch) = main_machine();
        let prompt = |text: serde_json::Value| {
            let mut message = answer(&dispatch, PROMPT, "");
            message.payload["text"] = text;
            message
        };
        // It would be for an agent there.
        let outcome = handle(&mut mac, &prompt(json!("go on")));
        assert!(matches!(outcome, Outcome::Ignored(_)), "{outcome:?}");

        let mut mini = Store::open_in_memory().expect("store");
        let board = mini.get_or_create_board("demo", "Demo", None);
        received_from_mac(&mut mini, &board.expect("board"));
        for text in [json!(null), json!(7), json!(" \n")] {
            let message = Incoming {
                from: dispatch.main_machine.clone(),
                ..prompt(text)
            };
            assert_eq!(handle(&mut mini, &message), Outcome::NotUnderstood);
        }
        let message = prompt(json!("from an unknown machine"));
        let outcome = handle(&mut mini, &message);
        assert!(matches!(outcome, Outcome::Ignored(_)), "{outcome:?}");
        assert!(mini.items_with_prompts().expect("list").is_empty());
        let message = Incoming {
            from: dispatch.main_machine.clone(),
            ..prompt(json!("go on"))
        };
        assert_eq!(handle(&mut mini, &message), Outcome::Done);
        assert_eq!(mini.items_with_prompts().expect("list").len(), 1);
    }

    #[test]
    fn what_herdr_says_is_a_reason_that_the_main_machine_knows() {
        let failed = |message: &str| {
            let error = HerdrError::Command {
                command: "herdr agent prompt".to_string(),
                status: "exit status: 1".to_string(),
                message: message.to_string(),
            };
            outcome(Handover::Answered(Err(error)))
        };
        for (message, reason) in [
            ("agent_blocked: a or b?", Undeliverable::WaitsForApproval),
            (
                "agent_not_ready: agent dev is blocked during startup",
                Undeliverable::WaitsForApproval,
            ),
            ("agent_not_found: no dev", Undeliverable::Exited),
            ("server_not_running: start it", Undeliverable::NoSession),
            (
                "agent_prompt_failed: the pane\nis gone",
                Undeliverable::Other("agent_prompt_failed: the pane is gone".to_string()),
            ),
        ] {
            assert_eq!(failed(message), Err(reason), "{message}");
        }
        assert_eq!(outcome(Handover::Unclear), Err(Undeliverable::Unclear));
        assert_eq!(outcome(Handover::Answered(Ok(()))), Ok(()));
    }
}
