//! What did not work, and is tried again by itself.

use std::time::Duration;

use jiff::{SignedDuration, Timestamp};

/// A temporary failure first waits this long.
const TEMPORARY_FIRST_PAUSE: Duration = Duration::from_secs(2);

/// However often it has failed, the next attempt of a temporary failure is not further away.
const TEMPORARY_LONGEST_PAUSE: Duration = Duration::from_secs(60);

/// Something that will not work until it changes is tried again after this long.
const PERMANENT_PAUSE: Duration = Duration::from_secs(60);

/// A damaged file first waits this long before it is fetched again.
const DAMAGED_FIRST_PAUSE: Duration = Duration::from_secs(60);

/// However often it arrived damaged, the next download is not further away than this.
const DAMAGED_LONGEST_PAUSE: Duration = Duration::from_secs(60 * 60);

/// What kind of failure it was, which decides how long the next attempt waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// It may work the next time, such as the Hub not answering: the pauses begin short and double.
    Temporary,
    /// It will not work until something changes, such as the Hub refusing a message: a minute.
    Permanent,
    /// The file of a message arrived damaged: the pauses begin at a minute and double up to an hour.
    DamagedFile,
}

/// Why the last attempt failed, and when the next one is due.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub text: String,
    pub at: Timestamp,
    pub retry_at: Timestamp,
}

impl Failure {
    /// The one to record when an attempt has failed `now` because of `text`, after `before`.
    /// The kind says how the pauses between attempts grow.
    pub fn after(before: Option<&Self>, now: Timestamp, text: String, kind: FailureKind) -> Self {
        let last = before.map(|failure| failure.retry_at.duration_since(failure.at));
        let next = match kind {
            FailureKind::Permanent => PERMANENT_PAUSE,
            FailureKind::Temporary => {
                doubling(last, TEMPORARY_FIRST_PAUSE, TEMPORARY_LONGEST_PAUSE)
            }
            FailureKind::DamagedFile => doubling(last, DAMAGED_FIRST_PAUSE, DAMAGED_LONGEST_PAUSE),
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
        let pause = Duration::try_from(self.retry_at.duration_since(self.at)).unwrap_or_default();
        // The clock has been set back since: more is left than was set this time.
        if wait > pause {
            return Duration::ZERO;
        }
        wait
    }
}

/// Twice the last pause, between `first` and `longest`.
fn doubling(last: Option<SignedDuration>, first: Duration, longest: Duration) -> Duration {
    match last.map(Duration::try_from) {
        Some(Ok(last)) => (last * 2).clamp(first, longest),
        Some(Err(_)) | None => first,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pauses_of_other_failures_are_as_before() {
        let mut now = Timestamp::from_second(1_800_000_000).expect("a time");
        let mut last = None;
        let mut pauses = Vec::new();
        for _ in 0..7 {
            let failure = Failure::after(
                last.as_ref(),
                now,
                "slow".to_string(),
                FailureKind::Temporary,
            );
            let pause = failure.wait(now);
            pauses.push(pause.as_secs());
            now += pause;
            assert_eq!(failure.wait(now), Duration::ZERO);
            last = Some(failure);
        }
        assert_eq!(pauses, [2, 4, 8, 16, 32, 60, 60]);

        let refused = Failure::after(None, now, "too large".to_string(), FailureKind::Permanent);
        assert_eq!(refused.retry_at, now + Duration::from_secs(60));
        let set_back = now - Duration::from_secs(100);
        assert_eq!(refused.wait(set_back), Duration::ZERO);
    }

    #[test]
    fn a_damaged_file_is_fetched_again_less_and_less_often() {
        let mut now = Timestamp::from_second(1_800_000_000).expect("a time");
        let mut last = None;
        let mut pauses = Vec::new();
        for _ in 0..8 {
            let failure = Failure::after(
                last.as_ref(),
                now,
                "damaged".to_string(),
                FailureKind::DamagedFile,
            );
            let pause = failure.wait(now);
            pauses.push(pause.as_secs());
            now += pause;
            assert_eq!(failure.wait(now), Duration::ZERO);
            last = Some(failure);
        }
        assert_eq!(pauses, [60, 120, 240, 480, 960, 1920, 3600, 3600]);
    }

    #[test]
    fn a_clock_that_was_set_back_tries_again_at_once() {
        let start = Timestamp::from_second(1_800_000_000).expect("a time");
        let temporary = Failure::after(None, start, "slow".to_string(), FailureKind::Temporary);
        assert_eq!(
            temporary.wait(start - Duration::from_secs(1)),
            Duration::ZERO
        );

        let mut now = start;
        let mut last = None;
        // Eight damaged files in a row, until the pause is an hour.
        for _ in 0..8 {
            let failure = Failure::after(
                last.as_ref(),
                now,
                "damaged".to_string(),
                FailureKind::DamagedFile,
            );
            now += failure.wait(now);
            last = Some(failure);
        }
        let failure = last.expect("a failure");
        assert_eq!(
            failure.retry_at.duration_since(failure.at),
            SignedDuration::from_secs(60 * 60)
        );
        // The clock has been set back at all, by a second or by ten minutes.
        assert_eq!(
            failure.wait(failure.at - Duration::from_secs(1)),
            Duration::ZERO
        );
        assert_eq!(
            failure.wait(failure.at - Duration::from_secs(600)),
            Duration::ZERO
        );
        // Within the pause, the rest of it is still waited.
        assert_eq!(failure.wait(failure.at), Duration::from_secs(60 * 60));
        assert_eq!(
            failure.wait(failure.at + Duration::from_secs(600)),
            Duration::from_secs(50 * 60)
        );
        assert_eq!(failure.wait(failure.retry_at), Duration::ZERO);
    }
}
