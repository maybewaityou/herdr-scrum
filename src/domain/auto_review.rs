//! Automatic Review: how far it has come with an item in Review.
//!
//! It takes an item from its Completion Report to the point where a human is
//! needed: the DoD checks, a Reviewer, and a limited number of Reworks
//! (ADR 0002). With `review.auto_done` it also accepts what the Reviewer
//! approved (ADR 0003). Several processes carry it, one after the other, so
//! everything the next one has to know is in here.

use serde::Serialize;

use super::{Assignment, CheckRound, EventKind, ItemEvent, ItemFinalize, ItemReview, Waiting};

/// What happens to the item now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoReviewStep {
    /// The Definition of Done checks run, or are about to: see the check round.
    Checking,
    /// A Reviewer has to be started.
    Asking,
    /// The Reviewer is at work: see the review round.
    Reviewing,
    /// The Reviewer has stopped or is gone without a verdict, and a process has to find out
    /// whether its quota is used up. Then the fallback of the settings reviews instead.
    CheckingQuota,
    /// The item has to go back for Rework: it was not approved, or it was accepted
    /// and could not be merged without a change to it. That ends its visit to Review,
    /// and this Automatic Review with it.
    Returning,
    /// The Reviewer approved, and the item has to be accepted as if a human did.
    /// That may take the checks and a Finalizer.
    Accepting,
    /// Over: the Reviewer approved, and a human accepts.
    Approved,
    /// Over: a human has to decide what comes next. See [`StopCause`].
    Stopped,
}

impl AutoReviewStep {
    pub const ALL: [Self; 8] = [
        Self::Checking,
        Self::Asking,
        Self::Reviewing,
        Self::CheckingQuota,
        Self::Returning,
        Self::Accepting,
        Self::Approved,
        Self::Stopped,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Checking => "checking",
            Self::Asking => "asking",
            Self::Reviewing => "reviewing",
            Self::CheckingQuota => "checking_quota",
            Self::Returning => "returning",
            Self::Accepting => "accepting",
            Self::Approved => "approved",
            Self::Stopped => "stopped",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|step| step.as_str() == value)
    }

    /// Label for cards and details.
    pub fn label(self) -> &'static str {
        match self {
            Self::Checking => "checking",
            Self::Asking => "starting a Reviewer",
            Self::Reviewing => "reviewing",
            Self::CheckingQuota => "checking the quota",
            Self::Returning => "returning for Rework",
            Self::Accepting => "accepting",
            Self::Approved => "agent approved",
            Self::Stopped => "needs you",
        }
    }
}

/// Why Automatic Review stopped before it was through with the item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StopCause {
    /// The work is what it was when it was last returned.
    NoNewCommit,
    /// It was not accepted or not merged, and `review.max_rework` allows no other
    /// Rework.
    ReworkLimit,
    /// The Reviewer is gone, or has stopped, and did not judge the item.
    NoVerdict,
    /// The checks were interrupted.
    NoCheckResult,
    /// A Reviewer could not be started, or the item could not be returned.
    Failed,
    /// The Reviewer approved the item, and it could not be accepted.
    NotAccepted,
    /// The work was done on another Machine, and its worktree here is not ready. Nobody can
    /// check or judge it there, which the human has to know wherever Automatic Review is off,
    /// too.
    NotPrepared,
}

impl StopCause {
    pub const ALL: [Self; 7] = [
        Self::NoNewCommit,
        Self::ReworkLimit,
        Self::NoVerdict,
        Self::NoCheckResult,
        Self::Failed,
        Self::NotAccepted,
        Self::NotPrepared,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoNewCommit => "no_new_commit",
            Self::ReworkLimit => "rework_limit",
            Self::NoVerdict => "no_verdict",
            Self::NoCheckResult => "no_check_result",
            Self::Failed => "failed",
            Self::NotAccepted => "not_accepted",
            Self::NotPrepared => "not_prepared",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|cause| cause.as_str() == value)
    }

    /// A sentence that the TUI translates; `{}` stands for the note.
    pub fn template(self) -> &'static str {
        match self {
            Self::NoNewCommit => "reported without a new commit since the Rework",
            Self::ReworkLimit => "no automatic Rework left; {}",
            Self::NoVerdict => "{} ended without a verdict",
            Self::NoCheckResult => "the DoD checks have no result: {}",
            Self::Failed => "{}",
            Self::NotAccepted => "approved, but it could not be accepted: {}",
            Self::NotPrepared => "its worktree could not be prepared: {}",
        }
    }
}

/// The Automatic Review of one visit to Review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AutoReview {
    #[serde(skip)]
    pub id: i64,
    #[serde(skip)]
    pub item_id: i64,
    pub step: AutoReviewStep,
    pub requested_at: String,
    /// The commit in the checkout when the step began, or the approved one when
    /// it is accepted; `None` without Git.
    pub commit: Option<String>,
    /// The review round of the Reviewer it started, or whose approval it acts on.
    #[serde(skip)]
    pub review_id: Option<i64>,
    /// What the Developer Agent is told when the item goes back.
    pub reason: Option<String>,
    pub stop_cause: Option<StopCause>,
    pub note: Option<String>,
    /// When some process set out to do the step, or the Reviewer began.
    pub opened_at: Option<String>,
    /// The tab that was last opened to do a step.
    pub workspace_id: Option<String>,
    pub tab_id: Option<String>,
    /// Whether the configured Reviewer was asked once more after it stopped without a verdict
    /// and its quota was there again.
    #[serde(skip)]
    pub quota_retried: bool,
}

impl AutoReview {
    /// What the note of a stopped one can say. `{}` stands for a value.
    pub const CHECKS_FAILED: &str = "DoD checks failed: {}";
    pub const NOT_STARTED: &str = "cannot start a Reviewer: {}";
    pub const REJECTED: &str = "{} rejected it: {}";
    pub const REJECTED_SILENTLY: &str = "{} rejected it";
    pub const ASKING_INTERRUPTED: &str = "starting a Reviewer was interrupted";
    pub const RETURNING_INTERRUPTED: &str = "returning it for Rework was interrupted";
    pub const ACCEPTING_INTERRUPTED: &str = "accepting it was interrupted";
    pub const CHANGED: &str = "its checkout is not at the reviewed commit {} any more";
    pub const UNCOMMITTED: &str = "its checkout has uncommitted changes";
    pub const UNKNOWN_COMMIT: &str = "it is not known which commit was reviewed";
    pub const DOD_UNMET: &str = "it does not meet the Definition of Done: {}";
    pub const REPORTED_AGAIN: &str = "it was reported again after its review";
    pub const OPEN_DEPENDENCIES: &str = "it depends on unfinished items: {}";
    pub const NOT_MERGED: &str = "the merge failed: {}";
    /// Without its length, like [`EventKind::ALL`].
    pub const NOTES: &[&str] = &[
        Assignment::Start.waiting(),
        Assignment::Review.waiting(),
        Assignment::Rework.waiting(),
        Assignment::Finalize.waiting(),
        Self::CHECKS_FAILED,
        Self::NOT_STARTED,
        Self::ASKING_INTERRUPTED,
        Self::RETURNING_INTERRUPTED,
        Self::ACCEPTING_INTERRUPTED,
        Self::CHANGED,
        Self::UNCOMMITTED,
        Self::UNKNOWN_COMMIT,
        Self::DOD_UNMET,
        Self::REPORTED_AGAIN,
        Self::OPEN_DEPENDENCIES,
        Self::NOT_MERGED,
        ItemFinalize::NOTHING_TO_MERGE_FROM,
        ItemFinalize::CHECKED_OUT_BY_OTHERS,
        ItemFinalize::NOT_STARTED_BY_BOARD,
        ItemFinalize::OWN_BASE_BRANCH,
        ItemFinalize::REPOSITORY_AWAY,
        CheckRound::STOPPED,
        CheckRound::NEVER_RAN,
        CheckRound::WORKTREE_GONE,
        CheckRound::WORKTREE_ELSEWHERE,
        CheckRound::IN_CHECKOUT_OF_OTHERS,
        CheckRound::WORKTREE_LOCKED,
        CheckRound::WORKTREE_LOCKED_NO_REASON,
        Self::REJECTED,
        Self::REJECTED_SILENTLY,
    ];

    /// Whether the step needs a process of its own, and none has set out yet.
    pub fn is_waiting(&self) -> bool {
        self.needs_process() && self.opened_at.is_none()
    }

    /// Whether a process has to do the step. The others wait for something.
    pub fn needs_process(&self) -> bool {
        matches!(
            self.step,
            AutoReviewStep::Asking
                | AutoReviewStep::CheckingQuota
                | AutoReviewStep::Returning
                | AutoReviewStep::Accepting
        )
    }

    /// Whether it goes on without a human. Otherwise it is over.
    pub fn is_under_way(&self) -> bool {
        !matches!(
            self.step,
            AutoReviewStep::Approved | AutoReviewStep::Stopped
        )
    }

    /// Whether it is about accepting the item, which `review.auto_done` allows
    /// even where Automatic Review is off.
    pub fn is_acceptance(&self) -> bool {
        self.step == AutoReviewStep::Accepting || self.stop_cause == Some(StopCause::NotAccepted)
    }

    /// Whether it waits for the verdict of `round` no longer: the Reviewer has
    /// stopped without one. That can still come until a human goes on.
    pub fn gave_up_on(&self, round: &ItemReview) -> bool {
        round.is_pending()
            && self.review_id == Some(round.id)
            && self.stop_cause == Some(StopCause::NoVerdict)
    }

    /// What there is to know besides the label, like [`super::CheckRound::detail`].
    pub fn detail(&self) -> Option<(&'static str, String)> {
        if let Some(cause) = self.stop_cause {
            return Some((cause.template(), self.note.clone().unwrap_or_default()));
        }
        if self.is_waiting() {
            return Some(("the next sync does it", String::new()));
        }
        let tab = self.tab_id.clone().filter(|_| self.needs_process())?;
        Some(("tab {}", tab))
    }

    /// The template that the note was made of, for the TUI to translate, and the
    /// values. `None` for a note in other words, such as an error.
    pub fn note_template(&self) -> Option<(&'static str, Vec<String>)> {
        let note = self.note.as_deref()?;
        Self::NOTES
            .iter()
            .find_map(|template| Some((*template, values_in(template, note)?)))
    }

    /// The agent that has kept it from going on, by waiting for the human instead
    /// of taking its brief.
    pub fn waiting_agent(&self) -> Option<Waiting> {
        self.stop_cause?;
        Waiting::parse(self.note.as_deref()?)
    }

    /// Why it stopped, in one sentence.
    pub fn stopped_because(&self) -> String {
        let (template, note) = self.detail().unwrap_or_default();
        template.replace("{}", &note)
    }
}

/// The event by which an item was accepted without a human, while that holds: its
/// Finalizer is at work, or the item is Done.
pub fn automatic_acceptance(events: &[ItemEvent]) -> Option<&ItemEvent> {
    let last = events.iter().rev().find(|event| match event.event_kind() {
        // It only carries out what was decided before.
        Some(EventKind::Finalized) => false,
        // For an automatic acceptance, `AutoAccepted` follows the request.
        Some(
            EventKind::AutoAccepted
            | EventKind::FinalizeRequested
            | EventKind::FinalizeCancelled
            | EventKind::FinalizeAborted
            | EventKind::FinalizeFailed,
        ) => true,
        _ => event.to_status.is_some() && event.to_status != event.from_status,
    })?;
    last.is(EventKind::AutoAccepted).then_some(last)
}

/// What stands for each `{}` when `text` was made of `template`.
pub(super) fn values_in(template: &str, text: &str) -> Option<Vec<String>> {
    let mut parts = template.split("{}");
    let mut rest = text.strip_prefix(parts.next()?)?;
    let mut values = Vec::new();
    let mut parts = parts.peekable();
    while let Some(part) = parts.next() {
        let (value, after) = if parts.peek().is_none() {
            (rest.strip_suffix(part)?, "")
        } else {
            rest.split_once(part)?
        };
        values.push(value.to_string());
        rest = after;
    }
    rest.is_empty().then_some(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_taken_apart_for_the_translation() {
        for (note, expected) in [
            ("DoD checks failed: a, b", Some(vec!["a, b"])),
            (
                "review-1 rejected it: no: tests",
                Some(vec!["review-1", "no: tests"]),
            ),
            ("review-1 rejected it", Some(vec!["review-1"])),
            (
                "cannot start a Reviewer: x rejected it: y",
                Some(vec!["x rejected it: y"]),
            ),
            (
                "the Reviewer codex is Waiting for Approval in ~/demo; \
                 answer it (`f` on the board), then start the review again (`v`)",
                Some(vec!["codex", "~/demo", "`f`", "`v`"]),
            ),
            (CheckRound::NEVER_RAN, Some(vec![])),
            (
                "S-1 cannot be checked: its branch has no worktree here; open it again with \
                 `git -C '/a: b' worktree add`",
                Some(vec!["S-1", "git -C '/a: b' worktree add"]),
            ),
            (AutoReview::UNCOMMITTED, Some(vec![])),
            (
                "it depends on unfinished items: S-2, S-3",
                Some(vec!["S-2, S-3"]),
            ),
            (
                "the merge failed: 2 tests: a, b",
                Some(vec!["2 tests: a, b"]),
            ),
            (
                "its checkout is not at the reviewed commit 1a2b3c4 any more",
                Some(vec!["1a2b3c4"]),
            ),
            ("dev is Waiting for Approval", None),
        ] {
            let review = AutoReview {
                id: 1,
                item_id: 1,
                step: AutoReviewStep::Stopped,
                requested_at: String::new(),
                commit: None,
                review_id: None,
                reason: None,
                stop_cause: Some(StopCause::Failed),
                note: Some(note.to_string()),
                opened_at: None,
                workspace_id: None,
                tab_id: None,
                quota_retried: false,
            };
            let parts = review.note_template();
            let values = parts.as_ref().map(|(_, values)| values.clone());
            let expected = expected.map(|values| values.into_iter().map(String::from).collect());
            assert_eq!(values, expected, "{note}");
            if let Some((template, values)) = parts {
                let text = values.iter().fold(template.to_string(), |text, value| {
                    text.replacen("{}", value, 1)
                });
                assert_eq!(text, note);
            }
        }
    }

    #[test]
    fn an_acceptance_is_automatic_until_somebody_else_decides() {
        use crate::domain::Status::{self, Done, InProgress, Review};
        let accepted = |kinds: &[(EventKind, Status, Status)]| {
            let events: Vec<ItemEvent> = kinds
                .iter()
                .zip(1..)
                .map(|((kind, from, to), id)| ItemEvent {
                    id,
                    item_id: 1,
                    at: String::new(),
                    kind: kind.to_string(),
                    from_status: Some(*from),
                    to_status: Some(*to),
                    note: None,
                    edit: None,
                    extra_changes: None,
                    from_machine: None,
                    rework: None,
                })
                .collect();
            automatic_acceptance(&events).map(|event| event.id)
        };
        let requested = (EventKind::FinalizeRequested, Review, Review);
        let automatic = (EventKind::AutoAccepted, Review, Review);
        let failed = (EventKind::FinalizeFailed, Review, Review);
        let finalized = (EventKind::Finalized, Review, Done);
        let edited = (EventKind::Edited, Done, Done);
        assert_eq!(accepted(&[requested, automatic]), Some(2));
        assert_eq!(accepted(&[requested, automatic, finalized]), Some(2));
        assert_eq!(
            accepted(&[(EventKind::AutoAccepted, Review, Done), edited]),
            Some(1)
        );

        // The human tries again after a failed merge, or takes the item back.
        assert_eq!(accepted(&[requested, automatic, failed]), None);
        assert_eq!(
            accepted(&[requested, automatic, failed, requested, finalized]),
            None
        );
        let reopened = (EventKind::Moved, Done, InProgress);
        assert_eq!(accepted(&[requested, automatic, finalized, reopened]), None);
        assert_eq!(accepted(&[(EventKind::Moved, Review, Done)]), None);
        assert_eq!(accepted(&[]), None);
    }
}
