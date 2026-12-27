//! Rework: an item that went back from Review to In Progress.

use super::{EventKind, ItemEvent};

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
