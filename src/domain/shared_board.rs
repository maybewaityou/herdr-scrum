//! The boards that this computer shows on other Machines, as their Main Machine.

use std::time::Duration;

use jiff::{SignedDuration, Timestamp};

use super::failure::{Failure, FailureKind};

/// The Hub gets no more than one copy of a board in this time.
pub const COPY_INTERVAL: Duration = Duration::from_secs(2);

/// The time between two copies in this build. Tests of a debug build can make it shorter with
/// `HERDR_SCRUM_TEST_COPY_INTERVAL_MS`, so that a copy follows a change at once; a release build
/// ignores it.
pub fn copy_interval() -> Duration {
    super::test_setting("HERDR_SCRUM_TEST_COPY_INTERVAL_MS", COPY_INTERVAL)
}

/// From the beginning of one copy to that of the next, there is this many times as long as the
/// first one took. So copies fill a slow connection for no more than a quarter of the time.
const TIMES_AS_LONG: u32 = 4;

/// The Hub passes a file on in chunks of this size, as the protocol says.
const CHUNK: usize = 512 * 1024;

/// How long a chunk is on its way with a connection of 64 KB per second.
const TIME_OF_CHUNK: u64 = 8;

/// A connection that is up to `1 << SLOWEST` times as slow gets a whole copy as well.
const SLOWEST: u32 = 3;

/// The time of the last copy can be a little ahead of the clock. If it is by more than this, the
/// clock has been set back since.
const CLOCK_IS_AHEAD: SignedDuration = SignedDuration::from_secs(60);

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
    /// When the next one may take its place, see [`Self::pause_after`].
    pub next_copy_at: Option<Timestamp>,
    /// Why there is no newer one although another Machine waits for it.
    pub problem: Option<Failure>,
}

impl SharedBoard {
    /// How long to wait `now` before the next copy, if there is anything new.
    pub fn next_copy_in(&self, now: Timestamp) -> Duration {
        let (begun, due) = match (&self.problem, self.copied_at) {
            (Some(problem), _) => return problem.wait(now),
            (None, Some(at)) => (at, self.next_copy_at.unwrap_or(at + copy_interval())),
            (None, None) => return Duration::ZERO,
        };
        if begun.duration_since(now) > CLOCK_IS_AHEAD {
            return Duration::ZERO;
        }
        Duration::try_from(due.duration_since(now)).unwrap_or_default()
    }

    /// How long after a copy of `size` bytes that was made `at` the next one may take its place.
    /// To hand it over took `took`.
    ///
    /// If the Hub `keeps_replaced` copies for a while, whoever is in the middle of getting one
    /// can finish it, however soon there is another one.
    pub fn pause_after(
        &self,
        at: Timestamp,
        size: usize,
        took: Duration,
        keeps_replaced: bool,
    ) -> Duration {
        if keeps_replaced {
            copy_interval().max(took * TIMES_AS_LONG)
        } else {
            self.stays(at, size)
        }
    }

    /// The same for a Hub from before Replaced Copies were kept.
    ///
    /// It deletes a copy as soon as it has another one, even if a Machine is in the middle of
    /// getting it. That Machine begins anew then, so while the board changes all the time, one
    /// with a slow connection would never have a whole copy. Therefore a copy stays now and
    /// then until even that one has asked for its last chunk. The slower the connection, the
    /// rarer is a copy that stays for long enough: the others wait for the next one meanwhile.
    /// Most boards fit into a single chunk, and need none of this.
    fn stays(&self, at: Timestamp, size: usize) -> Duration {
        let chunks_before_last = size.saturating_sub(1) / CHUNK;
        let Some(last) = self.copied_at.filter(|_| chunks_before_last > 0) else {
            return copy_interval();
        };
        // Rounded, so that the periods stay the same while the size changes a little.
        let enough = (chunks_before_last as u64 * TIME_OF_CHUNK).next_power_of_two();
        let stayed = at.duration_since(last);
        (0..=SLOWEST)
            .rev()
            .map(|level| (enough << level, (8 * enough) << (2 * level)))
            .find(|(enough, period)| {
                let period_of = |time: Timestamp| time.as_second().div_euclid(*period as i64);
                // Unless the last one has stayed for as long by itself.
                period_of(at) != period_of(last)
                    && stayed < SignedDuration::from_secs(*enough as i64)
            })
            .map_or(copy_interval(), |(enough, _)| Duration::from_secs(enough))
    }

    /// The problem to record when a copy has failed `now` because of `text`.
    pub fn failed(&self, now: Timestamp, text: String, kind: FailureKind) -> Failure {
        Failure::after(self.problem.as_ref(), now, text, kind)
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

    /// The longest time between two copies of a board of two chunks that changes every second for
    /// two hours. To hand one over takes `took`.
    fn longest_pause(took: Duration, keeps_replaced: bool) -> i64 {
        let mut board = SharedBoard::default();
        let mut longest = 0;
        let mut second = 0;
        while second < 2 * 60 * 60 {
            let pause = board.pause_after(at(second), 2 * CHUNK, took, keeps_replaced);
            board.copied_at = Some(at(second));
            board.next_copy_at = Some(at(second) + pause);
            let made = second;
            second += took.as_secs().max(1) as i64;
            while !board.next_copy_in(at(second)).is_zero() {
                second += 1;
            }
            longest = longest.max(second - made);
        }
        longest
    }

    #[test]
    fn a_board_that_changes_all_the_time_is_seen_within_seconds() {
        for (millis, longest) in [(0, 2), (400, 2), (500, 2), (1_000, 4), (1_500, 6)] {
            let took = Duration::from_millis(millis);
            assert_eq!(longest_pause(took, true), longest, "{took:?}");
            assert_eq!(longest_pause(took, false), 64, "{took:?}, an older hub");
        }
    }

    #[test]
    fn a_copy_that_took_long_is_followed_by_a_pause_of_four_times_as_long() {
        let board = copied(0);
        let pause = |took| board.pause_after(at(9), CHUNK, Duration::from_secs(took), true);
        assert_eq!(
            [0, 1, 7, 60].map(|took| pause(took).as_secs()),
            [2, 4, 28, 240]
        );
        // Its time is that of the beginning.
        let next = SharedBoard {
            copied_at: Some(at(9)),
            next_copy_at: Some(at(9) + pause(60)),
            ..SharedBoard::default()
        };
        assert_eq!(next.next_copy_in(at(9 + 60)), Duration::from_secs(180));
        // As ever with a hub from before that.
        let pause = board.pause_after(at(9), CHUNK, Duration::from_secs(60), false);
        assert_eq!(pause, COPY_INTERVAL);
    }

    /// Whether somebody who takes this long to get to the last chunk ever has a whole copy,
    /// and when, if the Hub deletes a Replaced Copy at once. They begin with the newest copy, and
    /// anew whenever there is another one.
    /// The board has something new every `pause` seconds.
    fn first_whole_copy(size: usize, takes: i64, pause: i64) -> Option<i64> {
        // For 9 chunks with 12 KB per second. The others have it much sooner.
        const LONGEST: i64 = 10 * 60 * 60;
        let mut board = SharedBoard::default();
        let mut second = 0;
        while second < LONGEST {
            let stays = board.stays(at(second), size);
            board.copied_at = Some(at(second));
            board.next_copy_at = Some(at(second) + stays);
            let next = second + (stays.as_secs() as i64).max(pause);
            if next - second > takes {
                return Some(second + takes);
            }
            second = next;
        }
        None
    }

    #[test]
    fn a_slow_machine_gets_a_whole_copy_although_the_board_changes_all_the_time() {
        for chunks in [2, 3, 9] {
            for speed in [1_000, 100, 64, 30, 12] {
                for pause in [1, 3, 10, 50] {
                    let takes = (chunks - 1) * 512 / speed;
                    let size = chunks as usize * CHUNK;
                    let got = first_whole_copy(size, takes, pause);
                    let what = format!("{chunks} chunks, {speed} KB/s, every {pause} s");
                    let got = got.unwrap_or_else(|| panic!("never: {what}"));
                    if speed > 64 {
                        // One stays in each period of eight times what is enough.
                        let enough = (8 * (chunks - 1)).unsigned_abs().next_power_of_two();
                        assert!(got as u64 <= 10 * enough, "{got} s: {what}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_copy_seldom_stays_longer_than_two_seconds() {
        // Of a board that fits into one chunk, never.
        let mut board = SharedBoard::default();
        for (size, most) in [(CHUNK, 0), (CHUNK + 1, 250)] {
            let mut waited = 0;
            let mut second = 0;
            while second < 1_000 {
                let stays = board.stays(at(second), size).as_secs();
                board.copied_at = Some(at(second));
                waited += if stays > 2 { stays } else { 0 };
                second += stays as i64;
            }
            assert!(waited <= most, "{waited}");
            assert_eq!(waited > 0, most > 0);
            // The first one after a pause is as quick as ever.
            assert_eq!(board.stays(at(100_000), size), COPY_INTERVAL);
            assert_eq!(SharedBoard::default().stays(at(0), size), COPY_INTERVAL);
        }
    }

    #[test]
    fn after_a_failure_the_next_copy_waits_for_its_time() {
        let mut board = copied(0);
        board.problem = Some(board.failed(at(100), "slow".to_string(), FailureKind::Temporary));
        assert_eq!(board.next_copy_in(at(100)), Duration::from_secs(2));
        board.problem = Some(board.failed(at(102), "slow".to_string(), FailureKind::Temporary));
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
