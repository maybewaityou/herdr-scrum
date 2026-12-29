//! What each kind of message does here.

use serde_json::Value;

use super::base::{self, BASE};
use super::commits::HAS;
use super::stop::{let_go, stop};
use super::{Handler, agents, prompts, start};
use crate::config::Config;
use crate::domain::dispatch::{START, STOP};
use crate::domain::{Incoming, MESSAGE_FORMAT, NOT_DELIVERED, NOT_UNDERSTOOD, Outcome, PROMPT};
use crate::service::base_branches::begin_to_follow;
use crate::service::received;
use crate::store::{Handling, Store, StoreError};

/// Those that this build knows.
pub struct Handlers;

impl Handler for Handlers {
    fn knows(&self, kind: &str, format: u64) -> bool {
        let known = [
            BASE,
            HAS,
            START,
            STOP,
            NOT_UNDERSTOOD,
            PROMPT,
            NOT_DELIVERED,
        ];
        format == MESSAGE_FORMAT && (known.contains(&kind) || agents::is_known(kind))
    }

    fn handle(&self, message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
        if message.kind == START && handling.is_being_stopped(message)? {
            let why = "the agent of its last dispatch is still being stopped";
            return Ok(Outcome::Later(why.to_string()));
        }
        // The Main Machine has to hear even of one that cannot count here.
        if message.kind == START {
            return start::handle(message, handling);
        }
        if !handling.is_current(message)? {
            let why = "it belongs to an earlier dispatch";
            return Ok(Outcome::Ignored(why.to_string()));
        }
        match message.kind.as_str() {
            BASE => base::handle(message, handling),
            HAS => has(message, handling),
            STOP => stop(message, handling),
            NOT_UNDERSTOOD => not_understood(message, handling),
            PROMPT => prompts::received(message, handling),
            NOT_DELIVERED => prompts::not_delivered(message, handling),
            kind if agents::is_known(kind) => agents::handle(message, handling),
            _ => Ok(Outcome::NotUnderstood),
        }
    }

    fn begin_work(&self, store: &mut Store, config: &Config) {
        begin_to_follow(store);
        // The next step tries again.
        let _ = let_go(store);
        received::start_waiting(store);
        prompts::begin_work(store, config);
    }
}

/// Another Machine says which commits it has.
fn has(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    let commits: Option<Vec<String>> = message.payload["commits"].as_array().and_then(|ids| {
        let ids = ids.iter().map(|id| id.as_str().map(str::to_string));
        ids.collect()
    });
    let Some(commits) = commits else {
        return Ok(Outcome::NotUnderstood);
    };
    if !handling.is_main_machine(&message.board)? {
        let why = "this computer is not the main machine of the board";
        return Ok(Outcome::Ignored(why.to_string()));
    }
    handling.record_commits(&message.board, &message.from, &commits)?;
    Ok(Outcome::Done)
}

/// Another Machine does not know what a message from here means.
fn not_understood(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    prompts::not_understood(message, handling)?;
    let from = handling.machine_name(&message.from)?;
    let from = from.unwrap_or_else(|| "an unknown machine".to_string());
    let version = match &message.payload["program_version"] {
        Value::String(version) => format!(" (herdr-scrum {version})"),
        _ => String::new(),
    };
    let about = message.key().map(|key| format!(" about {key}"));
    Ok(Outcome::Problem(format!(
        "{from}{version} does not understand a message from here{about}; update herdr-scrum on \
         both computers",
        about = about.unwrap_or_default(),
    )))
}
