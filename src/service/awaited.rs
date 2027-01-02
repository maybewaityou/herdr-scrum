//! Waiting for what another Machine answers to a human: to a [Focus Request] or a
//! [Change Request].
//!
//! Both have an effect for a short time only. This sees to it that one is not sent any more when
//! that is over, and that somebody exchanges messages with the Hub meanwhile.
//!
//! [Focus Request]: super::focus_elsewhere
//! [Change Request]: super::change_elsewhere

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};

use super::live_connection::{self, LiveState};
use super::{hub, hub::lock_step};
use crate::config::Config;
use crate::domain::{ANSWER_MAY_TAKE, ASKED_VALID_FOR, AskedState, HubLink};
use crate::store::{Store, StoreError};

/// How often to look for the answer.
const LOOK_EVERY: Duration = Duration::from_millis(100);

/// How often to ask the Hub when there is no Live Connection that does it.
const ASK_EVERY: Duration = Duration::from_secs(1);

/// How long a request is valid. Integration tests can make that short with
/// `HERDR_SCRUM_TEST_ASK_MS`; only a debug build reads the setting.
pub(super) fn valid_for() -> SignedDuration {
    let setting =
        crate::domain::test_setting("HERDR_SCRUM_TEST_ASK_MS", ASKED_VALID_FOR.unsigned_abs());
    SignedDuration::try_from(setting).unwrap_or(ASKED_VALID_FOR)
}

/// What there is to say about a request at the moment.
pub(super) enum Look<T> {
    Over(T),
    /// There can still be an answer. The request has an effect until then.
    Open(Timestamp),
}

/// What to do with a request that nobody has tried to send, while the Hub cannot be reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WithoutHub {
    /// Send it if that changes in time.
    KeepTrying,
    /// Take it back at once. The human does something else then.
    GiveUp,
}

/// Wait until `look` says that the request with this id is over. This takes no longer than that is
/// valid, and [`ANSWER_MAY_TAKE`].
pub(super) fn wait<T>(
    store: &mut Store,
    config: &Config,
    id: &str,
    without_hub: WithoutHub,
    look: impl Fn(&Store) -> anyhow::Result<Look<T>>,
) -> anyhow::Result<T> {
    let steps = Steps::instead_of_live_connection(store, config);
    let mut is_stopped = false;
    loop {
        let until = match look(store)? {
            Look::Over(end) => return Ok(end),
            Look::Open(until) => until,
        };
        if !is_stopped && !store.hub_time()?.duration_since(until).is_negative() {
            // The step does the same and withdraws what the Hub has, but may be busy.
            store.stop_asking(id)?;
            live_connection::wake(store);
            is_stopped = true;
            continue;
        }
        if without_hub == WithoutHub::GiveUp
            && steps.miss_the_hub()
            // A step that has just begun may be about to send it.
            && let Some(_step) = lock_step(store, Duration::ZERO)?
            && store.take_back_untried(id)?
        {
            continue;
        }
        thread::sleep(LOOK_EVERY);
    }
}

/// Whether there can still be an answer to a request that is valid until `expires_at`.
pub(super) fn can_be_answered<End>(
    store: &Store,
    state: &AskedState<End>,
    expires_at: Timestamp,
) -> Result<bool, StoreError> {
    let late = store.hub_time()?.duration_since(expires_at);
    Ok(!matches!(state, AskedState::Over(_)) && late < ANSWER_MAY_TAKE)
}

/// Whether the Machine called `name` looks for messages only once a minute.
pub(super) fn is_slow(hub: Option<&HubLink>, name: &str) -> bool {
    let machine = hub.and_then(|hub| hub.machine(name));
    machine.is_some_and(|machine| machine.without_live_since.is_some())
}

/// The steps that this process does while somebody waits, because no Live Connection does them.
struct Steps {
    is_over: Arc<AtomicBool>,
    /// The last one could not reach the Hub, or the Live Connection cannot.
    miss_hub: Arc<AtomicBool>,
}

impl Steps {
    fn instead_of_live_connection(store: &Store, config: &Config) -> Self {
        let steps = Self {
            is_over: Arc::new(AtomicBool::new(false)),
            miss_hub: Arc::new(AtomicBool::new(false)),
        };
        if let Some(database) = store.path().map(PathBuf::from) {
            let (is_over, miss_hub) = (Arc::clone(&steps.is_over), Arc::clone(&steps.miss_hub));
            let config = config.clone();
            // One step can take longer than anybody wants to wait. It goes on until its end, or
            // until that of this process, which harms nothing.
            thread::spawn(move || {
                while !is_over.load(Ordering::Relaxed) {
                    let misses = match live_connection::status_at(&database).state {
                        LiveState::Off => match Store::open(&database) {
                            // Whoever waits hears that there was no answer.
                            Ok(mut store) => hub::check_in(&mut store, &config).is_err(),
                            Err(_) => false,
                        },
                        state => state == LiveState::Disconnected,
                    };
                    miss_hub.store(misses, Ordering::Relaxed);
                    thread::sleep(ASK_EVERY);
                }
            });
        }
        steps
    }

    fn miss_the_hub(&self) -> bool {
        self.miss_hub.load(Ordering::Relaxed)
    }
}

impl Drop for Steps {
    fn drop(&mut self) {
        self.is_over.store(true, Ordering::Relaxed);
    }
}
