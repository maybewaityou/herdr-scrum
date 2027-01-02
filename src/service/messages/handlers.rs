//! What each kind of message does here.

use serde_json::Value;

use super::away::away;
use super::base::{self, BASE};
use super::change;
use super::commits::HAS;
use super::focus;
use super::not_started::{not_started, start_not_understood};
use super::progress::progress;
use super::report::report;
use super::rework;
use super::started::started;
use super::stop::{let_go, stop};
use super::{Handler, agents, prompts, start};
use crate::config::Config;
use crate::domain::dispatch::{
    NOT_STARTED, PROGRESS, REWORK, START, START_WITH_CONTINUE, STARTED, STOP,
};
use crate::domain::{
    AWAY, CHANGE, CHANGED, FOCUS, FOCUSED, Incoming, MESSAGE_FORMAT, NOT_CHANGED, NOT_DELIVERED,
    NOT_FOCUSED, NOT_UNDERSTOOD, Outcome, PROMPT, REPORT,
};
use crate::service::arrived_reports;
use crate::service::base_branches::begin_to_follow;
use crate::service::changes;
use crate::service::finished_elsewhere;
use crate::service::focus_requests;
use crate::service::leaving;
use crate::service::progress_back;
use crate::service::received;
use crate::service::received_rework;
use crate::service::saved_progress;
use crate::store::{Handling, Store, StoreError};

/// Those that this build knows.
pub struct Handlers;

impl Handler for Handlers {
    fn knows(&self, kind: &str, format: u64) -> bool {
        let known = [
            BASE,
            HAS,
            START,
            STARTED,
            NOT_STARTED,
            REWORK,
            STOP,
            REPORT,
            PROGRESS,
            AWAY,
            NOT_UNDERSTOOD,
            PROMPT,
            NOT_DELIVERED,
            FOCUS,
            FOCUSED,
            NOT_FOCUSED,
            CHANGE,
            CHANGED,
            NOT_CHANGED,
        ];
        match format {
            MESSAGE_FORMAT => known.contains(&kind) || agents::is_known(kind),
            START_WITH_CONTINUE => kind == START,
            _ => false,
        }
    }

    fn handle(&self, message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
        if message.kind == START && handling.is_being_stopped(message)? {
            let why = "its last dispatch is still being ended here";
            return Ok(Outcome::Later(why.to_string()));
        }
        // The Main Machine has to hear even of one that cannot count here.
        if message.kind == START {
            return start::handle(message, handling);
        }
        // A late one has commits that somebody may want to have.
        if message.kind == REPORT {
            return report(message, handling);
        }
        // The last one comes after its Dispatch has ended.
        if message.kind == PROGRESS {
            return progress(message, handling);
        }
        // These are about a human who waits, whatever has become of the Dispatch.
        match message.kind.as_str() {
            FOCUS => return focus::asked(message, handling),
            CHANGE => return change::asked(message, handling),
            FOCUSED | NOT_FOCUSED => return focus::answered(message, handling),
            CHANGED | NOT_CHANGED => return change::answered(message, handling),
            NOT_UNDERSTOOD => {
                if let Some(outcome) = focus::not_understood(message, handling)? {
                    return Ok(outcome);
                }
                if let Some(outcome) = change::not_understood(message, handling)? {
                    return Ok(outcome);
                }
            }
            _ => {}
        }
        if !handling.is_current(message)? {
            return Ok(earlier_dispatch());
        }
        match message.kind.as_str() {
            BASE => base::handle(message, handling),
            HAS => has(message, handling),
            STARTED => started(message, handling),
            NOT_STARTED => not_started(message, handling),
            STOP => stop(message, handling),
            REWORK => rework::rework(message, handling),
            AWAY => away(message, handling),
            NOT_UNDERSTOOD => not_understood(message, handling),
            PROMPT => prompts::received(message, handling),
            NOT_DELIVERED => prompts::not_delivered(message, handling),
            kind if agents::is_known(kind) => agents::handle(message, handling),
            _ => Ok(Outcome::NotUnderstood),
        }
    }

    fn has_no_effect(&self, store: &Store, message: &Incoming) -> Result<bool, StoreError> {
        match message.kind.as_str() {
            PROGRESS => Ok(!store.is_progress_wanted(message)?),
            REWORK => rework::has_no_effect(store, message),
            _ => Ok(false),
        }
    }

    fn has_lost_its_file(
        &self,
        message: &Incoming,
        why: &str,
        handling: &Handling<'_>,
    ) -> Result<Outcome, StoreError> {
        match message.kind.as_str() {
            REWORK => return rework::has_lost_its_file(message, why, handling),
            START => rework::not_started(message, why, handling)?,
            _ => {}
        }
        Ok(Outcome::Done)
    }

    fn begin_work(&self, store: &mut Store, config: &Config) {
        // Somebody waits for these.
        focus_requests::begin(store);
        changes::begin(store, config);
        begin_to_follow(store);
        // The next step tries again.
        let _ = let_go(store);
        finished_elsewhere::begin(store);
        if !config.settings_unreadable {
            received::start_waiting(store);
            received_rework::begin(store);
        }
        arrived_reports::begin(store, config);
        // After what stops agents: their last state is wanted then.
        progress_back::begin(store);
        saved_progress::begin(store);
        prompts::begin_work(store, config);
        leaving::tell_too_old(store, config);
    }
}

/// The item was taken back, or dispatched again, before the message came.
pub(super) fn earlier_dispatch() -> Outcome {
    Outcome::Ignored("it belongs to an earlier dispatch".to_string())
}

/// Another Machine says which commits it has, and why its Base Branch did not follow, if it did
/// not. If it does so because those of a Dispatch were not enough, the step dispatches the item
/// once more after this.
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
    // A newer Machine may say something that this build does not know; then it is as if it had
    // not said it, as with an older Machine.
    let not_followed = message
        .payload
        .get("not_followed")
        .and_then(|value| serde_json::from_value(value.clone()).ok());
    handling.record_commits(
        &message.board,
        &message.from,
        &commits,
        not_followed.as_ref(),
    )?;
    if let Some(dispatch) = handling.current_dispatch(message)? {
        handling.commits_are_missing(&dispatch)?;
    }
    Ok(Outcome::Done)
}

/// Another Machine does not know what a message from here means.
fn not_understood(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    start_not_understood(message, handling)?;
    prompts::not_understood(message, handling)?;
    let mut is_about_away = false;
    if let Some(id) = message.payload["message"].as_str() {
        handling.progress_is_not_understood(id)?;
        is_about_away = handling.away_is_not_understood(id)?;
    }
    let from = handling.machine_name(&message.from)?;
    let from = from.unwrap_or_else(|| "an unknown machine".to_string());
    let version = match &message.payload["program_version"] {
        Value::String(version) => format!(" (herdr-scrum {version})"),
        _ => String::new(),
    };
    if is_about_away {
        return Ok(Outcome::Problem(format!(
            "{from}{version} does not know that a machine can be away; update herdr-scrum there"
        )));
    }
    let about = message.key().map(|key| format!(" about {key}"));
    Ok(Outcome::Problem(format!(
        "{from}{version} does not understand a message from here{about}; update herdr-scrum on \
         both computers",
        about = about.unwrap_or_default(),
    )))
}
