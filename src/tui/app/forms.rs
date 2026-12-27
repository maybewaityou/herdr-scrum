//! State of the modal forms, pickers and confirmation dialogs.

use std::cell::Cell;

use crate::domain::{GoalOutcome, GoalProgress, ItemKind, Status};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewItemField {
    Title,
    Kind,
    Priority,
    Sprint,
    Points,
    Labels,
    Description,
    Acceptance,
    Create,
}

impl NewItemField {
    const ALL: [Self; 9] = [
        Self::Title,
        Self::Kind,
        Self::Priority,
        Self::Sprint,
        Self::Points,
        Self::Labels,
        Self::Description,
        Self::Acceptance,
        Self::Create,
    ];

    fn index(self) -> usize {
        match self {
            Self::Title => 0,
            Self::Kind => 1,
            Self::Priority => 2,
            Self::Sprint => 3,
            Self::Points => 4,
            Self::Labels => 5,
            Self::Description => 6,
            Self::Acceptance => 7,
            Self::Create => 8,
        }
    }

    fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    fn prev(self) -> Self {
        Self::ALL[(self.index() + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    pub fn is_select(self) -> bool {
        matches!(self, Self::Kind | Self::Priority | Self::Sprint)
    }

    pub fn is_long_text(self) -> bool {
        matches!(self, Self::Description | Self::Acceptance)
    }

    pub fn options(self) -> Option<Vec<&'static str>> {
        match self {
            Self::Kind => Some(ItemKind::ALL.iter().map(|kind| kind.as_str()).collect()),
            Self::Priority => Some(vec!["1", "2", "3", "4", "5"]),
            Self::Sprint => Some(vec!["auto", "current", "backlog"]),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SprintChoice {
    Auto,
    Current,
    Backlog,
}

impl SprintChoice {
    fn index(self) -> usize {
        match self {
            Self::Auto => 0,
            Self::Current => 1,
            Self::Backlog => 2,
        }
    }

    fn from_index(index: usize) -> Self {
        match index % 3 {
            0 => Self::Auto,
            1 => Self::Current,
            _ => Self::Backlog,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Current => "current",
            Self::Backlog => "backlog",
        }
    }
}

/// What a dropdown writes its choice back to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropdownTarget {
    NewItem(NewItemField),
    AgentKind,
}

#[derive(Debug, Clone)]
pub struct Dropdown {
    pub target: DropdownTarget,
    pub title: &'static str,
    pub options: Vec<String>,
    /// Row the cursor is on; changes while navigating.
    pub selected: usize,
    /// Value the form currently holds; stays put until Enter confirms a row.
    pub current: usize,
}

/// Where a text edited in `$EDITOR` goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextTarget {
    NewItem(NewItemField),
    Rework,
    Retro,
}

#[derive(Debug, Clone)]
pub struct TextEditRequest {
    pub target: TextTarget,
    pub initial: String,
}

#[derive(Debug, Clone)]
pub struct MovePicker {
    pub item_key: String,
    pub from: Status,
    pub options: Vec<Status>,
    pub selected: usize,
}

/// Batch move picker for Space-marked items.
#[derive(Debug, Clone)]
pub struct BatchMovePicker {
    pub item_keys: Vec<String>,
    pub options: Vec<Status>,
    pub selected: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartField {
    Agent,
    DryRun,
    Start,
}

/// What the agent form should launch: work on a Ready item, or an independent
/// review of an item in Review. Both paths share the same form and the same
/// background-start machinery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StartMode {
    #[default]
    Start,
    Review,
}

#[derive(Debug, Clone)]
pub struct StartForm {
    /// One item, or every marked one when starting a batch.
    pub item_keys: Vec<String>,
    pub agent_kind: String,
    pub dry_run: bool,
    pub field: StartField,
    pub mode: StartMode,
}

impl StartForm {
    pub(super) fn next_field(&mut self) {
        self.field = match self.field {
            StartField::Agent => StartField::DryRun,
            StartField::DryRun => StartField::Start,
            StartField::Start => StartField::Agent,
        };
    }

    pub(super) fn prev_field(&mut self) {
        self.field = match self.field {
            StartField::Agent => StartField::Start,
            StartField::DryRun => StartField::Agent,
            StartField::Start => StartField::DryRun,
        };
    }

    /// Agent kinds offered by the dropdown. A configured kind that is not in
    /// the built-in herdr list is kept first so it stays selectable.
    pub fn agent_options(&self) -> Vec<String> {
        let mut options: Vec<String> = crate::herdr::AGENT_KINDS
            .iter()
            .map(|kind| (*kind).to_string())
            .collect();
        if !self.agent_kind.is_empty() && !options.iter().any(|kind| kind == &self.agent_kind) {
            options.insert(0, self.agent_kind.clone());
        }
        options
    }

    pub fn agent_index(&self) -> usize {
        self.agent_options()
            .iter()
            .position(|kind| kind == &self.agent_kind)
            .unwrap_or(0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteAction {
    Block,
    Unblock,
}

#[derive(Debug, Clone)]
pub struct NoteForm {
    pub item_key: String,
    pub action: NoteAction,
    pub text: String,
}

/// One-line follow-up prompt sent to the agent linked to an item.
#[derive(Debug, Clone)]
pub struct PromptForm {
    pub item_key: String,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReworkField {
    Reason,
    Send,
}

/// Why an item goes back to its Developer Agent.
#[derive(Debug, Clone)]
pub struct ReworkForm {
    pub item_key: String,
    /// The text that the form was opened with, from a Review or a merge.
    pub suggestion: String,
    pub text: String,
    /// The agent that gets the reason; `None` starts a new one.
    pub running_agent: Option<String>,
    pub field: ReworkField,
    /// First visible line of the reason. Only drawing knows how many lines the
    /// text takes, so it also keeps this in range.
    pub scroll: Cell<u16>,
}

impl ReworkForm {
    /// Typing changes the end of the text, so that part has to be visible.
    pub fn input_char(&mut self, character: char) {
        self.text.push(character);
        self.scroll.set(u16::MAX);
    }

    pub fn backspace(&mut self) {
        self.text.pop();
        self.scroll.set(u16::MAX);
    }

    pub fn scroll_by(&self, lines: i16) {
        self.scroll
            .set(self.scroll.get().saturating_add_signed(lines));
    }

    pub fn switch_field(&mut self) {
        self.field = match self.field {
            ReworkField::Reason => ReworkField::Send,
            ReworkField::Send => ReworkField::Reason,
        };
    }
}

#[derive(Debug, Clone)]
pub struct RenameForm {
    pub text: String,
}

/// Whether the sprint form starts a sprint now or only schedules it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SprintMode {
    #[default]
    StartNow,
    PlanOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SprintField {
    Days,
    Goal,
    Mode,
    Start,
}

#[derive(Debug, Clone)]
pub struct SprintForm {
    pub days: String,
    pub goal: String,
    pub mode: SprintMode,
    pub field: SprintField,
}

impl SprintForm {
    pub fn new(days: u32) -> Self {
        Self {
            days: days.to_string(),
            goal: String::new(),
            mode: SprintMode::StartNow,
            field: SprintField::Days,
        }
    }

    pub fn toggle_mode(&mut self) {
        self.mode = match self.mode {
            SprintMode::StartNow => SprintMode::PlanOnly,
            SprintMode::PlanOnly => SprintMode::StartNow,
        };
    }

    pub(super) fn next_field(&mut self) {
        self.field = match self.field {
            SprintField::Days => SprintField::Goal,
            SprintField::Goal => SprintField::Mode,
            SprintField::Mode => SprintField::Start,
            SprintField::Start => SprintField::Days,
        };
    }

    pub(super) fn prev_field(&mut self) {
        self.field = match self.field {
            SprintField::Days => SprintField::Start,
            SprintField::Goal => SprintField::Days,
            SprintField::Mode => SprintField::Goal,
            SprintField::Start => SprintField::Mode,
        };
    }

    pub(super) fn input_char(&mut self, character: char) {
        match self.field {
            SprintField::Days => {
                if character.is_ascii_digit() {
                    self.days.push(character);
                }
            }
            SprintField::Goal => self.goal.push(character),
            SprintField::Mode | SprintField::Start => {}
        }
    }

    pub(super) fn backspace(&mut self) {
        match self.field {
            SprintField::Days => {
                self.days.pop();
            }
            SprintField::Goal => {
                self.goal.pop();
            }
            SprintField::Mode | SprintField::Start => {}
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SprintEditField {
    Name,
    Days,
    Goal,
    Save,
}

/// Edit form for an active or planned sprint, opened with `E`.
#[derive(Debug, Clone)]
pub struct SprintEditForm {
    pub sprint_id: i64,
    pub name: String,
    pub days: String,
    pub goal: String,
    pub field: SprintEditField,
}

impl SprintEditForm {
    pub(super) fn next_field(&mut self) {
        self.field = match self.field {
            SprintEditField::Name => SprintEditField::Days,
            SprintEditField::Days => SprintEditField::Goal,
            SprintEditField::Goal => SprintEditField::Save,
            SprintEditField::Save => SprintEditField::Name,
        };
    }

    pub(super) fn prev_field(&mut self) {
        self.field = match self.field {
            SprintEditField::Name => SprintEditField::Save,
            SprintEditField::Days => SprintEditField::Name,
            SprintEditField::Goal => SprintEditField::Days,
            SprintEditField::Save => SprintEditField::Goal,
        };
    }

    pub(super) fn input_char(&mut self, character: char) {
        match self.field {
            SprintEditField::Name => self.name.push(character),
            SprintEditField::Days => {
                if character.is_ascii_digit() {
                    self.days.push(character);
                }
            }
            SprintEditField::Goal => self.goal.push(character),
            SprintEditField::Save => {}
        }
    }

    pub(super) fn backspace(&mut self) {
        match self.field {
            SprintEditField::Name => {
                self.name.pop();
            }
            SprintEditField::Days => {
                self.days.pop();
            }
            SprintEditField::Goal => {
                self.goal.pop();
            }
            SprintEditField::Save => {}
        }
    }
}

#[derive(Debug, Clone)]
pub struct CloseSprintPreview {
    pub name: String,
    pub done_points: u32,
    pub done_count: u32,
    pub carryover_count: u32,
    pub archived_count: u32,
    pub archived_points: u32,
    /// The sprint's goal text, if it has one.
    pub goal: Option<String>,
    pub goal_progress: GoalProgress,
    /// Outcome recorded on confirm; `g` cycles it. Pre-filled from the
    /// goal items' progress.
    pub goal_met: Option<GoalOutcome>,
}

impl CloseSprintPreview {
    /// Cycle none -> yes -> partial -> no -> none.
    pub fn cycle_goal_met(&mut self) {
        self.goal_met = match self.goal_met {
            None => Some(GoalOutcome::Yes),
            Some(GoalOutcome::Yes) => Some(GoalOutcome::Partial),
            Some(GoalOutcome::Partial) => Some(GoalOutcome::No),
            Some(GoalOutcome::No) => None,
        };
    }
}

/// Confirmation shown before archiving work that already entered the flow.
///
/// Archiving an active item removes it from sprint accounting (remaining
/// points, WIP counts and close carryover), so it must be deliberate.
#[derive(Debug, Clone)]
pub struct PendingArchive {
    /// Every marked key; the whole batch is archived on confirm.
    pub keys: Vec<String>,
    /// The keys whose status triggered the confirmation.
    pub active: Vec<(String, Status)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkField {
    Workspace,
    Tab,
    Pane,
    Agent,
    Link,
}

#[derive(Debug, Clone)]
pub struct LinkForm {
    pub item_key: String,
    pub workspace: String,
    pub tab: String,
    pub pane: String,
    pub agent: String,
    pub field: LinkField,
}

impl LinkForm {
    pub(super) fn next_field(&mut self) {
        self.field = match self.field {
            LinkField::Workspace => LinkField::Tab,
            LinkField::Tab => LinkField::Pane,
            LinkField::Pane => LinkField::Agent,
            LinkField::Agent => LinkField::Link,
            LinkField::Link => LinkField::Workspace,
        };
    }

    pub(super) fn prev_field(&mut self) {
        self.field = match self.field {
            LinkField::Workspace => LinkField::Link,
            LinkField::Tab => LinkField::Workspace,
            LinkField::Pane => LinkField::Tab,
            LinkField::Agent => LinkField::Pane,
            LinkField::Link => LinkField::Agent,
        };
    }

    pub(super) fn input_char(&mut self, character: char) {
        match self.field {
            LinkField::Workspace => self.workspace.push(character),
            LinkField::Tab => self.tab.push(character),
            LinkField::Pane => self.pane.push(character),
            LinkField::Agent => self.agent.push(character),
            LinkField::Link => {}
        }
    }

    pub(super) fn backspace(&mut self) {
        match self.field {
            LinkField::Workspace => {
                self.workspace.pop();
            }
            LinkField::Tab => {
                self.tab.pop();
            }
            LinkField::Pane => {
                self.pane.pop();
            }
            LinkField::Agent => {
                self.agent.pop();
            }
            LinkField::Link => {}
        }
    }
}

#[derive(Debug, Clone)]
pub struct NewItemForm {
    pub title: String,
    pub kind: ItemKind,
    pub priority: u8,
    pub sprint: SprintChoice,
    pub points: String,
    pub labels: String,
    pub description: String,
    pub acceptance: String,
    pub field: NewItemField,
}

impl Default for NewItemForm {
    fn default() -> Self {
        Self {
            title: String::new(),
            kind: ItemKind::Task,
            priority: 3,
            sprint: SprintChoice::Auto,
            points: String::new(),
            labels: String::new(),
            description: String::new(),
            acceptance: String::new(),
            field: NewItemField::Title,
        }
    }
}

impl NewItemForm {
    pub fn next_field(&mut self) {
        self.field = self.field.next();
    }

    pub fn prev_field(&mut self) {
        self.field = self.field.prev();
    }

    pub fn input_char(&mut self, character: char) {
        match self.field {
            NewItemField::Title => self.title.push(character),
            NewItemField::Points => {
                if character.is_ascii_digit() && self.points.len() < 3 {
                    self.points.push(character);
                }
            }
            NewItemField::Labels => self.labels.push(character),
            NewItemField::Description => self.description.push(character),
            NewItemField::Acceptance => self.acceptance.push(character),
            NewItemField::Kind
            | NewItemField::Priority
            | NewItemField::Sprint
            | NewItemField::Create => {}
        }
    }

    pub fn backspace(&mut self) {
        match self.field {
            NewItemField::Title => {
                self.title.pop();
            }
            NewItemField::Points => {
                self.points.pop();
            }
            NewItemField::Labels => {
                self.labels.pop();
            }
            NewItemField::Description => {
                self.description.pop();
            }
            NewItemField::Acceptance => {
                self.acceptance.pop();
            }
            NewItemField::Kind
            | NewItemField::Priority
            | NewItemField::Sprint
            | NewItemField::Create => {}
        }
    }

    pub fn adjust(&mut self, delta: i32) {
        match self.field {
            NewItemField::Kind => self.cycle_kind(delta),
            NewItemField::Priority => {
                self.priority = (i32::from(self.priority) + delta).clamp(1, 5) as u8;
            }
            NewItemField::Sprint => self.cycle_sprint(delta),
            _ => {}
        }
    }

    pub fn dropdown(&self) -> Option<Dropdown> {
        if !self.field.is_select() {
            return None;
        }

        let selected = match self.field {
            NewItemField::Kind => self.kind_index(),
            NewItemField::Priority => self.priority.saturating_sub(1) as usize,
            NewItemField::Sprint => self.sprint.index(),
            _ => 0,
        };
        let title = match self.field {
            NewItemField::Kind => "Kind",
            NewItemField::Priority => "Priority",
            NewItemField::Sprint => "Sprint",
            _ => return None,
        };
        let options = self
            .field
            .options()?
            .into_iter()
            .map(str::to_string)
            .collect();

        Some(Dropdown {
            target: DropdownTarget::NewItem(self.field),
            title,
            options,
            selected,
            current: selected,
        })
    }

    pub fn apply_choice(&mut self, field: NewItemField, selected: usize) {
        match field {
            NewItemField::Kind => {
                let kinds = ItemKind::ALL;
                self.kind = kinds[selected % kinds.len()];
            }
            NewItemField::Priority => {
                self.priority = (selected % 5 + 1) as u8;
            }
            NewItemField::Sprint => {
                self.sprint = SprintChoice::from_index(selected);
            }
            _ => {}
        }
    }

    pub fn long_text(&self, field: NewItemField) -> Option<&str> {
        match field {
            NewItemField::Description => Some(&self.description),
            NewItemField::Acceptance => Some(&self.acceptance),
            _ => None,
        }
    }

    pub fn set_long_text(&mut self, field: NewItemField, text: String) {
        match field {
            NewItemField::Description => self.description = text,
            NewItemField::Acceptance => self.acceptance = text,
            _ => {}
        }
    }

    fn kind_index(&self) -> usize {
        ItemKind::ALL
            .iter()
            .position(|kind| *kind == self.kind)
            .unwrap_or(1)
    }

    fn cycle_kind(&mut self, delta: i32) {
        let kinds = ItemKind::ALL;
        let next = (self.kind_index() as i32 + delta).rem_euclid(kinds.len() as i32) as usize;
        self.kind = kinds[next];
    }

    fn cycle_sprint(&mut self, delta: i32) {
        let index = (self.sprint.index() as i32 + delta).rem_euclid(3) as usize;
        self.sprint = SprintChoice::from_index(index);
    }
}
