//! Which status an item can go to from which.

use super::status::Status;

/// Scrum transitions are intentionally narrow: an item reaches Done only
/// through Review, and a sprint never silently extends an item's status.
pub fn can_transition(from: Status, to: Status) -> bool {
    use Status::*;

    matches!(
        (from, to),
        (Backlog, Ready)
            | (Backlog, Cancelled)
            | (Ready, Backlog)
            | (Ready, InProgress)
            | (Ready, Cancelled)
            | (InProgress, Ready)
            | (InProgress, Blocked)
            | (InProgress, Review)
            | (InProgress, Cancelled)
            | (Blocked, InProgress)
            | (Blocked, Review)
            | (Blocked, Cancelled)
            | (Review, InProgress)
            | (Review, Blocked)
            | (Review, Done)
            | (Done, InProgress)
            | (Cancelled, Backlog)
    )
}

pub fn allowed_transitions(from: Status) -> Vec<Status> {
    Status::ALL
        .into_iter()
        .filter(|to| can_transition(from, *to))
        .collect()
}

pub fn ensure_transition(from: Status, to: Status) -> Result<(), TransitionError> {
    if can_transition(from, to) {
        Ok(())
    } else {
        Err(TransitionError::Invalid { from, to })
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TransitionError {
    #[error("cannot move an item from {from} to {to}")]
    Invalid { from: Status, to: Status },
}

#[cfg(test)]
mod tests {
    use super::*;
    use Status::*;

    #[test]
    fn allows_the_scrum_path_to_done() {
        assert!(can_transition(Backlog, Ready));
        assert!(can_transition(Ready, InProgress));
        assert!(can_transition(InProgress, Review));
        assert!(can_transition(Review, Done));
    }

    #[test]
    fn requires_review_before_done() {
        assert!(!can_transition(InProgress, Done));
        assert!(!can_transition(Backlog, Done));
        assert!(!can_transition(Blocked, Done));
    }

    #[test]
    fn supports_blocked_and_reopen() {
        assert!(can_transition(InProgress, Blocked));
        assert!(can_transition(Blocked, InProgress));
        assert!(can_transition(Done, InProgress));
        assert!(can_transition(Cancelled, Backlog));
    }

    #[test]
    fn rejects_skipping_ready() {
        assert!(!can_transition(Backlog, InProgress));
        assert!(!can_transition(Backlog, Review));
    }

    #[test]
    fn lists_allowed_transitions() {
        assert_eq!(
            allowed_transitions(Status::Backlog),
            vec![Status::Ready, Status::Cancelled]
        );
        assert!(allowed_transitions(Status::InProgress).contains(&Status::Review));
        assert!(allowed_transitions(Status::Done).contains(&Status::InProgress));
    }
}
