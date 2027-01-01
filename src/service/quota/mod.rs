//! Asking an agent how much of its quota it has used.
//!
//! So far only Codex can say that without using some of it. Another kind of agent gets a module
//! of its own here, and its arms in [`can_tell`] and [`read`].

use std::time::Duration;

use jiff::Timestamp;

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
/// `recorded` is the last shortage that a review recorded on any board. It decides only when
/// the quota cannot be looked up: while its renewal has not passed, the quota still counts as
/// short. Without a fallback, this asks nobody. Otherwise it takes seconds.
pub fn shortage(
    settings: &ReviewSettings,
    recorded: Option<&Shortage>,
    now: Timestamp,
) -> Option<Shortage> {
    fallback_of(settings)?;
    match read(&settings.agent)? {
        Ok(quota) => quota.shortage(&settings.agent),
        Err(_) => recorded_shortage(recorded, &settings.agent, now),
    }
}

/// The shortage that `recorded` says there still is for `kind` at `now`: it is about that agent
/// and the renewal it names has not passed.
pub fn recorded_shortage(
    recorded: Option<&Shortage>,
    kind: &str,
    now: Timestamp,
) -> Option<Shortage> {
    let shortage = recorded?;
    (shortage.agent_kind == kind && shortage.still_short(now)).then(|| shortage.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::config::Config;

    #[test]
    fn only_a_reviewer_that_can_tell_its_quota_has_a_fallback() {
        let now = Timestamp::now();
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
            assert_eq!(
                shortage(&settings, None, now),
                None,
                "nobody could be asked"
            );
        }
        assert_eq!(read("claude"), None);
        assert!(matches!(read("codex"), Some(Err(_))));
    }

    #[test]
    fn an_unknown_quota_uses_the_last_shortage_until_it_is_renewed() {
        let settings = ReviewSettings {
            agent: "codex".to_string(),
            fallback_agent: Some("pi".to_string()),
            ..Config::default().review_for("any")
        };
        let now: Timestamp = "2027-01-01T11:55:56Z".parse().expect("a time");
        let recorded = Shortage {
            agent_kind: "codex".to_string(),
            used_up: false,
            used_percent: Some(93),
            window_minutes: Some(300),
            resets_at: Some("2027-01-01T13:09:00Z".to_string()),
        };
        // A unit test cannot call Codex, so the quota is never known here.
        assert_eq!(
            shortage(&settings, Some(&recorded), now),
            Some(recorded.clone())
        );
        let renewed: Timestamp = "2027-01-01T13:09:00Z".parse().expect("a time");
        assert_eq!(shortage(&settings, Some(&recorded), renewed), None);
        let another = Shortage {
            agent_kind: "claude".to_string(),
            ..recorded.clone()
        };
        assert_eq!(shortage(&settings, Some(&another), now), None);
        assert_eq!(shortage(&settings, None, now), None);
    }
}
