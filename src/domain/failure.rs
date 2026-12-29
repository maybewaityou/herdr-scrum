//! What did not work, and is tried again by itself.

use std::time::Duration;

use jiff::Timestamp;

const FIRST_PAUSE: Duration = Duration::from_secs(2);

/// However often it has failed, the next attempt is not further away than this.
const LONGEST_PAUSE: Duration = Duration::from_secs(60);

/// Why the last attempt failed, and when the next one is due.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub text: String,
    pub at: Timestamp,
    pub retry_at: Timestamp,
}

impl Failure {
    /// The one to record when an attempt has failed `now` because of `text`, after `before`.
    /// If that is temporary, the pauses begin short and double, as the protocol wants it.
    pub fn after(before: Option<&Self>, now: Timestamp, text: String, is_temporary: bool) -> Self {
        let last = before.map(|failure| failure.retry_at.duration_since(failure.at));
        let next = match last.map(Duration::try_from) {
            _ if !is_temporary => LONGEST_PAUSE,
            Some(Ok(last)) => (last * 2).clamp(FIRST_PAUSE, LONGEST_PAUSE),
            Some(Err(_)) | None => FIRST_PAUSE,
        };
        Self {
            text,
            at: now,
            retry_at: now + next,
        }
    }

    /// How long to wait `now` before the next attempt.
    pub fn wait(&self, now: Timestamp) -> Duration {
        let wait = Duration::try_from(self.retry_at.duration_since(now)).unwrap_or_default();
        // The clock has been set back since.
        if wait > LONGEST_PAUSE {
            return Duration::ZERO;
        }
        wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pauses_double_up_to_a_minute() {
        let mut now = Timestamp::from_second(1_800_000_000).expect("a time");
        let mut last = None;
        let mut pauses = Vec::new();
        for _ in 0..7 {
            let failure = Failure::after(last.as_ref(), now, "slow".to_string(), true);
            let pause = failure.wait(now);
            pauses.push(pause.as_secs());
            now += pause;
            assert_eq!(failure.wait(now), Duration::ZERO);
            last = Some(failure);
        }
        assert_eq!(pauses, [2, 4, 8, 16, 32, 60, 60]);

        let refused = Failure::after(None, now, "too large".to_string(), false);
        assert_eq!(refused.retry_at, now + Duration::from_secs(60));
        let set_back = now - Duration::from_secs(100);
        assert_eq!(refused.wait(set_back), Duration::ZERO);
    }
}
