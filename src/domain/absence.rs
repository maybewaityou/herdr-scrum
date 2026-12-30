//! When a Machine is not there: the human has said so ([`Away`]), or the Hub does not hear from it
//! ([`Absence`]).
//!
//! The second is less certain than it looks. A laptop with its lid closed wakes up now and then,
//! and is online for some seconds. And when the Hub was down for an hour, it says afterwards that
//! it has not heard from anybody for an hour. What follows from an Absence takes work away from a
//! Machine, so it only counts once neither can be the reason.

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use super::facilitator::OFFLINE_SEEN_FOR;
use super::machine::Machine;

/// A Machine that is online again has to be so for this long without a break before it counts as
/// back.
const BACK_AFTER: SignedDuration = SignedDuration::from_mins(5);

/// The kind of the message with which a Machine says that it leaves for a while, or that it is
/// back. The human has told it so, instead of its Main Machine.
pub const AWAY: &str = "away";

/// What an [`AWAY`] message contains.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AwayPayload {
    /// [`super::MESSAGE_FORMAT`].
    pub format: u64,
    /// Whether it leaves. Otherwise it is back.
    pub away: bool,
    /// See [`Away::keep`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep: bool,
}

/// The human has said that a Machine is not there for a while, so it gets nothing new.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Away {
    pub since: Timestamp,
    /// Whether what was at work there is to be finished there. Otherwise it goes on elsewhere.
    pub keep: bool,
}

/// The Hub does not hear from a Machine, or only for a moment now and then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Absence {
    /// When the Hub last heard from it before that.
    pub since: Timestamp,
    /// From when on this computer has seen for itself that it is not there. Before that, the Hub
    /// may have been the one that was not.
    pub noticed_at: Timestamp,
    /// Since when it is online again.
    pub back_since: Option<Timestamp>,
}

impl Absence {
    /// How it goes on with a Machine that the Hub has listed as `now` after it was as `before`.
    /// `known_at` is when that was. `None` if the list was too old to go on from, because this
    /// computer or the Hub was not there meanwhile.
    pub fn after(
        before: Option<&Machine>,
        known_at: Option<Timestamp>,
        machine: &Machine,
        now: Timestamp,
    ) -> Option<Self> {
        let seen_at = machine.last_seen_at?;
        // The clock may have been set back since.
        let earlier = before
            .and_then(|before| before.absence)
            .filter(|earlier| earlier.noticed_at <= now);
        if machine.online {
            let earlier = earlier?;
            // Not until now: the Hub takes it for online for some minutes after it has gone.
            let back_since = earlier.back_since.unwrap_or(seen_at);
            let is_back = seen_at.duration_since(back_since) >= BACK_AFTER;
            return (!is_back && earlier.is_certain(known_at?)).then_some(Self {
                back_since: Some(back_since),
                ..earlier
            });
        }
        let new = Self {
            since: seen_at,
            noticed_at: now,
            back_since: None,
        };
        let Some(earlier) = earlier else {
            return Some(new);
        };
        if known_at.is_some() {
            let was_back = earlier
                .back_since
                .is_some_and(|since| seen_at.duration_since(since) >= BACK_AFTER);
            return Some(if was_back {
                new
            } else {
                Self {
                    back_since: None,
                    ..earlier
                }
            });
        }
        // If the Hub has not heard from it either since, it was away all the time.
        let is_unseen = before.is_some_and(|before| before.last_seen_at == Some(seen_at));
        Some(Self {
            since: if is_unseen { earlier.since } else { seen_at },
            ..new
        })
    }

    /// Whether it cannot be the Hub that was not there, as of the list from `listed_at`.
    pub fn is_certain(&self, listed_at: Timestamp) -> bool {
        // It is only kept that long if it was certain before.
        self.back_since.is_some() || listed_at.duration_since(self.noticed_at) >= OFFLINE_SEEN_FOR
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{HubLink, Presence};

    /// What this computer hears about `studio` in the course of a day.
    struct Day {
        begun: Timestamp,
        link: HubLink,
    }

    impl Day {
        /// It is online at the beginning.
        fn new() -> Self {
            let begun: Timestamp = "2026-12-29T09:00:00Z".parse().expect("a time");
            let mut link = HubLink::sample(begun);
            link.machines[2].online = true;
            link.machines[2].last_seen_at = Some(begun);
            Self { begun, link }
        }

        fn at(&self, minutes: i64) -> Timestamp {
            self.begun + SignedDuration::from_mins(minutes)
        }

        /// The Hub lists it in this minute. It last heard from it in the minute `seen`.
        fn listed(&mut self, minute: i64, seen: i64) {
            let mut machines = self.link.machines.clone();
            let studio = &mut machines[2];
            // As the Hub sends it.
            (studio.away, studio.absence) = (None, None);
            studio.last_seen_at = Some(self.at(seen));
            studio.online = minute - seen < 3;
            let now = self.at(minute);
            self.link.machines = self.link.go_on(&machines, now);
            self.link.listed_at = Some(now);
        }

        /// The same in every minute of these.
        fn listed_through(&mut self, minutes: std::ops::RangeInclusive<i64>, seen: i64) {
            for minute in minutes {
                self.listed(minute, seen);
            }
        }

        /// It is online in each of these minutes.
        fn online_through(&mut self, minutes: std::ops::RangeInclusive<i64>) {
            for minute in minutes {
                self.listed(minute, minute);
            }
        }

        fn absent_since(&self) -> Option<i64> {
            let since = self.link.absent_since("studio")?;
            Some(since.duration_since(self.begun).as_mins())
        }

        fn has_been_absent_for(&self, long: i64, minute: i64) -> bool {
            let long = SignedDuration::from_mins(long);
            self.link
                .has_been_absent_for("studio", long, self.at(minute))
        }
    }

    #[test]
    fn a_machine_is_absent_from_when_the_hub_last_heard_from_it() {
        let mut day = Day::new();
        day.online_through(1..=10);
        assert_eq!(day.absent_since(), None);
        // The Hub takes it for online for a while, and this computer has to see it for a while.
        day.listed_through(11..=14, 10);
        assert_eq!(day.absent_since(), None);
        day.listed(15, 10);
        assert_eq!(day.absent_since(), Some(10));

        day.listed_through(16..=30, 10);
        assert!(!day.has_been_absent_for(20, 29));
        assert!(day.has_been_absent_for(20, 30));
        // Nobody knows once the list is old.
        assert!(!day.has_been_absent_for(20, 33));
        assert_eq!(day.link.presence("studio", day.at(33)), Presence::Unknown);
        for name in ["air", "mini", "vps", "old"] {
            assert_eq!(day.link.absent_since(name), None, "{name}");
        }
    }

    #[test]
    fn a_laptop_that_wakes_up_for_a_moment_is_absent_all_the_time() {
        let mut day = Day::new();
        day.listed_through(1..=9, 0);
        // It reports once, and is online to the Hub for a little longer.
        day.listed(10, 10);
        assert_eq!(day.absent_since(), Some(0));
        assert!(!day.has_been_absent_for(5, 10), "not at this moment");
        day.listed_through(11..=19, 10);
        assert_eq!(day.absent_since(), Some(0));
        assert!(!day.has_been_absent_for(20, 19));
        day.listed(20, 10);
        assert!(day.has_been_absent_for(20, 20));
    }

    #[test]
    fn it_is_back_after_five_minutes_without_a_break() {
        let mut day = Day::new();
        day.listed_through(1..=9, 0);
        day.online_through(10..=14);
        assert_eq!(day.absent_since(), Some(0));
        day.online_through(15..=15);
        assert_eq!(day.absent_since(), None);
        day.listed_through(16..=25, 15);
        assert_eq!(day.absent_since(), Some(15));

        // A break in between, and the five minutes begin again.
        day.online_through(26..=29);
        day.listed_through(30..=33, 29);
        day.online_through(34..=38);
        assert_eq!(day.absent_since(), Some(15));
        day.online_through(39..=39);
        assert_eq!(day.absent_since(), None);
    }

    /// Every Machine seems to have been offline for as long as the Hub was.
    #[test]
    fn a_hub_that_was_down_makes_nobody_absent() {
        let mut day = Day::new();
        day.online_through(1..=5);
        // An hour later, this computer hears from the Hub again before the others do.
        day.listed(65, 5);
        assert!(!day.has_been_absent_for(20, 65));
        day.listed(66, 5);
        assert!(!day.has_been_absent_for(20, 66));
        day.online_through(66..=67);
        assert_eq!(day.absent_since(), None);
        day.listed_through(68..=71, 67);
        assert!(!day.has_been_absent_for(20, 71), "it counts from then");

        // This one does not come back.
        let mut day = Day::new();
        day.listed_through(65..=67, 0);
        assert!(day.has_been_absent_for(20, 67));
    }

    #[test]
    fn it_goes_on_from_before_only_if_nobody_has_heard_from_the_machine() {
        // It was absent already when this computer went to sleep.
        let mut day = Day::new();
        day.listed_through(1..=9, 0);
        day.listed(10, 10);
        day.listed_through(13..=15, 10);
        assert_eq!(day.absent_since(), Some(0));
        let slept = day.link.clone();
        day.listed(60, 10);
        assert_eq!(day.absent_since(), None, "not before it has seen it again");
        day.listed_through(61..=62, 10);
        assert_eq!(day.absent_since(), Some(0));

        // It was there for a part of that time.
        day.link = slept.clone();
        day.listed_through(60..=62, 40);
        assert_eq!(day.absent_since(), Some(40));
        // Or it is now. Nobody knows for how long.
        day.link = slept;
        day.online_through(60..=60);
        assert_eq!(day.absent_since(), None);
    }

    /// As in the protocol. What is not said has its default.
    #[test]
    fn a_machine_says_that_it_is_away() {
        let payload = |away, keep| AwayPayload {
            format: 1,
            away,
            keep,
        };
        let cases = [
            (payload(true, false), r#"{"format":1,"away":true}"#),
            (
                payload(true, true),
                r#"{"format":1,"away":true,"keep":true}"#,
            ),
            (payload(false, false), r#"{"format":1,"away":false}"#),
        ];
        for (payload, json) in cases {
            assert_eq!(serde_json::to_string(&payload).expect("write"), json);
            let read: AwayPayload = serde_json::from_str(json).expect("read");
            assert_eq!(read, payload);
        }
    }

    #[test]
    fn a_clock_that_was_set_back_does_not_hold_it_up() {
        let mut day = Day::new();
        day.listed_through(100..=103, 0);
        assert_eq!(day.absent_since(), Some(0));
        day.listed(50, 0);
        assert_eq!(day.absent_since(), None);
        day.listed_through(51..=52, 0);
        assert_eq!(day.absent_since(), Some(0));
    }
}
