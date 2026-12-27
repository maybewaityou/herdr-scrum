//! Rework: an item that went back from Review to In Progress.

use super::{EventKind, ItemEvent, Status};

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
        Some(Self {
            at: event.at.clone(),
            by,
            reason: event.note.clone().unwrap_or_default(),
        })
    }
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
}
