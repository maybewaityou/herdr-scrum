//! Automatic Review: how far it has come with an item in Review.
//!
//! It takes an item from its Completion Report to the point where a human is
//! needed: the DoD checks, a Reviewer, and a limited number of Reworks
//! (ADR 0002). Several processes carry it, one after the other, so everything
//! the next one has to know is in here.

use serde::Serialize;

use super::{CheckRound, ItemReview};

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
    /// The item has to go back for Rework. That ends its visit to Review, and
    /// this Automatic Review with it.
    Returning,
    /// Over: the Reviewer approved, and a human accepts.
    Approved,
    /// Over: a human has to decide what comes next. See [`StopCause`].
    Stopped,
}

impl AutoReviewStep {
    pub const ALL: [Self; 6] = [
        Self::Checking,
        Self::Asking,
        Self::Reviewing,
        Self::Returning,
        Self::Approved,
        Self::Stopped,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Checking => "checking",
            Self::Asking => "asking",
            Self::Reviewing => "reviewing",
            Self::Returning => "returning",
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
            Self::Returning => "returning for Rework",
            Self::Approved => "agent approved",
            Self::Stopped => "needs you",
        }
    }
}

/// Why Automatic Review stopped before a Reviewer approved the item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StopCause {
    /// The work is what it was when it was last returned.
    NoNewCommit,
    /// It was not accepted, and `review.max_rework` allows no other Rework.
    ReworkLimit,
    /// The Reviewer is gone, or has stopped, and did not judge the item.
    NoVerdict,
    /// The checks were interrupted.
    NoCheckResult,
    /// A Reviewer could not be started, or the item could not be returned.
    Failed,
}

impl StopCause {
    pub const ALL: [Self; 5] = [
        Self::NoNewCommit,
        Self::ReworkLimit,
        Self::NoVerdict,
        Self::NoCheckResult,
        Self::Failed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoNewCommit => "no_new_commit",
            Self::ReworkLimit => "rework_limit",
            Self::NoVerdict => "no_verdict",
            Self::NoCheckResult => "no_check_result",
            Self::Failed => "failed",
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
    /// The commit in the checkout when the step began; `None` without Git.
    pub commit: Option<String>,
    /// The review round of the Reviewer it started.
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
}

impl AutoReview {
    /// What the note of a stopped one can say. `{}` stands for a value.
    pub const CHECKS_FAILED: &str = "DoD checks failed: {}";
    pub const NOT_STARTED: &str = "cannot start a Reviewer: {}";
    pub const REJECTED: &str = "{} rejected it: {}";
    pub const REJECTED_SILENTLY: &str = "{} rejected it";
    pub const ASKING_INTERRUPTED: &str = "starting a Reviewer was interrupted";
    pub const RETURNING_INTERRUPTED: &str = "returning it for Rework was interrupted";
    const NOTES: [&str; 8] = [
        Self::CHECKS_FAILED,
        Self::NOT_STARTED,
        Self::ASKING_INTERRUPTED,
        Self::RETURNING_INTERRUPTED,
        CheckRound::STOPPED,
        CheckRound::NEVER_RAN,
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
            AutoReviewStep::Asking | AutoReviewStep::Returning
        )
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
            .into_iter()
            .find_map(|template| Some((template, values_in(template, note)?)))
    }

    /// Why it stopped, in one sentence.
    pub fn stopped_because(&self) -> String {
        let (template, note) = self.detail().unwrap_or_default();
        template.replace("{}", &note)
    }
}

/// What stands for each `{}` when `text` was made of `template`.
fn values_in(template: &str, text: &str) -> Option<Vec<String>> {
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
            (CheckRound::NEVER_RAN, Some(vec![])),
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
}
