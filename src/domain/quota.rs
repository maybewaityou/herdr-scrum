//! How much of its quota an agent has used, and whether that leaves enough for a review.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::Message;

/// From how much of a window on there is too little left: one review takes 5% to 8%.
const SHORT_FROM: f64 = 90.0;

const FIVE_HOURS: u32 = 5 * 60;
const WEEK: u32 = 7 * 24 * 60;

/// What an agent may use within some time, and how much of that it has used.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuotaWindow {
    pub used_percent: f64,
    pub minutes: Option<u32>,
    pub resets_at: Option<Timestamp>,
}

/// What an agent says about its quota.
#[derive(Debug, Clone, PartialEq)]
pub struct Quota {
    /// Whether it can work at the moment.
    pub is_usable: bool,
    pub windows: Vec<QuotaWindow>,
}

impl Quota {
    /// Why the agent `kind` should not begin a review now. `None` if it has enough left.
    pub fn shortage(&self, kind: &str) -> Option<Shortage> {
        let short = self
            .windows
            .iter()
            .filter(|window| window.used_percent >= SHORT_FROM);
        // It has enough again once all of them have begun anew.
        let last = short.max_by_key(|window| window.resets_at);
        if self.is_usable && last.is_none() {
            return None;
        }
        Some(Shortage {
            agent_kind: kind.to_string(),
            used_up: !self.is_usable,
            // Whoever has used 99.6% has not used all of it.
            used_percent: last.map(|window| window.used_percent.clamp(0.0, 100.0) as u32),
            window_minutes: last.and_then(|window| window.minutes),
            resets_at: last.and_then(|window| window.resets_at).map(whole_seconds),
        })
    }
}

fn whole_seconds(at: Timestamp) -> String {
    Timestamp::from_second(at.as_second())
        .unwrap_or(at)
        .to_string()
}

/// Why the agent of the settings does not review, but the fallback. This is all that is
/// recorded of what the agent has said about its account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shortage {
    /// The kind of the agent that has too little left, such as `codex`.
    pub agent_kind: String,
    /// Whether it cannot work at all any more.
    pub used_up: bool,
    pub used_percent: Option<u32>,
    /// How long the window is that this is about.
    pub window_minutes: Option<u32>,
    /// When it has enough again.
    pub resets_at: Option<String>,
}

/// The four ways to say what is short, after the same beginning.
macro_rules! shortages {
    ($beginning:literal) => {
        [
            concat!(
                $beginning,
                "{} has used {}% of its 5-hour quota, which is renewed at {}"
            ),
            concat!(
                $beginning,
                "{} has used {}% of its weekly quota, which is renewed at {}"
            ),
            concat!(
                $beginning,
                "{} has used {}% of its quota, which is renewed at {}"
            ),
            concat!($beginning, "{} has too little of its quota left"),
        ]
    };
}

impl Shortage {
    pub const TEMPLATES: [&str; 4] = shortages!("");
    /// The Reviewer, its kind, and then as in [`Self::TEMPLATES`].
    pub const FALLBACK: [&str; 4] = shortages!("reviewer {} is {}, because ");

    /// Whether `template` is one of these, so that a value of it can be a time.
    pub fn says(template: &str) -> bool {
        let mut all = Self::TEMPLATES.iter().chain(&Self::FALLBACK);
        all.any(|known| *known == template)
    }

    /// Whether this shortage still holds at `now`: it says when the quota is renewed, and that
    /// moment is later. Without that time it is not known to last.
    pub fn still_short(&self, now: Timestamp) -> bool {
        self.resets_at
            .as_deref()
            .and_then(|at| at.parse::<Timestamp>().ok())
            .is_some_and(|resets_at| resets_at > now)
    }

    /// What is short, and until when.
    pub fn message(&self) -> Message {
        self.after(&Self::TEMPLATES, &[])
    }

    /// The same for the history, which also names the Reviewer and its kind.
    pub fn fallback(&self, reviewer: &str, kind: &str) -> Message {
        self.after(&Self::FALLBACK, &[reviewer, kind])
    }

    fn after(&self, templates: &[&'static str; 4], beginning: &[&str]) -> Message {
        let mut values = beginning.to_vec();
        values.push(&self.agent_kind);
        let used = self.used_percent.map(|percent| percent.to_string());
        let (Some(used), Some(resets_at)) = (&used, &self.resets_at) else {
            return Message::parts(templates[3], values.into_iter().map(Into::into).collect());
        };
        values.extend([used.as_str(), resets_at.as_str()]);
        let template = match self.window_minutes {
            Some(FIVE_HOURS) => templates[0],
            Some(WEEK) => templates[1],
            _ => templates[2],
        };
        Message::parts(template, values.into_iter().map(Into::into).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(used_percent: f64, minutes: u32, resets_at: &str) -> QuotaWindow {
        QuotaWindow {
            used_percent,
            minutes: Some(minutes),
            resets_at: Some(resets_at.parse().expect("a time")),
        }
    }

    fn quota(is_usable: bool, five_hours: f64, week: f64) -> Quota {
        Quota {
            is_usable,
            windows: vec![
                window(five_hours, FIVE_HOURS, "2026-12-31T09:00:00Z"),
                window(week, WEEK, "2027-01-05T09:00:00Z"),
            ],
        }
    }

    #[test]
    fn each_window_is_short_from_90_percent_on() {
        for (is_usable, five_hours, week, expected) in [
            (true, 0.0, 0.0, None),
            (true, 89.9, 89.9, None),
            (true, 90.0, 10.0, Some((300, 90, "2026-12-31T09:00:00Z"))),
            (true, 10.0, 99.6, Some((WEEK, 99, "2027-01-05T09:00:00Z"))),
            // Not before both have begun anew.
            (true, 95.0, 92.0, Some((WEEK, 92, "2027-01-05T09:00:00Z"))),
            (false, 100.0, 16.0, Some((300, 100, "2026-12-31T09:00:00Z"))),
        ] {
            let shortage = quota(is_usable, five_hours, week).shortage("codex");
            let expected = expected.map(|(minutes, percent, resets_at)| Shortage {
                agent_kind: "codex".to_string(),
                used_up: !is_usable,
                used_percent: Some(percent),
                window_minutes: Some(minutes),
                resets_at: Some(resets_at.to_string()),
            });
            assert_eq!(shortage, expected, "{five_hours}% and {week}%");
        }
    }

    #[test]
    fn an_agent_that_cannot_work_is_short_whatever_its_windows_say() {
        let shortage = quota(false, 20.0, 30.0).shortage("codex").expect("short");
        assert!(shortage.used_up);
        assert_eq!((shortage.used_percent, shortage.resets_at), (None, None));
    }

    #[test]
    fn a_shortage_lasts_until_its_renewal_time() {
        let at: Timestamp = "2026-12-31T09:00:00Z".parse().expect("a time");
        let before: Timestamp = "2026-12-31T08:59:59Z".parse().expect("a time");
        let after: Timestamp = "2026-12-31T09:00:01Z".parse().expect("a time");
        let shortage = Shortage {
            agent_kind: "codex".to_string(),
            used_up: false,
            used_percent: Some(93),
            window_minutes: Some(FIVE_HOURS),
            resets_at: Some("2026-12-31T09:00:00Z".to_string()),
        };
        assert!(shortage.still_short(before));
        assert!(!shortage.still_short(at));
        assert!(!shortage.still_short(after));
        let no_time = Shortage {
            resets_at: None,
            ..shortage
        };
        assert!(!no_time.still_short(before));
    }

    #[test]
    fn a_shortage_says_what_is_short_and_until_when() {
        let at = "2026-12-31T09:00:00Z";
        let say = |minutes, resets_at: Option<&str>| {
            let shortage = Shortage {
                agent_kind: "codex".to_string(),
                used_up: false,
                used_percent: Some(93),
                window_minutes: minutes,
                resets_at: resets_at.map(str::to_string),
            };
            let fallback = shortage.fallback("review-1", "pi").to_string();
            let message = shortage.message().to_string();
            assert_eq!(
                fallback,
                format!("reviewer review-1 is pi, because {message}")
            );
            message
        };
        let rest = "quota, which is renewed at 2026-12-31T09:00:00Z";
        assert_eq!(
            say(Some(300), Some(at)),
            format!("codex has used 93% of its 5-hour {rest}")
        );
        assert_eq!(
            say(Some(WEEK), Some(at)),
            format!("codex has used 93% of its weekly {rest}")
        );
        for minutes in [Some(60), None] {
            assert_eq!(
                say(minutes, Some(at)),
                format!("codex has used 93% of its {rest}")
            );
        }
        assert_eq!(
            say(Some(300), None),
            "codex has too little of its quota left"
        );
    }
}
