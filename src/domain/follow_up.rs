//! What agents leave on an item for later.

use serde::{Deserialize, Serialize};

use super::Wording;

/// Who found a [`FollowUp`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FollowUpSource {
    /// It came with a Completion Report.
    Developer,
    /// It came with an approval.
    Reviewer,
}

impl FollowUpSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Developer => "developer",
            Self::Reviewer => "reviewer",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [Self::Developer, Self::Reviewer]
            .into_iter()
            .find(|source| source.as_str() == value)
    }
}

/// What the human has decided about a [`FollowUp`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FollowUpState {
    /// Nothing yet.
    Open,
    /// It is an item of its own now, see [`FollowUp::filed_as`].
    Filed,
    /// Nothing will be done about it.
    Dismissed,
}

impl FollowUpState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Filed => "filed",
            Self::Dismissed => "dismissed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [Self::Open, Self::Filed, Self::Dismissed]
            .into_iter()
            .find(|state| state.as_str() == value)
    }
}

/// A suggestion or a limitation that does not stand in the way of accepting an item, but
/// is worth handling later. Only the human decides what becomes of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowUp {
    pub id: i64,
    /// Key of the item that it was found on. Items go by their keys here because a
    /// backup has the same form.
    pub item: String,
    pub item_title: String,
    pub text: String,
    pub source: FollowUpSource,
    /// The name of the agent; `None` if somebody else gave the Completion Report.
    pub agent: Option<String>,
    pub created_at: String,
    pub state: FollowUpState,
    /// Key of the item that was made of it.
    pub filed_as: Option<String>,
    /// When the human decided.
    pub settled_at: Option<String>,
}

impl FollowUp {
    pub fn is_open(&self) -> bool {
        self.state == FollowUpState::Open
    }

    /// Who it is from, with the name of the agent, such as `Reviewer review-s-12`.
    pub fn author(&self, words: Wording) -> String {
        let role = match (self.source, &self.agent) {
            (FollowUpSource::Reviewer, _) => "Reviewer",
            (FollowUpSource::Developer, Some(_)) => "Developer Agent",
            (FollowUpSource::Developer, None) => "Completion Report",
        };
        let role = words.say(role, &[]);
        match &self.agent {
            Some(agent) => format!("{role} {agent}"),
            None => role,
        }
    }
}
