//! Rework: an item that went back from Review to In Progress.

use serde::{Deserialize, Serialize};

use super::{EventKind, ItemEvent, Status};

/// Why an item came back from Review for Rework. It is kept with the record
/// (`item_event.payload_json`), because the reason itself is in the language of
/// whoever wrote it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReworkKind {
    /// The Reviewer rejected it.
    Review,
    /// The checks of the Definition of Done failed.
    Checks,
    /// It was accepted, and could not be merged without a change to it.
    Merge,
    /// The human returned it.
    Human,
}

impl ReworkKind {
    /// What a card calls it in English.
    pub fn label(self) -> &'static str {
        match self {
            Self::Review => "review",
            Self::Checks => "checks",
            Self::Merge => "merge",
            Self::Human => "by you",
        }
    }
}

/// What a Rework record keeps beside its reason, in `payload_json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReworkDetail {
    /// How it came back. `None` for a record written before this was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ReworkKind>,
    /// The kind of the Reviewer that rejected it, if it is known. So that the
    /// details can name it as the one who returned the item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_kind: Option<String>,
    /// The commit that was not accepted, if it is known. Automatic Review does
    /// not judge it a second time, also after a backup has been restored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

/// Who returned an item.
///
/// Automatic Review only does so a limited number of times, and a Rework the
/// human asks for starts that count again (ADR 0002). The history therefore has
/// an event kind for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReworkBy {
    Human,
    AutomaticReview,
}

impl ReworkBy {
    pub fn event_kind(self) -> EventKind {
        match self {
            ReworkBy::Human => EventKind::ReworkRequested,
            ReworkBy::AutomaticReview => EventKind::AutoReworkRequested,
        }
    }
}

/// One Rework from an item's history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rework {
    pub at: String,
    pub by: ReworkBy,
    /// How it came back, if the record says. Records from older versions have
    /// none, and nothing is guessed from their reason.
    pub kind: Option<ReworkKind>,
    /// The kind of the Reviewer that returned it, if it was one and that is known.
    pub agent_kind: Option<String>,
    /// Why the item was not accepted.
    pub reason: String,
}

impl Rework {
    /// The Rework that `event` records, if it is one.
    pub fn from_event(event: &ItemEvent) -> Option<Self> {
        let by = match event.event_kind()? {
            EventKind::ReworkRequested => ReworkBy::Human,
            EventKind::AutoReworkRequested => ReworkBy::AutomaticReview,
            _ => return None,
        };
        let detail = event.rework.as_ref();
        Some(Self {
            at: event.at.clone(),
            by,
            kind: detail.and_then(|detail| detail.kind),
            agent_kind: detail.and_then(|detail| detail.agent_kind.clone()),
            reason: event.note.clone().unwrap_or_default(),
        })
    }

    /// Who returned it, as `item show --json` says it: the Reviewer agent's kind,
    /// `checks`, `finalizer`, `human`, or `automatic_review` for an old record.
    pub fn by_name(&self) -> String {
        match self.kind {
            Some(ReworkKind::Review) => self
                .agent_kind
                .clone()
                .unwrap_or_else(|| "reviewer".to_string()),
            Some(ReworkKind::Checks) => "checks".to_string(),
            Some(ReworkKind::Merge) => "finalizer".to_string(),
            Some(ReworkKind::Human) => "human".to_string(),
            None => match self.by {
                ReworkBy::Human => "human".to_string(),
                ReworkBy::AutomaticReview => "automatic_review".to_string(),
            },
        }
    }

    /// Who returned it, in English, for the CLI.
    pub fn who_en(&self) -> String {
        match self.kind {
            Some(ReworkKind::Review) => match &self.agent_kind {
                Some(kind) => format!("Reviewer Agent {kind}"),
                None => "Reviewer".to_string(),
            },
            Some(ReworkKind::Checks) => "automatic checks".to_string(),
            Some(ReworkKind::Merge) => "Finalizer".to_string(),
            Some(ReworkKind::Human) => "you".to_string(),
            None => match self.by {
                ReworkBy::Human => "you".to_string(),
                ReworkBy::AutomaticReview => "Automatic Review".to_string(),
            },
        }
    }

    /// What `item show` prints above the reason: the kind when it is known, who
    /// returned it, when, and which time. `at` is the formatted local time.
    pub fn summary_en(&self, at: &str, count: usize) -> String {
        let times = format!("{} time", ordinal(count));
        match self.kind {
            Some(ReworkKind::Human) => format!("{} · {at} · {times}", ReworkKind::Human.label()),
            Some(kind) => format!("{} · {} · {at} · {times}", kind.label(), self.who_en()),
            None => format!("{} returned it · {at} · {times}", self.who_en()),
        }
    }
}

/// The latest Rework since an item was last accepted, and how many there were.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentRework {
    pub latest: Rework,
    pub count: usize,
}

impl CurrentRework {
    /// The latest of `reworks`, and how many there are; `None` if there are none.
    pub fn of(reworks: &[Rework]) -> Option<Self> {
        let latest = reworks.last()?.clone();
        Some(Self {
            latest,
            count: reworks.len(),
        })
    }
}

/// `1st`, `2nd`, `3rd`, `4th`… for how often something happened.
pub fn ordinal(count: usize) -> String {
    let suffix = match (count % 10, count % 100) {
        (1, 11..=13) | (2, 12..=13) | (3, 13) | (0, 10..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{count}{suffix}")
}

/// Every Rework since the item was last accepted, oldest first. What it was
/// returned for before that is settled.
pub fn reworks_since_acceptance(events: &[ItemEvent]) -> Vec<Rework> {
    let accepted = |event: &ItemEvent| event.to_status == Some(Status::Done);
    let start = events.iter().rposition(accepted).map_or(0, |at| at + 1);
    let current = events[start..].iter();
    current.filter_map(Rework::from_event).collect()
}

/// How often Automatic Review has returned an item in a row.
///
/// The count starts again when a human returns or starts the item. Merely moving
/// it to In Progress does not count as that: agents do so as well.
pub fn automatic_reworks(events: &[ItemEvent]) -> usize {
    events.iter().fold(0, |count, event| {
        let to_work = event.to_status == Some(Status::InProgress);
        match event.event_kind() {
            Some(EventKind::AutoReworkRequested) => count + 1,
            Some(EventKind::ReworkRequested) => 0,
            Some(EventKind::Started) if to_work => 0,
            _ => count,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_human_starts_the_count_of_automatic_reworks_again() {
        use EventKind::*;
        use Status::{Blocked, InProgress, Ready, Review};
        let event = |(kind, from, to): (EventKind, Option<Status>, Option<Status>)| ItemEvent {
            id: 0,
            item_id: 1,
            at: "2026-12-26T00:00:00Z".to_string(),
            kind: kind.as_str().to_string(),
            from_status: from,
            to_status: to,
            note: None,
            edit: None,
            extra_changes: None,
            from_machine: None,
            rework: None,
        };
        let auto = (AutoReworkRequested, Some(Review), Some(InProgress));
        for (then, count) in [
            // What agents do between two reviews.
            ((Started, None, None), 2),
            ((Moved, Some(InProgress), Some(Review)), 2),
            ((CompletionReported, None, None), 2),
            ((Unblocked, Some(Blocked), Some(InProgress)), 2),
            ((Moved, Some(Blocked), Some(InProgress)), 2),
            ((Moved, Some(Review), Some(InProgress)), 2),
            // What a human does.
            ((ReworkRequested, Some(Review), Some(InProgress)), 0),
            ((Started, Some(Ready), Some(InProgress)), 0),
        ] {
            let mut events: Vec<ItemEvent> = [auto, auto, then].map(event).into();
            assert_eq!(automatic_reworks(&events), count, "{then:?}");
            events.push(event(auto));
            assert_eq!(automatic_reworks(&events), count + 1, "{then:?}");
        }
        assert_eq!(automatic_reworks(&[]), 0);
    }

    #[test]
    fn an_acceptance_settles_what_the_item_was_returned_for() {
        use Status::{Done, InProgress, Review};
        let event = |(kind, to, note): (EventKind, Status, &str)| ItemEvent {
            id: 0,
            item_id: 1,
            at: "2026-12-26T00:00:00Z".to_string(),
            kind: kind.as_str().to_string(),
            from_status: None,
            to_status: Some(to),
            note: Some(note.to_string()),
            edit: None,
            extra_changes: None,
            from_machine: None,
            rework: None,
        };
        let mut events: Vec<ItemEvent> = [
            (EventKind::ReworkRequested, InProgress, "no tests"),
            (EventKind::Moved, Review, ""),
            (EventKind::AutoReworkRequested, InProgress, "no docs"),
            (EventKind::Moved, Review, ""),
        ]
        .map(event)
        .into();
        let reasons = |events: &[ItemEvent]| -> Vec<(ReworkBy, String)> {
            let reworks = reworks_since_acceptance(events).into_iter();
            reworks.map(|it| (it.by, it.reason)).collect()
        };
        let both = [
            (ReworkBy::Human, "no tests".to_string()),
            (ReworkBy::AutomaticReview, "no docs".to_string()),
        ];
        assert_eq!(reasons(&events), both);

        events.push(event((EventKind::Moved, Done, "")));
        events.push(event((EventKind::Moved, InProgress, "")));
        assert!(reasons(&events).is_empty());
        events.push(event((EventKind::ReworkRequested, InProgress, "it broke")));
        assert_eq!(
            reasons(&events),
            [(ReworkBy::Human, "it broke".to_string())]
        );
    }
    #[test]
    fn a_rework_carries_its_kind_and_who_returned_it() {
        let event =
            |at: &str, kind: EventKind, note: &str, detail: Option<ReworkDetail>| ItemEvent {
                id: 0,
                item_id: 1,
                at: at.to_string(),
                kind: kind.as_str().to_string(),
                from_status: Some(Status::Review),
                to_status: Some(Status::InProgress),
                note: Some(note.to_string()),
                edit: None,
                extra_changes: None,
                from_machine: None,
                rework: detail,
            };
        let review = Rework::from_event(&event(
            "2026-12-26T10:00:00Z",
            EventKind::AutoReworkRequested,
            "no tests",
            Some(ReworkDetail {
                kind: Some(ReworkKind::Review),
                agent_kind: Some("claude".to_string()),
                commit: Some("abc123".to_string()),
            }),
        ))
        .expect("a rework");
        assert_eq!(review.kind, Some(ReworkKind::Review));
        assert_eq!(review.agent_kind.as_deref(), Some("claude"));
        assert_eq!(review.by_name(), "claude");
        assert_eq!(review.who_en(), "Reviewer Agent claude");
        assert_eq!(
            review.summary_en("2026-12-26 10:00", 2),
            "review · Reviewer Agent claude · 2026-12-26 10:00 · 2nd time"
        );

        let old = Rework::from_event(&event(
            "2026-12-26T10:00:00Z",
            EventKind::AutoReworkRequested,
            "no tests",
            None,
        ))
        .expect("an old rework");
        assert_eq!(old.kind, None);
        assert_eq!(old.by_name(), "automatic_review");
        assert_eq!(
            old.summary_en("2026-12-26 10:00", 1),
            "Automatic Review returned it · 2026-12-26 10:00 · 1st time"
        );

        let human = Rework {
            at: String::new(),
            by: ReworkBy::Human,
            kind: Some(ReworkKind::Human),
            agent_kind: None,
            reason: "mine".to_string(),
        };
        assert_eq!(human.by_name(), "human");
        assert_eq!(human.summary_en("at", 1), "by you · at · 1st time");
        let current = CurrentRework::of(&[review.clone(), human]).expect("current");
        assert_eq!(current.count, 2);
        assert_eq!(current.latest.reason, "mine");
        assert_eq!(CurrentRework::of(&[]), None);
    }

    #[test]
    fn the_ordinal_of_a_count() {
        let named: Vec<String> = [1, 2, 3, 4, 10, 11, 12, 13, 21, 22, 23, 101]
            .into_iter()
            .map(ordinal)
            .collect();
        assert_eq!(
            named,
            [
                "1st", "2nd", "3rd", "4th", "10th", "11th", "12th", "13th", "21st", "22nd", "23rd",
                "101st"
            ]
        );
    }
}
