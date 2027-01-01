//! An item with its Kind, its status and the column that it is shown in, and what a new one has to
//! have.

use serde::{Deserialize, Serialize, Serializer};
use std::str::FromStr;

use super::agent_wait::AgentWait;
use super::difficulty::Difficulty;
use super::machine::machine_name;
use super::status::{ParseStatusError, Status};
use super::steps::Steps;

/// Whether `key` is an item key that this program makes: `S-` followed by digits, such as `S-12`.
/// A key goes into commands that agents run, so a message or a backup must not bring any other
/// text.
pub fn is_valid_item_key(key: &str) -> bool {
    let number = key.strip_prefix("S-").unwrap_or_default();
    !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
}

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
    /// Name of the Machine that the item is assigned to, or that has begun to work on it without
    /// that.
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
    /// The agent that is Waiting for Approval, if that is so although the item is in Review; of
    /// several, the one that has waited for the longest. Read it with [`Self::agent_wait`]. It is
    /// about this moment, so a backup does not have it, and [`ShownItem`] is its form in JSON.
    #[serde(skip)]
    pub waiting: Option<AgentWait>,
}

impl Item {
    /// Whether it says where in Herdr somebody works on the item.
    pub fn is_linked(&self) -> bool {
        self.workspace_id.is_some()
            || self.pane_id.is_some()
            || self.tab_id.is_some()
            || self.agent_name.is_some()
    }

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

    /// Whether its status is Review. While one of its agents is Waiting for Approval, it is in
    /// another [column](Self::column) all the same.
    pub fn is_in_review(&self) -> bool {
        self.archived_at.is_none() && self.status == Status::Review
    }

    /// The agent of an item in Review that is Waiting for Approval.
    pub fn agent_wait(&self) -> Option<&AgentWait> {
        self.waiting.as_ref().filter(|_| self.is_in_review())
    }

    /// The column that the item belongs in now, which is what the human gets to see as its
    /// status everywhere.
    ///
    /// That is its status, unless one of its agents is Waiting for Approval in Review: the item
    /// is in Blocked until the agent has an answer. Nothing else changes for it, so whatever
    /// decides what can be done with an item goes by its `status`.
    pub fn column(&self) -> Status {
        match self.agent_wait() {
            Some(_) => Status::Blocked,
            None => self.status,
        }
    }
}

/// An item in the JSON of a command. The status is the [column](Item::column) of the item, as in
/// the lists, and `waiting` says which agent waits if that is not its status.
#[derive(Debug, Clone, Copy)]
pub struct ShownItem<'a>(pub &'a Item);

impl ShownItem<'_> {
    /// For an item in what a command prints: `#[serde(serialize_with = "ShownItem::of")]`.
    pub fn of<S: Serializer>(item: &Item, serializer: S) -> Result<S::Ok, S::Error> {
        ShownItem(item).serialize(serializer)
    }
}

impl Serialize for ShownItem<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Waits<'a> {
            #[serde(flatten)]
            item: Item,
            waiting: &'a AgentWait,
        }
        let Some(waiting) = self.0.agent_wait() else {
            return self.0.serialize(serializer);
        };
        let item = Item {
            status: self.0.column(),
            blocked_by: Some(BlockedBy::Agent),
            ..self.0.clone()
        };
        Waits { item, waiting }.serialize(serializer)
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    use crate::domain::AgentRole;

    #[test]
    fn an_item_key_is_s_and_a_number() {
        for key in ["S-1", "S-12", "S-007"] {
            assert!(is_valid_item_key(key), "{key}");
        }
        for key in [
            "", "S-", "s-1", "T-1", "S-1a", "S-1; rm", " S-1", "S--1", "S-１",
        ] {
            assert!(!is_valid_item_key(key), "{key}");
        }
    }

    fn waiting(status: Status) -> Item {
        let mut item: Item = serde_json::from_value(json!({
            "id": 1, "board_id": 1, "key": "S-1", "kind": ItemKind::Task, "title": "a",
            "status": status, "priority": 1, "labels": [], "created_at": "", "updated_at": "",
            "rank": 0,
        }))
        .expect("an item");
        item.waiting = Some(AgentWait {
            role: AgentRole::Developer,
            agent: Some("scrum-s-1".to_string()),
            since: "2026-12-31T00:00:00Z".to_string(),
            machine: Some("mini".to_string()),
        });
        item
    }

    #[test]
    fn a_wait_changes_the_column_of_items_in_review_only() {
        for status in Status::ALL {
            let mut item = waiting(status);
            let is_in_review = status == Status::Review;
            let column = if is_in_review {
                Status::Blocked
            } else {
                status
            };
            assert_eq!(item.column(), column, "{status}");
            assert_eq!(item.agent_wait().is_some(), is_in_review, "{status}");
            item.archived_at = Some("2026-12-31T00:00:00Z".to_string());
            assert_eq!(item.column(), status, "archived");
        }
    }

    #[test]
    fn commands_say_who_waits_and_backups_have_the_status() {
        let item = waiting(Status::Review);
        let shown = serde_json::to_value(ShownItem(&item)).expect("json");
        assert_eq!(shown["status"], "blocked");
        assert_eq!(shown["blocked_by"], "agent");
        let waits = json!({"role": "developer", "agent": "scrum-s-1",
                           "since": "2026-12-31T00:00:00Z", "machine": "mini"});
        assert_eq!(shown["waiting"], waits);

        let raw = serde_json::to_value(&item).expect("json");
        assert_eq!(raw["status"], "review");
        assert_eq!(raw.get("waiting"), None);
        // Nothing is different about an item that no agent waits for.
        let other = waiting(Status::InProgress);
        let shown: Value = serde_json::to_value(ShownItem(&other)).expect("json");
        assert_eq!(shown, serde_json::to_value(&other).expect("json"));
    }
}
