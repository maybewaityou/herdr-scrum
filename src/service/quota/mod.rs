//! Asking an agent how much of its quota it has used.
//!
//! So far only Codex can say that without using some of it. Another kind of agent gets a module
//! of its own here, and its arms in [`can_tell`] and [`read`].

use std::time::Duration;

use crate::config::ReviewSettings;
use crate::domain::{Quota, Shortage};

mod codex;

/// How long an agent may take to answer. Codex needs about 3 seconds, and more on a busy
/// computer. Only the review that is about to start waits for it.
const LIMIT: Duration = Duration::from_secs(20);

/// Why the quota of an agent is not known. What the agent itself says about that is left out,
/// because it can name the account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Unknown {
    #[error("{0} is not installed")]
    NotInstalled(&'static str),
    #[error("{0} did not answer in time")]
    TimedOut(&'static str),
    #[error("{0} ended without an answer")]
    NoAnswer(&'static str),
    #[error("{0} refused with error {1}; it may not be logged in")]
    Refused(&'static str, i64),
    #[error("the answer of {0} is not understood; it may be too old")]
    NotUnderstood(&'static str),
}

/// Whether an agent of this kind can say how much of its quota it has used.
pub fn can_tell(kind: &str) -> bool {
    kind == codex::KIND
}

/// Ask the agent `kind`, which takes seconds. `None` if it cannot tell.
pub fn read(kind: &str) -> Option<Result<Quota, Unknown>> {
    // No unit test may ask the real one. The integration tests have a stand-in on their `PATH`.
    let program = if cfg!(test) {
        "/dev/null/codex"
    } else {
        codex::KIND
    };
    can_tell(kind).then(|| codex::read(program, LIMIT))
}

/// The agent that takes the place of the configured Reviewer while that is short of its quota,
/// if the settings have one that can.
pub fn fallback_of(settings: &ReviewSettings) -> Option<&str> {
    let fallback = settings.fallback_agent.as_deref()?;
    (can_tell(&settings.agent) && fallback != settings.agent).then_some(fallback)
}

/// Why the next Reviewer is the fallback. `None` if it is the configured one, also when nobody
/// knows about its quota: an item is never left without a review because of that.
///
/// Without a fallback, this asks nobody. Otherwise it takes seconds.
pub fn shortage(settings: &ReviewSettings) -> Option<Shortage> {
    fallback_of(settings)?;
    let quota = read(&settings.agent)?.ok()?;
    quota.shortage(&settings.agent)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::config::Config;

    #[test]
    fn only_a_reviewer_that_can_tell_its_quota_has_a_fallback() {
        for (agent, fallback, expected) in [
            ("codex", Some("pi"), Some("pi")),
            ("codex", Some("codex"), None),
            ("codex", None, None),
            ("claude", Some("pi"), None),
        ] {
            let settings = ReviewSettings {
                agent: agent.to_string(),
                fallback_agent: fallback.map(str::to_string),
                ..Config::default().review_for("any")
            };
            assert_eq!(fallback_of(&settings), expected, "{agent}, {fallback:?}");
            assert_eq!(shortage(&settings), None, "nobody could be asked");
        }
        assert_eq!(read("claude"), None);
        assert!(matches!(read("codex"), Some(Err(_))));
    }
}
