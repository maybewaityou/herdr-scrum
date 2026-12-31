use serde::{Deserialize, Serialize};
use std::str::FromStr;

use super::difficulty::Difficulty;
use super::machine::machine_name;
use super::status::{ParseStatusError, Status};
use super::steps::Steps;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Story,
    #[default]
    Task,
    Bug,
    /// A change to what the work itself needs: tools, CI, builds, deployment.
    Infra,
    Spike,
    /// A retrospective action item: an improvement to how the team works.
    Improvement,
}

impl ItemKind {
    pub const ALL: [ItemKind; 6] = [
        ItemKind::Story,
        ItemKind::Task,
        ItemKind::Bug,
        ItemKind::Infra,
        ItemKind::Spike,
        ItemKind::Improvement,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ItemKind::Story => "story",
            ItemKind::Task => "task",
            ItemKind::Bug => "bug",
            ItemKind::Infra => "infra",
            ItemKind::Spike => "spike",
            ItemKind::Improvement => "improvement",
        }
    }

    /// What the board calls it. The database, JSON and the commands have [`Self::as_str`].
    pub fn label(self) -> &'static str {
        match self {
            ItemKind::Story => "feature",
            ItemKind::Task => "task",
            ItemKind::Bug => "fix",
            ItemKind::Infra => "infra",
            ItemKind::Spike => "spike",
            ItemKind::Improvement => "improve",
        }
    }
}

impl std::fmt::Display for ItemKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ItemKind {
    type Err = ParseStatusError;

    /// Also takes `feature` and `fix`, which is how people call a story and a bug.
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "story" | "feature" => Ok(ItemKind::Story),
            "task" => Ok(ItemKind::Task),
            "bug" | "fix" => Ok(ItemKind::Bug),
            "infra" => Ok(ItemKind::Infra),
            "spike" => Ok(ItemKind::Spike),
            "improvement" => Ok(ItemKind::Improvement),
            other => Err(ParseStatusError(other.to_string())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockedBy {
    Agent,
    Human,
}

impl BlockedBy {
    pub fn as_str(self) -> &'static str {
        match self {
            BlockedBy::Agent => "agent",
            BlockedBy::Human => "human",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "agent" => Some(BlockedBy::Agent),
            "human" => Some(BlockedBy::Human),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    pub id: i64,
    pub board_id: i64,
    pub key: String,
    pub kind: ItemKind,
    pub title: String,
    pub description: Option<String>,
    pub acceptance: Option<String>,
    pub status: Status,
    pub priority: u8,
    pub points: Option<u32>,
    /// How hard it is to get right. Only an item of which somebody has said so has it in JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub difficulty: Option<Difficulty>,
    pub sprint_id: Option<i64>,
    pub workspace_id: Option<String>,
    pub pane_id: Option<String>,
    /// Herdr tab created for this item in shared-workspace mode.
    pub tab_id: Option<String>,
    pub agent_name: Option<String>,
    pub blocked_by: Option<BlockedBy>,
    pub labels: Vec<String>,
    pub external_ref: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
    /// Set when the item is soft-archived and hidden from normal lists.
    #[serde(default)]
    pub archived_at: Option<String>,
    /// Manual position inside the item's status + priority group.
    #[serde(default)]
    pub rank: i64,
    /// Parent item id for epics/subtasks.
    #[serde(default)]
    pub parent_id: Option<i64>,
    /// Due date as `YYYY-MM-DD`.
    #[serde(default)]
    pub due_on: Option<String>,
    /// Optional estimate in minutes.
    #[serde(default)]
    pub estimate_minutes: Option<u32>,
    /// Time spent so far, in minutes.
    #[serde(default)]
    pub spent_minutes: Option<u32>,
    /// Whether the item directly serves its sprint's Sprint Goal.
    #[serde(default)]
    pub goal_item: bool,
    /// The Base Branch: where the item's worktree branch was cut from and is
    /// merged back into. Recorded by a start in `worktree` mode.
    #[serde(default)]
    pub base_branch: Option<String>,
    /// Name of the Machine that the item is assigned to.
    #[serde(default)]
    pub machine: Option<String>,
    /// Whether the item is always worked on in a worktree of its own, whatever
    /// `workspace_mode` its board has. Only an item that has this says so in JSON.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub always_worktree: bool,
    /// The branch that its worktree is on, if the Main Machine of its board has chosen that.
    /// Without one, it is called after the board and the item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// True while a human has asked for rework and the linked agent has not
    /// yet reported `working`/`blocked` for the new run. Internal state; not
    /// part of the JSON contract.
    #[serde(skip)]
    pub awaiting_agent_work: bool,
}

impl Item {
    pub fn points_label(&self) -> String {
        self.points
            .map(|points| format!("{points}pt"))
            .unwrap_or_else(|| "-".to_string())
    }

    pub fn priority_label(&self) -> String {
        format!("P{}", self.priority)
    }

    /// Where in Herdr somebody works on the item: the agent, or else its pane, tab or
    /// workspace.
    pub fn linked_to(&self) -> Option<&str> {
        let link = self.agent_name.as_deref();
        let link = link.or(self.pane_id.as_deref()).or(self.tab_id.as_deref());
        link.or(self.workspace_id.as_deref())
    }

    /// Whether somebody is working on the item, or was until it got Blocked.
    pub fn is_being_worked_on(&self) -> bool {
        self.archived_at.is_none() && matches!(self.status, Status::InProgress | Status::Blocked)
    }

    /// Whether it is in the Review column.
    pub fn is_in_review(&self) -> bool {
        self.archived_at.is_none() && self.status == Status::Review
    }
}

#[derive(Debug, Clone)]
pub struct NewItem {
    pub kind: ItemKind,
    pub title: String,
    pub description: Option<String>,
    pub acceptance: Option<String>,
    pub priority: u8,
    pub points: Option<u32>,
    pub difficulty: Option<Difficulty>,
    pub labels: Vec<String>,
    pub external_ref: Option<String>,
    pub workspace_id: Option<String>,
    pub pane_id: Option<String>,
    pub tab_id: Option<String>,
    pub agent_name: Option<String>,
    pub due_on: Option<String>,
    pub estimate_minutes: Option<u32>,
    pub spent_minutes: Option<u32>,
    pub goal_item: bool,
    /// Name of the Machine that the item is assigned to.
    pub machine: Option<String>,
}

impl NewItem {
    pub fn validate(&self) -> Result<(), DomainError> {
        if self.title.trim().is_empty() {
            return Err(DomainError::EmptyTitle);
        }
        if !(1..=5).contains(&self.priority) {
            return Err(DomainError::InvalidPriority);
        }
        if let Some(points) = self.points
            && points > 100
        {
            return Err(DomainError::InvalidPoints);
        }
        if let Some(machine) = &self.machine {
            machine_name(machine)?;
        }
        Ok(())
    }

    /// The title of an item that is made of `text`: its first line, cut if that is long.
    pub fn title_of(text: &str) -> String {
        const LONGEST: usize = 100;
        let line = text.trim().lines().next().unwrap_or_default().trim_end();
        if line.chars().count() <= LONGEST {
            return line.to_string();
        }
        line.chars().take(LONGEST - 3).collect::<String>() + "..."
    }

    /// Whether it says where in Herdr somebody works on the item.
    pub fn is_linked(&self) -> bool {
        self.workspace_id.is_some()
            || self.pane_id.is_some()
            || self.tab_id.is_some()
            || self.agent_name.is_some()
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DomainError {
    #[error("title must not be empty")]
    EmptyTitle,
    #[error("priority must be between 1 and 5")]
    InvalidPriority,
    #[error("points must be between 0 and 100")]
    InvalidPoints,
    #[error("the difficulty must be one of {}", Difficulty::names())]
    UnknownDifficulty,
    #[error("the name of a machine must be 1 to 32 lowercase letters, digits or hyphens")]
    InvalidMachineName,
    #[error("the steps must be two numbers like 2/5: how many are done, and how many there are")]
    NotSteps,
    #[error("there must be 1 to {most} steps, not {0}", most = Steps::MOST)]
    WrongNumberOfSteps(u32),
    #[error("{done} steps cannot be done if there are only {total}")]
    MoreStepsDoneThanThereAre { done: u32, total: u32 },
}
