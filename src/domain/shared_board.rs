//! The boards that this computer shows on other Machines, as their Main Machine.

use std::time::Duration;

use jiff::{SignedDuration, Timestamp};

use super::failure::Failure;

/// The Hub gets no more than one copy of a board in this time.
pub const COPY_INTERVAL: Duration = Duration::from_secs(2);

/// Whoever would have to wait longer after a copy has another time on the clock now.
const LONGEST_WAIT: Duration = Duration::from_secs(60);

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
    pub problem: Option<Failure>,
}

impl SharedBoard {
    /// How long to wait `now` before the next copy, if there is anything new.
    pub fn next_copy_in(&self, now: Timestamp) -> Duration {
        match (&self.problem, self.copied_at) {
            (Some(problem), _) => problem.wait(now),
            (None, Some(at)) => {
                let due = at + COPY_INTERVAL;
                let wait = Duration::try_from(due.duration_since(now)).unwrap_or_default();
                // If it is longer, the clock has been set back since.
                if wait > LONGEST_WAIT {
                    Duration::ZERO
                } else {
                    wait
                }
            }
            (None, None) => Duration::ZERO,
        }
    }

    /// The problem to record when a copy has failed `now` because of `text`.
    pub fn failed(&self, now: Timestamp, text: String, is_temporary: bool) -> Failure {
        Failure::after(self.problem.as_ref(), now, text, is_temporary)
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
    fn after_a_failure_the_next_copy_waits_for_its_time() {
        let mut board = copied(0);
        board.problem = Some(board.failed(at(100), "slow".to_string(), true));
        assert_eq!(board.next_copy_in(at(100)), Duration::from_secs(2));
        board.problem = Some(board.failed(at(102), "slow".to_string(), true));
        assert_eq!(board.next_copy_in(at(103)), Duration::from_secs(3));
    }

    #[test]
    fn a_copy_is_never_older_than_the_last_one() {
        assert_eq!(SharedBoard::default().time_of_copy(at(5)), at(5));
        assert_eq!(copied(5).time_of_copy(at(9)), at(9));
        let after = copied(5).time_of_copy(at(1));
        assert!(after > at(5) && after < at(6), "{after}");
    }
}
