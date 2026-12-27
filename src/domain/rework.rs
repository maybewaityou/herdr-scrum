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
}
