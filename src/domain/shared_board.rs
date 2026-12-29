//! The boards that this computer shows on other Machines, as their Main Machine.

use std::time::Duration;

use jiff::{SignedDuration, Timestamp};

/// The Hub gets no more than one copy of a board in this time.
pub const COPY_INTERVAL: Duration = Duration::from_secs(2);

/// However often it has failed, the next attempt is not further away than this.
const LONGEST_PAUSE: Duration = Duration::from_secs(60);

/// A Shared Board of which this computer is the Main Machine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SharedBoard {
    pub board_id: i64,
    pub slug: String,
    /// What the Hub calls it.
    pub hub_id: String,
    /// When the newest copy was made that the Hub has.
    pub copied_at: Option<Timestamp>,
    /// What is in that copy.
    pub copied_sha256: Option<String>,
    /// Why there is no newer one although another Machine waits for it.
    pub problem: Option<CopyProblem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyProblem {
    pub text: String,
    pub at: Timestamp,
    /// When the next attempt is due.
    pub retry_at: Timestamp,
}

impl SharedBoard {
    /// How long to wait `now` before the next copy, if there is anything new.
    pub fn next_copy_in(&self, now: Timestamp) -> Duration {
        let due = match (&self.problem, self.copied_at) {
            (Some(problem), _) => problem.retry_at,
            (None, Some(at)) => at + COPY_INTERVAL,
            (None, None) => return Duration::ZERO,
        };
        let wait = Duration::try_from(due.duration_since(now)).unwrap_or_default();
        // The clock has been set back since.
        if wait > LONGEST_PAUSE {
            return Duration::ZERO;
        }
        wait
    }

    /// The problem to record when a copy has failed `now` because of `text`. After what is
    /// temporary the pauses begin short and double, as the protocol wants it.
    pub fn failed(&self, now: Timestamp, text: String, is_temporary: bool) -> CopyProblem {
        let before = self.problem.as_ref();
        let last = before.map(|problem| problem.retry_at.duration_since(problem.at));
        let next = match last.map(Duration::try_from) {
            _ if !is_temporary => LONGEST_PAUSE,
            Some(Ok(last)) => (last * 2).clamp(COPY_INTERVAL, LONGEST_PAUSE),
            Some(Err(_)) | None => COPY_INTERVAL,
        };
        CopyProblem {
            text,
            at: now,
            retry_at: now + next,
        }
    }

    /// The time for a copy that is made `now`. Whoever gets it ignores one that is older
    /// than what they have, so it is later than the last one even if the clock was set back.
    pub fn time_of_copy(&self, now: Timestamp) -> Timestamp {
        let last = self.copied_at.unwrap_or(Timestamp::MIN);
        now.max(
            last.saturating_add(SignedDuration::from_millis(1))
                .unwrap_or(last),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(1_800_000_000 + second).expect("a time")
    }

    fn copied(second: i64) -> SharedBoard {
        SharedBoard {
            copied_at: Some(at(second)),
            ..SharedBoard::default()
        }
    }

    #[test]
    fn two_copies_are_two_seconds_apart() {
        assert_eq!(SharedBoard::default().next_copy_in(at(0)), Duration::ZERO);
        for (now, seconds) in [(10, 2), (11, 1), (12, 0), (99, 0), (9, 3), (-100, 0)] {
            let wait = copied(10).next_copy_in(at(now));
            assert_eq!(wait, Duration::from_secs(seconds), "{now}");
        }
    }

    #[test]
    fn the_pauses_after_a_failure_double_up_to_a_minute() {
        let mut board = copied(0);
        let mut now = at(100);
        let mut pauses = Vec::new();
        for _ in 0..7 {
            board.problem = Some(board.failed(now, "slow".to_string(), true));
            let pause = board.next_copy_in(now);
            pauses.push(pause.as_secs());
            now += pause;
        }
        assert_eq!(pauses, [2, 4, 8, 16, 32, 60, 60]);

        board.problem = None;
        let refused = board.failed(now, "too large".to_string(), false);
        assert_eq!(refused.retry_at, now + Duration::from_secs(60));
    }

    #[test]
    fn a_copy_is_never_older_than_the_last_one() {
        assert_eq!(SharedBoard::default().time_of_copy(at(5)), at(5));
        assert_eq!(copied(5).time_of_copy(at(9)), at(9));
        let after = copied(5).time_of_copy(at(1));
        assert!(after > at(5) && after < at(6), "{after}");
    }
}
