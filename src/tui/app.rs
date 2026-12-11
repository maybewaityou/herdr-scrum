use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use jiff::{SignedDuration, Timestamp, ZonedDateTime};
use ratatui::layout::Rect;

use crate::config::Config;
use crate::domain::{
    Board, CfdPoint, DodStatus, GoalOutcome, GoalProgress, Item, ItemEvent, ItemFinalize, ItemKind,
    ItemReview, NewItem, Sprint, SprintSnapshot, Status, allowed_transitions, can_transition,
};
use crate::herdr::Herdr;
use crate::service::moves;
use crate::service::{
    MoveOptions, MoveOutcome, PLAN_REQUEST, ReviewOptions, SprintPlan, StandupReport, StartOptions,
    StartOutcome, attach_sprint_goal, build_standup_report, cleanup_finished_rounds,
    clear_item_badges, detect_workflow, move_many, move_one, parse_plan, prompt_item,
    refresh_item_badges, refresh_workspace_summary, release_managed_tab, render_standup_markdown,
    request_review, run_turn, save_requirements_doc, start_item,
};
use crate::store::{
    AgentStateUpdate, ItemFilter, ReorderTarget, SprintEdit, SprintFilter, Store, StoreError,
};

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

#[derive(Debug, Clone)]
pub struct TextEditRequest {
    pub field: NewItemField,
    pub initial: String,
}

#[derive(Debug, Clone)]
pub struct MovePicker {
    pub item_key: String,
    pub from: Status,
    pub options: Vec<Status>,
    pub selected: usize,
}

/// Configurable single-character board actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    NewItem,
    Edit,
    Move,
    Start,
    Review,
    Prompt,
    Done,
    Block,
    Unblock,
    Rename,
    Link,
    Unlink,
    Focus,
    Plan,
    Archive,
    RankUp,
    RankDown,
    Mark,
    Filter,
    ClearFilter,
    Reload,
    Help,
    Quit,
    SprintStart,
    SprintEdit,
    SprintClose,
    SprintHistory,
    Standup,
    Planner,
    ToggleCancelled,
    ToggleArchived,
    Burndown,
    Cfd,
    Swimlane,
    SprintReview,
}

#[derive(Debug, Clone)]
pub struct Keymap {
    new_item: char,
    edit: char,
    move_item: char,
    start: char,
    review: char,
    prompt: char,
    done: char,
    block: char,
    unblock: char,
    rename: char,
    link: char,
    unlink: char,
    focus: char,
    plan: char,
    archive: char,
    rank_up: char,
    rank_down: char,
    mark: char,
    filter: char,
    clear_filter: char,
    reload: char,
    help: char,
    quit: char,
    sprint_start: char,
    sprint_edit: char,
    sprint_close: char,
    sprint_history: char,
    standup: char,
    planner: char,
    toggle_cancelled: char,
    toggle_archived: char,
    burndown: char,
    cfd: char,
    swimlane: char,
    sprint_review: char,
}

impl Default for Keymap {
    fn default() -> Self {
        Self {
            new_item: 'n',
            edit: 'e',
            move_item: 'm',
            start: 's',
            review: 'v',
            prompt: 'p',
            done: 'd',
            block: 'b',
            unblock: 'u',
            rename: 'R',
            link: 'L',
            unlink: 'U',
            focus: 'f',
            plan: 'P',
            archive: 'A',
            rank_up: '[',
            rank_down: ']',
            mark: ' ',
            filter: '/',
            clear_filter: 'c',
            reload: 'r',
            help: '?',
            quit: 'q',
            sprint_start: 'S',
            sprint_edit: 'E',
            sprint_close: 'X',
            sprint_history: 'V',
            standup: 't',
            planner: 'G',
            toggle_cancelled: 'C',
            toggle_archived: 'H',
            burndown: 'B',
            cfd: 'F',
            swimlane: 'W',
            sprint_review: 'I',
        }
    }
}

const KEY_NAMES: &[(&str, KeyAction)] = &[
    ("new_item", KeyAction::NewItem),
    ("edit", KeyAction::Edit),
    ("move", KeyAction::Move),
    ("start", KeyAction::Start),
    ("review", KeyAction::Review),
    ("prompt", KeyAction::Prompt),
    ("done", KeyAction::Done),
    ("block", KeyAction::Block),
    ("unblock", KeyAction::Unblock),
    ("rename", KeyAction::Rename),
    ("link", KeyAction::Link),
    ("unlink", KeyAction::Unlink),
    ("focus", KeyAction::Focus),
    ("plan", KeyAction::Plan),
    ("archive", KeyAction::Archive),
    ("rank_up", KeyAction::RankUp),
    ("rank_down", KeyAction::RankDown),
    ("mark", KeyAction::Mark),
    ("filter", KeyAction::Filter),
    ("clear_filter", KeyAction::ClearFilter),
    ("reload", KeyAction::Reload),
    ("help", KeyAction::Help),
    ("quit", KeyAction::Quit),
    ("sprint_start", KeyAction::SprintStart),
    ("sprint_edit", KeyAction::SprintEdit),
    ("sprint_close", KeyAction::SprintClose),
    ("sprint_history", KeyAction::SprintHistory),
    ("standup", KeyAction::Standup),
    ("planner", KeyAction::Planner),
    ("toggle_cancelled", KeyAction::ToggleCancelled),
    ("toggle_archived", KeyAction::ToggleArchived),
    ("burndown", KeyAction::Burndown),
    ("cfd", KeyAction::Cfd),
    ("swimlane", KeyAction::Swimlane),
    ("sprint_review", KeyAction::SprintReview),
];

impl Keymap {
    /// Apply valid single-character overrides from `[keys]`. A character
    /// already used by another action is ignored, so defaults stay reachable.
    pub fn from_config(keys: &std::collections::HashMap<String, String>) -> Self {
        let mut keymap = Self::default();
        for (name, action) in KEY_NAMES {
            let Some(value) = keys.get(*name) else {
                continue;
            };
            let mut chars = value.chars();
            let (Some(character), None) = (chars.next(), chars.next()) else {
                continue;
            };
            if keymap
                .action_for(character)
                .is_none_or(|current| current == *action)
            {
                keymap.set(*action, character);
            }
        }
        keymap
    }

    pub fn action_for(&self, character: char) -> Option<KeyAction> {
        KEY_NAMES
            .iter()
            .find(|(_, action)| self.get(*action) == character)
            .map(|(_, action)| *action)
    }

    fn get(&self, action: KeyAction) -> char {
        match action {
            KeyAction::NewItem => self.new_item,
            KeyAction::Edit => self.edit,
            KeyAction::Move => self.move_item,
            KeyAction::Start => self.start,
            KeyAction::Review => self.review,
            KeyAction::Prompt => self.prompt,
            KeyAction::Done => self.done,
            KeyAction::Block => self.block,
            KeyAction::Unblock => self.unblock,
            KeyAction::Rename => self.rename,
            KeyAction::Link => self.link,
            KeyAction::Unlink => self.unlink,
            KeyAction::Focus => self.focus,
            KeyAction::Plan => self.plan,
            KeyAction::Archive => self.archive,
            KeyAction::RankUp => self.rank_up,
            KeyAction::RankDown => self.rank_down,
            KeyAction::Mark => self.mark,
            KeyAction::Filter => self.filter,
            KeyAction::ClearFilter => self.clear_filter,
            KeyAction::Reload => self.reload,
            KeyAction::Help => self.help,
            KeyAction::Quit => self.quit,
            KeyAction::SprintStart => self.sprint_start,
            KeyAction::SprintEdit => self.sprint_edit,
            KeyAction::SprintClose => self.sprint_close,
            KeyAction::SprintHistory => self.sprint_history,
            KeyAction::Standup => self.standup,
            KeyAction::Planner => self.planner,
            KeyAction::ToggleCancelled => self.toggle_cancelled,
            KeyAction::ToggleArchived => self.toggle_archived,
            KeyAction::Burndown => self.burndown,
            KeyAction::Cfd => self.cfd,
            KeyAction::Swimlane => self.swimlane,
            KeyAction::SprintReview => self.sprint_review,
        }
    }

    fn set(&mut self, action: KeyAction, character: char) {
        match action {
            KeyAction::NewItem => self.new_item = character,
            KeyAction::Edit => self.edit = character,
            KeyAction::Move => self.move_item = character,
            KeyAction::Start => self.start = character,
            KeyAction::Review => self.review = character,
            KeyAction::Prompt => self.prompt = character,
            KeyAction::Done => self.done = character,
            KeyAction::Block => self.block = character,
            KeyAction::Unblock => self.unblock = character,
            KeyAction::Rename => self.rename = character,
            KeyAction::Link => self.link = character,
            KeyAction::Unlink => self.unlink = character,
            KeyAction::Focus => self.focus = character,
            KeyAction::Plan => self.plan = character,
            KeyAction::Archive => self.archive = character,
            KeyAction::RankUp => self.rank_up = character,
            KeyAction::RankDown => self.rank_down = character,
            KeyAction::Mark => self.mark = character,
            KeyAction::Filter => self.filter = character,
            KeyAction::ClearFilter => self.clear_filter = character,
            KeyAction::Reload => self.reload = character,
            KeyAction::Help => self.help = character,
            KeyAction::Quit => self.quit = character,
            KeyAction::SprintStart => self.sprint_start = character,
            KeyAction::SprintEdit => self.sprint_edit = character,
            KeyAction::SprintClose => self.sprint_close = character,
            KeyAction::SprintHistory => self.sprint_history = character,
            KeyAction::Standup => self.standup = character,
            KeyAction::Planner => self.planner = character,
            KeyAction::ToggleCancelled => self.toggle_cancelled = character,
            KeyAction::ToggleArchived => self.toggle_archived = character,
            KeyAction::Burndown => self.burndown = character,
            KeyAction::Cfd => self.cfd = character,
            KeyAction::Swimlane => self.swimlane = character,
            KeyAction::SprintReview => self.sprint_review = character,
        }
    }
}

/// Last single-item move, used by Ctrl-Z.
#[derive(Debug, Clone)]
pub struct UndoMove {
    pub key: String,
    pub from: Status,
    pub to: Status,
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
    pub item_key: String,
    pub agent_kind: String,
    pub dry_run: bool,
    pub field: StartField,
    pub mode: StartMode,
}

impl StartForm {
    fn next_field(&mut self) {
        self.field = match self.field {
            StartField::Agent => StartField::DryRun,
            StartField::DryRun => StartField::Start,
            StartField::Start => StartField::Agent,
        };
    }

    fn prev_field(&mut self) {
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

    fn next_field(&mut self) {
        self.field = match self.field {
            SprintField::Days => SprintField::Goal,
            SprintField::Goal => SprintField::Mode,
            SprintField::Mode => SprintField::Start,
            SprintField::Start => SprintField::Days,
        };
    }

    fn prev_field(&mut self) {
        self.field = match self.field {
            SprintField::Days => SprintField::Start,
            SprintField::Goal => SprintField::Days,
            SprintField::Mode => SprintField::Goal,
            SprintField::Start => SprintField::Mode,
        };
    }

    fn input_char(&mut self, character: char) {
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

    fn backspace(&mut self) {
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
    fn next_field(&mut self) {
        self.field = match self.field {
            SprintEditField::Name => SprintEditField::Days,
            SprintEditField::Days => SprintEditField::Goal,
            SprintEditField::Goal => SprintEditField::Save,
            SprintEditField::Save => SprintEditField::Name,
        };
    }

    fn prev_field(&mut self) {
        self.field = match self.field {
            SprintEditField::Name => SprintEditField::Save,
            SprintEditField::Days => SprintEditField::Name,
            SprintEditField::Goal => SprintEditField::Days,
            SprintEditField::Save => SprintEditField::Goal,
        };
    }

    fn input_char(&mut self, character: char) {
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

    fn backspace(&mut self) {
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

/// Which slice of items the board is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SprintView {
    #[default]
    All,
    Sprint(i64),
}

#[derive(Debug, Clone)]
pub struct SprintHistory {
    /// 0 = "All items"; 1..=sprints.len() selects `sprints[selected - 1]`.
    pub selected: usize,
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
    fn next_field(&mut self) {
        self.field = match self.field {
            LinkField::Workspace => LinkField::Tab,
            LinkField::Tab => LinkField::Pane,
            LinkField::Pane => LinkField::Agent,
            LinkField::Agent => LinkField::Link,
            LinkField::Link => LinkField::Workspace,
        };
    }

    fn prev_field(&mut self) {
        self.field = match self.field {
            LinkField::Workspace => LinkField::Link,
            LinkField::Tab => LinkField::Workspace,
            LinkField::Pane => LinkField::Tab,
            LinkField::Agent => LinkField::Pane,
            LinkField::Link => LinkField::Agent,
        };
    }

    fn input_char(&mut self, character: char) {
        match self.field {
            LinkField::Workspace => self.workspace.push(character),
            LinkField::Tab => self.tab.push(character),
            LinkField::Pane => self.pane.push(character),
            LinkField::Agent => self.agent.push(character),
            LinkField::Link => {}
        }
    }

    fn backspace(&mut self) {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatRole {
    User,
    Assistant,
    Info,
    Error,
}

#[derive(Debug, Clone)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub text: String,
}

/// The sprint planner's conversation. It is kept while the screen is closed,
/// so `G` reopens the same chat; `Ctrl+L` replaces it with a fresh session.
#[derive(Debug, Clone)]
pub struct PlannerView {
    pub session: String,
    pub messages: Vec<ChatMessage>,
    pub input: String,
    pub busy: bool,
    /// Lines scrolled up from the bottom; 0 follows the newest message.
    pub scroll_back: u16,
}

impl Default for PlannerView {
    fn default() -> Self {
        Self {
            session: new_planner_session(),
            messages: vec![ChatMessage {
                role: ChatRole::Assistant,
                text: "Describe what this sprint should achieve. I will ask clarifying questions, then press Ctrl+G to draft a plan.".to_string(),
            }],
            input: String::new(),
            busy: false,
            scroll_back: 0,
        }
    }
}

impl PlannerView {
    pub fn note(&mut self, role: ChatRole, text: impl Into<String>) {
        self.messages.push(ChatMessage {
            role,
            text: text.into(),
        });
        self.scroll_back = 0;
    }
}

fn new_planner_session() -> String {
    crate::service::planner::new_session_id()
}

#[derive(Debug, Clone)]
pub struct PlannerPreview {
    pub plan: SprintPlan,
    pub scroll: u16,
}

/// Sprint Review overlay: the Increment summary plus a feedback input.
#[derive(Debug, Clone)]
pub struct SprintReviewView {
    pub review: crate::service::increment::SprintReview,
    pub scroll: u16,
    /// `Some` while typing a feedback entry.
    pub feedback_input: Option<String>,
    pub message: Option<String>,
}

/// Daily standup snapshot shown as a scrollable overlay.
///
/// It stays a snapshot while open so the report does not reshuffle under the
/// cursor; `r` rebuilds it from the latest board state.
#[derive(Debug, Clone)]
pub struct StandupView {
    pub report: StandupReport,
    pub scroll: u16,
    /// Feedback from `w` (or a failed refresh), shown in the overlay footer.
    pub message: Option<String>,
}

/// Burndown overlay for the active (or last closed) sprint.
#[derive(Debug, Clone)]
pub struct BurndownView {
    pub sprint: Sprint,
    pub snapshots: Vec<SprintSnapshot>,
}

/// Cumulative flow overlay for the active (or last closed) sprint.
#[derive(Debug, Clone)]
pub struct CfdView {
    pub sprint: Sprint,
    pub points: Vec<CfdPoint>,
}

/// Grouping dimension for the swimlane overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwimlaneGroup {
    Kind,
    Label,
    Agent,
}

impl SwimlaneGroup {
    pub fn next(self) -> Self {
        match self {
            Self::Kind => Self::Label,
            Self::Label => Self::Agent,
            Self::Agent => Self::Kind,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Kind => "by kind",
            Self::Label => "by label",
            Self::Agent => "by agent",
        }
    }
}

/// Read-only swimlane overlay built from the items currently shown on the board.
#[derive(Debug, Clone)]
pub struct SwimlaneView {
    pub items: Vec<Item>,
    pub group_by: SwimlaneGroup,
}

/// Read-only item detail overlay, opened with Enter on the selected card.
///
/// It holds a snapshot of the item and its events so a background refresh
/// cannot reshuffle the text while it is being read. Pressing the reload key
/// (`r` by default) re-snapshots it in place while keeping the scroll offset.
#[derive(Debug, Clone)]
pub struct ItemDetailView {
    pub item: Item,
    pub events: Vec<ItemEvent>,
    pub scroll: u16,
}

/// A rendered board column.
///
/// Archived items are orthogonal to workflow status (they keep their last
/// status while soft-archived), so they get their own bucket instead of a
/// synthetic `Status` variant that would leak into the state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardColumn {
    Status(Status),
    Archived,
}

impl BoardColumn {
    pub fn label(self) -> &'static str {
        match self {
            BoardColumn::Status(status) => status.label(),
            BoardColumn::Archived => "Archived",
        }
    }

    /// Dimmed, out-of-flow columns (Cancelled and Archived).
    pub fn is_dim(self) -> bool {
        matches!(
            self,
            BoardColumn::Status(Status::Cancelled) | BoardColumn::Archived
        )
    }
}

#[derive(Debug, Default)]
pub struct BoardView {
    pub board_name: String,
    /// Active Product Goal text, shown in the header.
    pub product_goal: Option<String>,
    pub sprint: Option<Sprint>,
    pub items: Vec<Item>,
    /// Per-item event cache; holds the selected item (and items selected
    /// since the last reload), not the whole board history.
    pub events: HashMap<i64, Vec<ItemEvent>>,
    pub agent_status: HashMap<String, String>,
    /// Latest review round per item id, shown on Review cards.
    pub reviews: HashMap<i64, ItemReview>,
    /// Latest finalize round per item id, shown while merging/cleaning up.
    pub finalizes: HashMap<i64, ItemFinalize>,
    /// Definition of Done state per item id (Review and Done items only).
    pub dod: HashMap<i64, DodStatus>,
    /// Unmet Definition of Ready rules per Backlog/Ready item id.
    pub not_ready: HashMap<i64, Vec<String>>,
    /// Item key -> operation currently being spawned in the background.
    ///
    /// Unlike `reviews`/`finalizes` (which only appear after the worker has
    /// written to SQLite), this is set the moment the user confirms, so the
    /// card and detail overlay show "starting…/reviewing…/finalizing…"
    /// immediately instead of after herdr has booted an agent.
    pub pending: HashMap<String, SpawnKind>,
    /// `blocked item id -> blocker item ids`.
    pub dependencies: HashMap<i64, Vec<i64>>,
    pub filter: String,
    pub filter_mode: bool,
    /// Show the Cancelled column (hidden by default).
    pub show_cancelled: bool,
    /// Show the Archived column (hidden by default).
    pub show_archived: bool,
    /// Configured column order; empty means the standard six.
    pub columns: Vec<Status>,
    pub selected_col: usize,
    pub selected_row: usize,
    pub pending_done: Option<String>,
    pub pending_archive: Option<PendingArchive>,
    pub pending_unlink: Option<String>,
    pub note_form: Option<NoteForm>,
    pub prompt_form: Option<PromptForm>,
    pub rename_form: Option<RenameForm>,
    pub sprint_form: Option<SprintForm>,
    pub sprint_edit_form: Option<SprintEditForm>,
    pub pending_close_sprint: Option<CloseSprintPreview>,
    /// All sprints for the board, newest first (active + history).
    pub sprints: Vec<Sprint>,
    pub sprint_view: SprintView,
    pub sprint_history: Option<SprintHistory>,
    pub move_picker: Option<MovePicker>,
    pub batch_move: Option<BatchMovePicker>,
    /// Item keys marked with Space for batch actions.
    pub marked: HashSet<String>,
    pub start_form: Option<StartForm>,
    pub link_form: Option<LinkForm>,
    pub prompt_preview: Option<String>,
    /// Read-only details of the selected item, opened with Enter.
    pub item_detail: Option<ItemDetailView>,
    pub new_item: Option<NewItemForm>,
    pub dropdown: Option<Dropdown>,
    /// Full-screen requirements chat. The conversation lives here even when
    /// the screen is closed.
    pub planner: PlannerView,
    pub planner_open: bool,
    pub planner_preview: Option<PlannerPreview>,
    /// Daily standup overlay; `None` when it is closed.
    pub standup: Option<StandupView>,
    /// Sprint Review overlay; `None` when it is closed.
    pub sprint_review: Option<SprintReviewView>,
    /// Burndown overlay; `None` when it is closed.
    pub burndown: Option<BurndownView>,
    /// Cumulative flow overlay; `None` when it is closed.
    pub cfd: Option<CfdView>,
    /// Swimlane overlay; `None` when it is closed.
    pub swimlane: Option<SwimlaneView>,
    /// Full key-binding reference overlay, opened with `?`.
    pub help_open: bool,
    /// Vertical offset of the help overlay, in rendered lines.
    pub help_scroll: u16,
    pub status: String,
    /// Whether `status` is an error, so the header can colour it.
    pub status_is_error: bool,
    pub herdr_version: String,
    /// Vertical offset of the Details panel, in rendered lines.
    pub details_scroll: u16,
    /// Item whose details the scroll offset belongs to; resets scroll on change.
    pub details_key: Option<String>,
}

impl BoardView {
    /// Details panel is 9 rows tall with a one-row border on each side.
    pub const DETAILS_INNER_ROWS: u16 = 7;

    /// Show an informational status line (default colour).
    pub fn info(&mut self, message: impl Into<String>) {
        self.status = message.into();
        self.status_is_error = false;
    }

    /// Show an error status line (rendered in a warning colour).
    pub fn error(&mut self, message: impl Into<String>) {
        self.status = message.into();
        self.status_is_error = true;
    }

    /// A closed sprint is shown read-only so history cannot be rewritten.
    pub fn read_only(&self) -> bool {
        match self.sprint_view {
            SprintView::Sprint(id) => self
                .sprints
                .iter()
                .find(|sprint| sprint.id == id)
                .map(|sprint| sprint.state.is_finished())
                .unwrap_or(true),
            SprintView::All => false,
        }
    }

    pub fn details_line_count(&self) -> usize {
        let Some(item) = self.selected_item() else {
            return 2; // "No item selected" + version
        };

        let mut lines = 3; // meta line + title + sprint membership
        if item.description.is_some() {
            lines += 1;
        }
        if item.acceptance.is_some() {
            lines += 1;
        }
        if item.workspace_id.is_some()
            || item.tab_id.is_some()
            || item.pane_id.is_some()
            || item.agent_name.is_some()
        {
            lines += 1;
        }
        if item.status == Status::Blocked {
            lines += 1;
        }
        if item.archived_at.is_some() {
            lines += 1;
        }
        if !item.labels.is_empty() {
            lines += 1;
        }

        if self
            .dependencies
            .get(&item.id)
            .is_some_and(|blockers| !blockers.is_empty())
        {
            lines += 1;
        }
        if self
            .dependencies
            .values()
            .any(|blockers| blockers.contains(&item.id))
        {
            lines += 1;
        }
        if item.parent_id.is_some() {
            lines += 1;
        }
        if self
            .items
            .iter()
            .any(|candidate| candidate.parent_id == Some(item.id))
        {
            lines += 1;
        }
        if item.due_on.is_some() {
            lines += 1;
        }
        if item.estimate_minutes.is_some() || item.spent_minutes.is_some() {
            lines += 1;
        }

        let events = self.events_for_selected();
        if events.is_empty() {
            lines += 1;
        } else {
            for event in events.iter().rev().take(10).rev() {
                lines += 1;
                if let Some(note) = visible_event_note(event) {
                    lines += note.lines().count().max(1);
                }
            }
        }

        lines + 1 // herdr version
    }

    pub fn max_details_scroll(&self) -> u16 {
        self.details_line_count()
            .saturating_sub(usize::from(Self::DETAILS_INNER_ROWS))
            .min(usize::from(u16::MAX)) as u16
    }

    pub fn clamp_details_scroll(&mut self) {
        let key = self.selected_item().map(|item| item.key.clone());
        if self.details_key != key {
            self.details_key = key;
            self.details_scroll = 0;
        }
        self.details_scroll = self.details_scroll.min(self.max_details_scroll());
    }

    pub fn scroll_details(&mut self, delta: i32) {
        self.clamp_details_scroll();
        let max = i32::from(self.max_details_scroll());
        let next = (i32::from(self.details_scroll) + delta).clamp(0, max);
        self.details_scroll = next as u16;
    }

    /// Columns currently rendered, left to right.
    pub fn columns(&self) -> Vec<BoardColumn> {
        let statuses = if self.columns.is_empty() {
            Status::BOARD.to_vec()
        } else {
            self.columns.clone()
        };
        let mut columns: Vec<BoardColumn> = statuses.into_iter().map(BoardColumn::Status).collect();
        if self.show_cancelled && !columns.contains(&BoardColumn::Status(Status::Cancelled)) {
            columns.push(BoardColumn::Status(Status::Cancelled));
        }
        if self.show_archived {
            columns.push(BoardColumn::Archived);
        }
        columns
    }

    /// Toggle the Cancelled column and keep the selection inside the board.
    pub fn toggle_cancelled(&mut self) {
        self.show_cancelled = !self.show_cancelled;
        self.clamp_after_column_change();
    }

    /// Toggle the Archived column and keep the selection inside the board.
    pub fn toggle_archived(&mut self) {
        self.show_archived = !self.show_archived;
        self.clamp_after_column_change();
    }

    fn clamp_after_column_change(&mut self) {
        if self.selected_col >= self.columns().len() {
            self.selected_col = self.columns().len().saturating_sub(1);
            self.selected_row = 0;
        }
        self.clamp_selection();
        self.clamp_details_scroll();
    }

    pub fn items_in_column(&self, column: usize) -> Vec<&Item> {
        let Some(column_kind) = self.columns().get(column).copied() else {
            return Vec::new();
        };
        match column_kind {
            BoardColumn::Status(status) => self
                .items
                .iter()
                .filter(|item| {
                    item.archived_at.is_none() && item.status == status && self.matches_filter(item)
                })
                .collect(),
            BoardColumn::Archived => {
                let mut items: Vec<&Item> = self
                    .items
                    .iter()
                    .filter(|item| item.archived_at.is_some() && self.matches_filter(item))
                    .collect();
                // Most recently archived first.
                items.sort_by(|left, right| right.archived_at.cmp(&left.archived_at));
                items
            }
        }
    }

    pub fn matches_filter(&self, item: &Item) -> bool {
        if self.filter.is_empty() {
            return true;
        }

        let query = self.filter.to_ascii_lowercase();
        let matches = |value: Option<&str>| {
            value
                .unwrap_or_default()
                .to_ascii_lowercase()
                .contains(&query)
        };
        item.key.to_ascii_lowercase().contains(&query)
            || item.title.to_ascii_lowercase().contains(&query)
            || item
                .agent_name
                .as_deref()
                .unwrap_or_default()
                .to_ascii_lowercase()
                .contains(&query)
            || matches(item.description.as_deref())
            || matches(item.acceptance.as_deref())
            || matches(item.external_ref.as_deref())
            || item
                .labels
                .iter()
                .any(|label| label.to_ascii_lowercase().contains(&query))
    }

    pub fn selected_item(&self) -> Option<&Item> {
        self.items_in_column(self.selected_col)
            .get(self.selected_row)
            .copied()
    }

    pub fn events_for_selected(&self) -> &[ItemEvent] {
        self.selected_item()
            .and_then(|item| self.events.get(&item.id))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn clamp_selection(&mut self) {
        let len = self.items_in_column(self.selected_col).len();
        if len == 0 {
            self.selected_row = 0;
        } else if self.selected_row >= len {
            self.selected_row = len - 1;
        }
    }
}

/// Notes worth showing under an event in the Details panel.
///
/// Only events where the note carries information are shown: `created` stores
/// the title (duplicates the title line) and `edited` stores a generic
/// "fields updated" marker.
pub fn visible_event_note(event: &ItemEvent) -> Option<&str> {
    if !matches!(
        event.kind.as_str(),
        "blocked"
            | "unblocked"
            | "agent_sync"
            | "sprint_closed"
            | "review_approved"
            | "review_rejected"
            | "review_cancelled"
            | "review_aborted"
    ) {
        return None;
    }
    event
        .note
        .as_deref()
        .map(str::trim)
        .filter(|note| !note.is_empty())
}

/// Moves with blocking semantics reuse the block/unblock note prompts, so a
/// `m` into Blocked asks for a reason and `m` back to In Progress asks for a
/// note, matching the `b` / `u` keys.
fn note_action_for_move(from: Status, to: Status) -> Option<NoteAction> {
    match (from, to) {
        (_, Status::Blocked) => Some(NoteAction::Block),
        (Status::Blocked, Status::InProgress) => Some(NoteAction::Unblock),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnKind {
    Start,
    Review,
    Finalize,
}

impl SpawnKind {
    /// Label used on cards, the detail overlay and the status line.
    pub fn label(self) -> &'static str {
        match self {
            SpawnKind::Start => "starting",
            SpawnKind::Review => "reviewing",
            SpawnKind::Finalize => "finalizing",
        }
    }
}

struct StartResult {
    key: String,
    kind: SpawnKind,
    /// `None` means the worker performed the Done move itself (no agent was
    /// needed, for example when finalize has nothing to clean up).
    outcome: Result<Option<StartOutcome>, String>,
    /// Non-fatal notices from the move service (DoD, WIP, uncommitted work).
    warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlannerTurn {
    Chat,
    Plan,
}

struct PlannerResult {
    /// Results from a cleared conversation are ignored.
    session: String,
    turn: PlannerTurn,
    result: Result<String, String>,
    /// Whether an installed skill workflow asked for a requirements document.
    requirements_expected: bool,
}

pub struct App {
    pub view: BoardView,
    pub store: Store,
    pub board: Board,
    pub keymap: Keymap,
    /// Plugin config for every action in this session, re-read on reload.
    pub config: Config,
    /// File `reload` re-reads the config from; `None` keeps `config` fixed
    /// (tests).
    config_path: Option<std::path::PathBuf>,
    pub should_quit: bool,
    pub reload_requested: bool,
    edit_requested: Option<String>,
    long_text_request: Option<TextEditRequest>,
    pending_select: Option<String>,
    /// Last successful single-item move, for Ctrl-Z.
    last_move: Option<UndoMove>,
    /// Item key -> worker operation in flight (also mirrored into
    /// `view.pending` for immediate card feedback).
    starting: HashMap<String, SpawnKind>,
    start_tx: Sender<StartResult>,
    start_rx: Receiver<StartResult>,
    planner_tx: Sender<PlannerResult>,
    planner_rx: Receiver<PlannerResult>,
    /// Status to show after the next reload (e.g. "started S-1 as claude").
    pending_status: Option<String>,
    /// Review/finalize state captured when the detail overlay was opened.
    /// A reload that changes it refreshes the overlay once, so an async
    /// `finalized` / `finalize failed` verdict appears without pressing `r`.
    detail_stamp: Option<String>,
    last_refresh: Instant,
    /// Last mtime observed for the SQLite database and its WAL file.
    db_mtime: Option<std::time::SystemTime>,
}

/// Board slice shown on launch: the active sprint when one exists, so the
/// TUI opens on current work, otherwise every item (`All`).
fn initial_sprint_view(store: &Store, board_id: i64) -> SprintView {
    store
        .current_sprint(board_id)
        .ok()
        .flatten()
        .map(|sprint| SprintView::Sprint(sprint.id))
        .unwrap_or_default()
}

impl App {
    /// `config` is the config the command loaded; `reload` keeps it current
    /// by re-reading the plugin config file.
    pub fn new(store: Store, board: Board, config: Config) -> Self {
        let (start_tx, start_rx) = mpsc::channel();
        let (planner_tx, planner_rx) = mpsc::channel();
        let mut app = Self {
            view: BoardView {
                board_name: board.name.clone(),
                sprint_view: initial_sprint_view(&store, board.id),
                ..BoardView::default()
            },
            store,
            board,
            keymap: Keymap::from_config(&config.keys),
            config,
            config_path: Some(crate::config::plugin_config_dir().join("config.toml")),
            should_quit: false,
            reload_requested: false,
            edit_requested: None,
            long_text_request: None,
            pending_select: None,
            last_move: None,
            starting: HashMap::new(),
            start_tx,
            start_rx,
            planner_tx,
            planner_rx,
            pending_status: None,
            detail_stamp: None,
            last_refresh: Instant::now(),
            db_mtime: None,
        };
        app.reload();
        app
    }

    /// Drain results from background starts and fold them into the board.
    pub fn poll_start_results(&mut self) {
        loop {
            match self.start_rx.try_recv() {
                Ok(result) => {
                    self.starting.remove(&result.key);
                    self.view.pending.remove(&result.key);
                    let warning_suffix = if result.warnings.is_empty() {
                        String::new()
                    } else {
                        format!(" · {}", result.warnings.join("; ").replace('\n', " "))
                    };
                    match result.outcome {
                        Ok(Some(outcome)) => {
                            let mut status = match result.kind {
                                SpawnKind::Start => {
                                    format!("started {} as {}", outcome.key, outcome.agent_name)
                                }
                                SpawnKind::Review => format!(
                                    "review started for {} as {}",
                                    outcome.key, outcome.agent_name
                                ),
                                SpawnKind::Finalize => format!(
                                    "finalize started for {} as {}",
                                    outcome.key, outcome.agent_name
                                ),
                            };
                            if let Some(error) = outcome.prompt_error {
                                status.push_str(&format!(" (prompt warning: {error})"));
                            }
                            if let Some(warning) = outcome.warning {
                                status.push_str(&format!(" · {warning}"));
                            }
                            status.push_str(&warning_suffix);
                            self.pending_status = Some(status);
                            self.pending_select = Some(outcome.key);
                            self.reload_requested = true;
                        }
                        Ok(None) => {
                            if let Ok(Some(item)) = self.store.get_item(self.board.id, &result.key)
                            {
                                refresh_item_badges(
                                    &Herdr::new(),
                                    &self.store,
                                    &item,
                                    self.config.workspace_mode(),
                                );
                            }
                            self.pending_status =
                                Some(format!("{} accepted as Done{warning_suffix}", result.key));
                            self.pending_select = Some(result.key);
                            self.reload_requested = true;
                        }
                        Err(error) => {
                            let prefix = match result.kind {
                                SpawnKind::Start => "start",
                                SpawnKind::Review => "review",
                                SpawnKind::Finalize => "finalize",
                            };
                            self.view.error(format!("{prefix}: {error}"));
                        }
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            }
        }
    }

    /// Drain planner turns and fold each reply into the conversation.
    pub fn poll_planner_results(&mut self) {
        loop {
            match self.planner_rx.try_recv() {
                Ok(result) => {
                    // A cleared conversation starts a new session; late replies
                    // from the old one must not leak into it.
                    if result.session != self.view.planner.session {
                        continue;
                    }
                    self.view.planner.busy = false;
                    self.view.planner.scroll_back = 0;
                    match result.turn {
                        PlannerTurn::Chat => match result.result {
                            Ok(text) => self.view.planner.note(ChatRole::Assistant, text),
                            Err(error) => self
                                .view
                                .planner
                                .note(ChatRole::Error, format!("planner error: {error}")),
                        },
                        PlannerTurn::Plan => match result.result {
                            Ok(text) => {
                                let days = self.config.sprint_days();
                                match parse_plan(&text, days) {
                                    Ok(plan) => {
                                        let missing_document = result.requirements_expected
                                            && plan.requirements.is_none();
                                        let document = if plan.requirements.is_some() {
                                            " · requirements doc included"
                                        } else {
                                            ""
                                        };
                                        self.view.planner.note(
                                            ChatRole::Info,
                                            format!(
                                                "sprint plan ready · {} items · {} points{document} · preview below",
                                                plan.items.len(),
                                                plan.total_points()
                                            ),
                                        );
                                        if missing_document {
                                            self.view.planner.note(
                                                ChatRole::Info,
                                                "the planner did not include a requirements document; refine the conversation and press Ctrl+G again to get one",
                                            );
                                        }
                                        self.view.planner_preview = Some(PlannerPreview {
                                            plan,
                                            scroll: 0,
                                        });
                                        if !self.view.planner_open {
                                            self.view.info(
                                                "sprint plan ready · G to review".to_string(),
                                            );
                                        }
                                    }
                                    Err(error) => self.view.planner.note(
                                        ChatRole::Error,
                                        format!(
                                            "could not read the plan: {error}. Refine the conversation and press Ctrl+G again."
                                        ),
                                    ),
                                }
                            }
                            Err(error) => self
                                .view
                                .planner
                                .note(ChatRole::Error, format!("planner error: {error}")),
                        },
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            }
        }
    }

    pub fn refresh_due(&self, interval: Duration) -> bool {
        self.last_refresh.elapsed() >= interval
    }

    /// True when another process changed the SQLite database or its WAL.
    pub fn db_changed(&mut self) -> bool {
        let stamp = self.db_stamp();
        let Some(stamp) = stamp else {
            return false;
        };
        if self.db_mtime != Some(stamp) {
            self.db_mtime = Some(stamp);
            return true;
        }
        false
    }

    fn db_stamp(&self) -> Option<std::time::SystemTime> {
        let path = self.store.path()?;
        let wal = {
            let mut value = path.as_os_str().to_os_string();
            value.push("-wal");
            std::path::PathBuf::from(value)
        };
        let mut stamp = None;
        for candidate in [path.to_path_buf(), wal] {
            if let Ok(modified) = std::fs::metadata(&candidate).and_then(|meta| meta.modified()) {
                stamp = Some(stamp.map_or(modified, |current: std::time::SystemTime| {
                    current.max(modified)
                }));
            }
        }
        stamp
    }

    pub fn take_edit_request(&mut self) -> Option<String> {
        self.edit_requested.take()
    }

    pub fn take_long_text_request(&mut self) -> Option<TextEditRequest> {
        self.long_text_request.take()
    }

    pub fn apply_long_text(&mut self, field: NewItemField, text: String) {
        if let Some(form) = &mut self.view.new_item {
            form.set_long_text(field, text);
        }
    }

    /// Load items for the current `SprintView` (all items or one sprint).
    fn load_items(&mut self) -> Result<(), StoreError> {
        let items = match self.view.sprint_view {
            SprintView::All => self.store.list_items(
                self.board.id,
                ItemFilter {
                    status: None,
                    sprint: SprintFilter::All,
                    include_archived: self.view.show_archived,
                },
            )?,
            SprintView::Sprint(id) => {
                self.store
                    .list_items_for_sprint(self.board.id, id, self.view.show_archived)?
            }
        };
        self.view.items = items;
        self.view.clamp_selection();
        self.view.clamp_details_scroll();
        Ok(())
    }

    /// Re-read the plugin config so every action until the next reload sees
    /// one consistent config. A file that stops parsing keeps the previous
    /// config rather than silently switching to defaults (which would change
    /// workspace_mode and drop the finalize/DoD gates); the error is returned
    /// for the status line. Theme, locale, mouse and refresh interval are
    /// terminal setup and stay as the TUI started.
    fn reload_config(&mut self) -> Option<String> {
        let path = self.config_path.as_deref()?;
        match Config::load_from(path) {
            Ok(config) => {
                self.keymap = Keymap::from_config(&config.keys);
                self.config = config;
                None
            }
            Err(error) => Some(format!("config: {error}; keeping the previous config")),
        }
    }

    /// Load the selected item's events into the per-item cache when they are
    /// not there yet. Called before each draw, so moving the selection costs
    /// one indexed query and staying on an item costs nothing.
    pub fn ensure_selected_events(&mut self) -> Result<(), StoreError> {
        let Some(item_id) = self.view.selected_item().map(|item| item.id) else {
            return Ok(());
        };
        if !self.view.events.contains_key(&item_id) {
            let events = self.store.events_for_item(item_id)?;
            self.view.events.insert(item_id, events);
        }
        Ok(())
    }

    pub fn reload(&mut self) {
        let herdr = Herdr::new();
        if self.view.herdr_version.is_empty() || self.view.herdr_version.starts_with("error:") {
            self.view.herdr_version = herdr
                .version()
                .unwrap_or_else(|error| format!("error: {error}"));
        }

        let mut problems = Vec::new();

        if let Some(problem) = self.reload_config() {
            problems.push(problem);
        }

        match herdr.agents() {
            Ok(list) => {
                let mut statuses = HashMap::new();
                let updates = list
                    .agents
                    .iter()
                    .map(|agent| {
                        if let (Some(pane_id), Some(status)) = (&agent.pane_id, &agent.agent_status)
                        {
                            statuses.insert(pane_id.clone(), status.clone());
                        }
                        AgentStateUpdate {
                            pane_id: agent.pane_id.clone(),
                            agent_name: agent.name.clone(),
                            status: agent.status(),
                        }
                    })
                    .collect::<Vec<_>>();
                self.view.agent_status = statuses;
                match self.store.apply_agent_states(self.board.id, &updates) {
                    Ok(changes) => {
                        for change in changes {
                            if let Ok(Some(item)) = self.store.get_item(self.board.id, &change.key)
                            {
                                refresh_item_badges(
                                    &herdr,
                                    &self.store,
                                    &item,
                                    self.config.workspace_mode(),
                                );
                            }
                        }
                    }
                    Err(error) => problems.push(format!("agent sync: {error}")),
                }
                if let Err(error) = self.store.abort_stale_reviews(self.board.id, &updates) {
                    problems.push(format!("review sync: {error}"));
                }
                if let Err(error) = self.store.abort_stale_finalizes(self.board.id, &updates) {
                    problems.push(format!("finalize sync: {error}"));
                }
            }
            Err(error) => {
                self.view.agent_status.clear();
                problems.push(format!("agents: {error}"));
            }
        }

        match crate::service::flow::enforce_timebox(
            &mut self.store,
            &self.board,
            &self.config,
            ZonedDateTime::now().date(),
        ) {
            Ok(Some(outcome @ crate::service::flow::TimeboxOutcome::Closed(_))) => {
                if let crate::service::flow::TimeboxOutcome::Closed(summary) = &outcome {
                    for item in &summary.carryover {
                        clear_item_badges(&herdr, &self.store, item, self.config.workspace_mode());
                        release_managed_tab(
                            &herdr,
                            &self.store,
                            item,
                            self.config.workspace_mode(),
                        );
                    }
                }
                self.pending_status = Some(outcome.message());
            }
            // The header shows the overdue state on every frame.
            Ok(_) => {}
            Err(error) => problems.push(format!("timebox: {error:#}")),
        }

        match self.store.current_sprint(self.board.id) {
            Ok(sprint) => self.view.sprint = sprint,
            Err(error) => problems.push(format!("sprint: {error}")),
        }

        match self.store.active_product_goal(self.board.id) {
            Ok(goal) => self.view.product_goal = goal.map(|goal| goal.text),
            Err(error) => problems.push(format!("product goal: {error}")),
        }

        match self.store.list_sprints(self.board.id) {
            Ok(sprints) => self.view.sprints = sprints,
            Err(error) => problems.push(format!("sprints: {error}")),
        }

        if let Err(error) = self.load_items() {
            problems.push(format!("items: {error}"));
        }
        match self.store.current_reviews(self.board.id) {
            Ok(reviews) => self.view.reviews = reviews,
            Err(error) => problems.push(format!("reviews: {error}")),
        }
        match self.store.current_finalizes(self.board.id) {
            Ok(finalizes) => self.view.finalizes = finalizes,
            Err(error) => problems.push(format!("finalizes: {error}")),
        }
        self.view.dod.clear();
        self.view.not_ready.clear();
        {
            let config = self.config.clone();
            if config.dor_for(&self.board.slug).is_active() {
                for item in self.view.items.iter().filter(|item| {
                    matches!(item.status, Status::Backlog | Status::Ready)
                        && item.archived_at.is_none()
                }) {
                    if let Ok(problems) =
                        moves::readiness_problems(&self.store, &self.board, &config, item)
                        && !problems.is_empty()
                    {
                        self.view.not_ready.insert(item.id, problems);
                    }
                }
            }
            let dod = config.dod_for(&self.board.slug);
            if !dod.is_empty() {
                for item in self
                    .view
                    .items
                    .iter()
                    .filter(|item| matches!(item.status, Status::Review | Status::Done))
                {
                    if let Ok(status) = crate::service::dod::dod_status(&self.store, dod, item) {
                        self.view.dod.insert(item.id, status);
                    }
                }
            }
        }
        // Review/finalize tabs outlive their round unless somebody closes
        // them; do it here (outside those tabs) instead of inside the round's
        // own command, which would terminate itself.
        if let Err(error) = cleanup_finished_rounds(&mut self.store, &herdr, &self.board) {
            problems.push(format!("round cleanup: {error:#}"));
        }
        self.view
            .marked
            .retain(|key| self.view.items.iter().any(|item| &item.key == key));
        match self.store.dependencies_for_board(self.board.id) {
            Ok(dependencies) => self.view.dependencies = dependencies,
            Err(error) => problems.push(format!("dependencies: {error}")),
        }
        // Best effort: the board stays usable if a snapshot cannot be written.
        let _ = self.store.snapshot_sprint(self.board.id);
        refresh_workspace_summary(
            &herdr,
            &self.store,
            &self.board,
            self.config.workspace_mode(),
        );

        // Events are cached per item and loaded on demand for the selection
        // (see `ensure_selected_events`); the full board history, including
        // large captured agent output, is never read on a reload.
        self.view.events.clear();
        if let Err(error) = self.ensure_selected_events() {
            problems.push(format!("events: {error}"));
        }

        let has_problems = !problems.is_empty();
        let mut status = if let Some(status) = self.pending_status.take() {
            status
        } else if !has_problems {
            let archived = self
                .view
                .items
                .iter()
                .filter(|item| item.archived_at.is_some())
                .count();
            let live = self.view.items.len() - archived;
            if archived > 0 {
                format!("{live} items · {archived} archived")
            } else {
                format!("{live} items")
            }
        } else {
            problems.join(" | ")
        };
        if !self.starting.is_empty() {
            let mut pending: Vec<String> = self
                .starting
                .iter()
                .map(|(key, kind)| format!("{} {}", kind.label(), key))
                .collect();
            pending.sort_unstable();
            status.push_str(&format!(" · {}", pending.join(", ")));
        }
        if !has_problems {
            let limits = &self.config.wip_limits;
            let mut over = Vec::new();
            for column_status in [Status::InProgress, Status::Review] {
                if let Some(limit) = limits.limit_for(column_status)
                    && let Ok(count) = self
                        .store
                        .count_items_in_status(self.board.id, column_status)
                    && count > limit
                {
                    over.push(format!(
                        "{} {count}/{limit}",
                        super::ui::status_label(column_status)
                    ));
                }
            }
            if !over.is_empty() {
                status.push_str(&format!(" · WIP over: {}", over.join(", ")));
            }
        }
        if has_problems {
            self.view.error(status);
        } else {
            self.view.info(status);
        }
        self.view.clamp_selection();
        if let Some(key) = self.pending_select.take() {
            self.select_item(&key);
        }
        // Keep the optimistic badges in sync with workers that may have died
        // without sending a result.
        self.view
            .pending
            .retain(|key, _| self.starting.contains_key(key));
        // An open detail overlay is a snapshot; refresh it once when an async
        // review/finalize round changes state so the verdict appears in place.
        if let Some(item_id) = self.view.item_detail.as_ref().map(|detail| detail.item.id) {
            let stamp = self.detail_stamp_for(item_id);
            if self.detail_stamp.as_deref() != Some(stamp.as_str()) {
                self.refresh_item_detail(true);
            }
        }
        self.view.clamp_details_scroll();
        self.last_refresh = Instant::now();
        self.db_mtime = self.db_stamp();
    }

    /// Wheel navigation and click-to-select while no modal is open.
    pub fn handle_mouse(&mut self, mouse: MouseEvent) {
        match mouse.kind {
            MouseEventKind::ScrollUp => self.handle_key(KeyCode::Up, KeyModifiers::NONE),
            MouseEventKind::ScrollDown => self.handle_key(KeyCode::Down, KeyModifiers::NONE),
            MouseEventKind::ScrollLeft => self.handle_key(KeyCode::Left, KeyModifiers::NONE),
            MouseEventKind::ScrollRight => self.handle_key(KeyCode::Right, KeyModifiers::NONE),
            MouseEventKind::Down(MouseButton::Left) if !self.has_modal() => {
                let Ok((width, height)) = crossterm::terminal::size() else {
                    return;
                };
                let area = Rect::new(0, 0, width, height);
                if let Some((column, row)) =
                    super::ui::hit_test(&self.view, area, mouse.column, mouse.row)
                {
                    self.view.selected_col = column;
                    self.view.selected_row = row;
                    self.view.clamp_selection();
                    self.view.clamp_details_scroll();
                }
            }
            _ => {}
        }
    }

    fn has_modal(&self) -> bool {
        self.view.planner_open
            || self.view.planner_preview.is_some()
            || self.view.item_detail.is_some()
            || self.view.prompt_preview.is_some()
            || self.view.pending_unlink.is_some()
            || self.view.pending_done.is_some()
            || self.view.pending_archive.is_some()
            || self.view.pending_close_sprint.is_some()
            || self.view.move_picker.is_some()
            || self.view.batch_move.is_some()
            || self.view.start_form.is_some()
            || self.view.link_form.is_some()
            || self.view.note_form.is_some()
            || self.view.prompt_form.is_some()
            || self.view.rename_form.is_some()
            || self.view.sprint_form.is_some()
            || self.view.sprint_edit_form.is_some()
            || self.view.sprint_history.is_some()
            || self.view.new_item.is_some()
            || self.view.dropdown.is_some()
            || self.view.standup.is_some()
            || self.view.sprint_review.is_some()
            || self.view.burndown.is_some()
            || self.view.cfd.is_some()
            || self.view.swimlane.is_some()
            || self.view.help_open
    }

    fn run_key_action(&mut self, action: KeyAction) {
        // Only viewing, marking, toggling columns and the archive/restore
        // toggle are meaningful on an archived card.
        if matches!(
            action,
            KeyAction::Edit
                | KeyAction::Move
                | KeyAction::Start
                | KeyAction::Review
                | KeyAction::Prompt
                | KeyAction::Done
                | KeyAction::Block
                | KeyAction::Unblock
                | KeyAction::Rename
                | KeyAction::Link
                | KeyAction::Unlink
                | KeyAction::Focus
                | KeyAction::Plan
                | KeyAction::RankUp
                | KeyAction::RankDown
        ) && self.guard_archived_selection()
        {
            return;
        }
        match action {
            KeyAction::NewItem => self.request_new_item(),
            KeyAction::Edit => self.request_edit(),
            KeyAction::Move => self.open_move_picker(),
            KeyAction::Start => self.open_start_form(),
            KeyAction::Review => self.open_review_form(),
            KeyAction::Prompt => self.open_prompt_form(),
            KeyAction::Done => self.request_done(),
            KeyAction::Block => self.open_note_form(NoteAction::Block),
            KeyAction::Unblock => self.open_note_form(NoteAction::Unblock),
            KeyAction::Rename => self.open_rename_form(),
            KeyAction::Link => self.open_link_form(),
            KeyAction::Unlink => self.open_unlink(),
            KeyAction::Focus => self.focus_selected_agent(),
            KeyAction::Plan => self.plan_selected_item(),
            KeyAction::Archive => self.archive_marked(),
            KeyAction::RankUp => self.rank_selected(false),
            KeyAction::RankDown => self.rank_selected(true),
            KeyAction::Mark => self.toggle_mark(),
            KeyAction::Filter => {
                self.view.filter.clear();
                self.view.filter_mode = true;
                self.view.selected_row = 0;
                self.view.clamp_details_scroll();
            }
            KeyAction::ClearFilter => {
                self.view.filter.clear();
                self.view.clamp_selection();
                self.view.clamp_details_scroll();
            }
            KeyAction::Reload => self.reload_requested = true,
            KeyAction::Help => {
                self.view.help_open = true;
                self.view.help_scroll = 0;
            }
            KeyAction::Quit => self.should_quit = true,
            KeyAction::SprintStart => self.open_sprint_form(),
            KeyAction::SprintEdit => self.open_sprint_edit_form(),
            KeyAction::SprintClose => self.request_close_sprint(),
            KeyAction::SprintHistory => self.open_sprint_history(),
            KeyAction::Standup => self.open_standup(),
            KeyAction::Planner => self.open_planner(),
            KeyAction::ToggleCancelled => {
                self.view.toggle_cancelled();
                self.view.info(if self.view.show_cancelled {
                    super::ui::tr("cancelled column shown").to_string()
                } else {
                    super::ui::tr("cancelled column hidden").to_string()
                });
            }
            KeyAction::ToggleArchived => {
                self.view.toggle_archived();
                self.view.info(if self.view.show_archived {
                    super::ui::tr("archived column shown").to_string()
                } else {
                    super::ui::tr("archived column hidden").to_string()
                });
                // Hiding the column makes archived cards unreachable, so drop
                // their marks; otherwise the batch actions would see ghosts.
                if !self.view.show_archived {
                    let hidden_archived: HashSet<String> = self
                        .view
                        .items
                        .iter()
                        .filter(|item| item.archived_at.is_some())
                        .map(|item| item.key.clone())
                        .collect();
                    self.view
                        .marked
                        .retain(|key| !hidden_archived.contains(key));
                }
                // Archived items are only fetched while the column is visible.
                self.reload_requested = true;
            }
            KeyAction::Burndown => self.open_burndown(),
            KeyAction::Cfd => self.open_cfd(),
            KeyAction::Swimlane => self.open_swimlane(),
            KeyAction::SprintReview => self.open_sprint_review(),
        }
    }

    pub fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        // The planner is a full-screen mode; it owns every key while open.
        if self.view.planner_open && self.view.planner_preview.is_some() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                    self.accept_planner_plan();
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc | KeyCode::Char('q') => {
                    self.view.planner_preview = None;
                    self.view.planner.note(
                        ChatRole::Info,
                        "plan preview closed · refine and press Ctrl+G again".to_string(),
                    );
                }
                KeyCode::Up | KeyCode::Char('k') | KeyCode::PageUp => {
                    if let Some(preview) = &mut self.view.planner_preview {
                        preview.scroll = preview.scroll.saturating_sub(3);
                    }
                }
                KeyCode::Down | KeyCode::Char('j') | KeyCode::PageDown => {
                    if let Some(preview) = &mut self.view.planner_preview {
                        preview.scroll = preview.scroll.saturating_add(3);
                    }
                }
                _ => {}
            }
            return;
        }

        if self.view.planner_open {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc => self.close_planner(),
                KeyCode::Char('l') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.clear_planner();
                }
                KeyCode::Char('g') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.generate_planner_plan();
                }
                KeyCode::Enter => self.submit_planner_message(),
                KeyCode::Backspace => {
                    self.view.planner.input.pop();
                }
                KeyCode::Up | KeyCode::PageUp => {
                    self.view.planner.scroll_back = self.view.planner.scroll_back.saturating_add(3);
                }
                KeyCode::Down | KeyCode::PageDown => {
                    self.view.planner.scroll_back = self.view.planner.scroll_back.saturating_sub(3);
                }
                KeyCode::Char(character) => self.view.planner.input.push(character),
                _ => {}
            }
            return;
        }

        // The help reference is modal: it owns every key while open so a
        // stray shortcut cannot mutate the board behind it.
        if self.view.help_open {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('?') => {
                    self.view.help_open = false;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.view.help_scroll = self.view.help_scroll.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.view.help_scroll = self.view.help_scroll.saturating_add(1);
                }
                KeyCode::PageUp => {
                    self.view.help_scroll = self.view.help_scroll.saturating_sub(10);
                }
                KeyCode::PageDown => {
                    self.view.help_scroll = self.view.help_scroll.saturating_add(10);
                }
                KeyCode::Home => self.view.help_scroll = 0,
                KeyCode::End => self.view.help_scroll = u16::MAX,
                _ => {}
            }
            return;
        }

        if self.view.burndown.is_some() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc | KeyCode::Char('q') => {
                    self.view.burndown = None;
                    self.view.info(super::ui::tr("burndown closed").to_string());
                }
                _ => {}
            }
            return;
        }

        if self.view.cfd.is_some() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc | KeyCode::Char('q') => {
                    self.view.cfd = None;
                    self.view.info(super::ui::tr("cfd closed").to_string());
                }
                _ => {}
            }
            return;
        }

        if self.view.swimlane.is_some() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc | KeyCode::Char('q') => {
                    self.view.swimlane = None;
                    self.view.info(super::ui::tr("swimlane closed").to_string());
                }
                KeyCode::Char('g') => {
                    if let Some(swimlane) = self.view.swimlane.as_mut() {
                        swimlane.group_by = swimlane.group_by.next();
                    }
                }
                _ => {}
            }
            return;
        }

        if self.view.sprint_review.is_some() {
            self.handle_sprint_review_key(code, modifiers);
            return;
        }

        if self.view.standup.is_some() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('t') => {
                    self.view.standup = None;
                    self.view.info("standup closed".to_string());
                }
                KeyCode::Up | KeyCode::Char('k') | KeyCode::PageUp => self.scroll_standup(-3),
                KeyCode::Down | KeyCode::Char('j') | KeyCode::PageDown => self.scroll_standup(3),
                KeyCode::Home => {
                    if let Some(standup) = &mut self.view.standup {
                        standup.scroll = 0;
                    }
                }
                KeyCode::Char('r') => self.refresh_standup(),
                KeyCode::Char('w') => self.write_standup(),
                _ => {}
            }
            return;
        }

        // The detail overlay is read-only, so it only needs closing and
        // scrolling; nothing behind it can be mutated.
        if self.view.item_detail.is_some() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter => {
                    self.view.item_detail = None;
                    self.view.info("details closed".to_string());
                }
                KeyCode::Up | KeyCode::Char('k') => self.scroll_item_detail(-1),
                KeyCode::Down | KeyCode::Char('j') => self.scroll_item_detail(1),
                KeyCode::PageUp => self.scroll_item_detail(-10),
                KeyCode::PageDown => self.scroll_item_detail(10),
                KeyCode::Home => {
                    if let Some(detail) = &mut self.view.item_detail {
                        detail.scroll = 0;
                    }
                }
                KeyCode::End => {
                    if let Some(detail) = &mut self.view.item_detail {
                        detail.scroll = u16::MAX;
                    }
                }
                // Re-snapshot on the reload key so a task that finished in the
                // background can be read without closing and reopening the
                // overlay. Background refreshes keep the snapshot stable.
                KeyCode::Char(character)
                    if !modifiers.contains(KeyModifiers::CONTROL)
                        && !modifiers.contains(KeyModifiers::ALT)
                        && self.keymap.action_for(character) == Some(KeyAction::Reload) =>
                {
                    self.refresh_item_detail(false);
                }
                _ => {}
            }
            return;
        }

        if let Some(key) = self.view.pending_done.clone() {
            match code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    self.view.pending_done = None;
                    self.spawn_done_flow(key);
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    self.view.pending_done = None;
                    self.view.info("done cancelled".to_string());
                }
                _ => {}
            }
            return;
        }

        if let Some(pending) = self.view.pending_archive.clone() {
            match code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    self.view.pending_archive = None;
                    self.apply_archive(pending.keys);
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    self.view.pending_archive = None;
                    self.view
                        .info(super::ui::tr("archive cancelled · marks kept").to_string());
                }
                _ => {}
            }
            return;
        }

        if self.view.prompt_preview.is_some() {
            if matches!(code, KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q')) {
                self.view.prompt_preview = None;
                self.view.info("dry run preview closed".to_string());
            }
            return;
        }

        if let Some(item_key) = self.view.pending_unlink.clone() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    self.view.pending_unlink = None;
                    let herdr = Herdr::new();
                    let existing = self.store.get_item(self.board.id, &item_key).ok().flatten();
                    if let Some(item) = existing.as_ref() {
                        clear_item_badges(&herdr, &self.store, item, self.config.workspace_mode());
                    }
                    match self.store.unlink_item(self.board.id, &item_key) {
                        Ok(item) => {
                            if let Some(existing) = existing.as_ref() {
                                release_managed_tab(
                                    &herdr,
                                    &self.store,
                                    existing,
                                    self.config.workspace_mode(),
                                );
                            }
                            refresh_workspace_summary(
                                &herdr,
                                &self.store,
                                &self.board,
                                self.config.workspace_mode(),
                            );
                            self.view.info(format!("{} unlinked", item.key));
                            self.pending_select = Some(item.key);
                            self.reload_requested = true;
                        }
                        Err(error) => self.view.error(format!("unlink: {error}")),
                    }
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    self.view.pending_unlink = None;
                    self.view.info("unlink cancelled".to_string());
                }
                _ => {}
            }
            return;
        }

        if let Some(picker) = self.view.batch_move.clone() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc => {
                    self.view.batch_move = None;
                    self.view
                        .info(super::ui::tr("batch move cancelled").to_string());
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    if let Some(picker) = &mut self.view.batch_move {
                        let len = picker.options.len();
                        picker.selected = (picker.selected + len - 1) % len;
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if let Some(picker) = &mut self.view.batch_move {
                        let len = picker.options.len();
                        picker.selected = (picker.selected + 1) % len;
                    }
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    let target = picker.options.get(picker.selected).copied();
                    self.view.batch_move = None;
                    if let Some(target) = target {
                        self.submit_batch_move(picker.item_keys, target);
                    }
                }
                _ => {}
            }
            return;
        }

        if let Some(picker) = self.view.move_picker.clone() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc => {
                    self.view.move_picker = None;
                    self.view.info(super::ui::tr("move cancelled").to_string());
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    if let Some(picker) = &mut self.view.move_picker {
                        let len = picker.options.len();
                        picker.selected = (picker.selected + len - 1) % len;
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if let Some(picker) = &mut self.view.move_picker {
                        let len = picker.options.len();
                        picker.selected = (picker.selected + 1) % len;
                    }
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    let target = picker.options.get(picker.selected).copied();
                    self.view.move_picker = None;
                    let Some(target) = target else {
                        return;
                    };

                    // Unblocking goes through the note prompt rather than the
                    // move service, so check open dependencies before asking.
                    if target == Status::InProgress {
                        match self.store.open_blockers(self.board.id, &picker.item_key) {
                            Ok(blockers) if !blockers.is_empty() => {
                                self.view.error(format!(
                                    "{} is blocked by {}; finish those first",
                                    picker.item_key,
                                    blockers
                                        .iter()
                                        .map(|item| item.key.as_str())
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                ));
                                return;
                            }
                            Ok(_) => {}
                            Err(error) => {
                                self.view.error(format!("move: {error}"));
                                return;
                            }
                        }
                    }

                    if let Some(action) = note_action_for_move(picker.from, target) {
                        self.view.note_form = Some(NoteForm {
                            item_key: picker.item_key.clone(),
                            action,
                            text: String::new(),
                        });
                        self.view.info(match action {
                            NoteAction::Block => {
                                "block: type a reason (Enter to submit)".to_string()
                            }
                            NoteAction::Unblock => {
                                "unblock: type a note (Enter to submit)".to_string()
                            }
                        });
                        return;
                    }

                    if target == Status::Done && picker.from == Status::Review {
                        self.spawn_done_flow(picker.item_key.clone());
                        return;
                    }

                    match self.move_with_side_effects(&picker.item_key, target, false) {
                        Ok(outcome) => {
                            let Some(item) = outcome.items.into_iter().next() else {
                                self.reload_requested = true;
                                return;
                            };
                            self.last_move = Some(UndoMove {
                                key: item.key.clone(),
                                from: picker.from,
                                to: item.status,
                            });
                            let mut message =
                                format!("{} -> {}", item.key, super::ui::status_label(item.status));
                            for warning in &outcome.warnings {
                                message.push_str(&format!(" · {warning}"));
                            }
                            self.view.info(message);
                            self.pending_select = Some(item.key);
                            self.reload_requested = true;
                        }
                        Err(error) => self.view.error(format!("move: {error:#}")),
                    }
                }
                _ => {}
            }
            return;
        }

        // The dropdown sits above every form so its keys are captured while a
        // form (new item or start) is open behind it.
        if self.view.dropdown.is_some() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc => self.view.dropdown = None,
                KeyCode::Up | KeyCode::Char('k') => {
                    if let Some(dropdown) = &mut self.view.dropdown {
                        let len = dropdown.options.len().max(1);
                        dropdown.selected = (dropdown.selected + len - 1) % len;
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if let Some(dropdown) = &mut self.view.dropdown {
                        let len = dropdown.options.len().max(1);
                        dropdown.selected = (dropdown.selected + 1) % len;
                    }
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    let Some(dropdown) = self.view.dropdown.take() else {
                        return;
                    };
                    let choice = dropdown.options.get(dropdown.selected).cloned();
                    let Some(choice) = choice else {
                        return;
                    };
                    match dropdown.target {
                        DropdownTarget::NewItem(field) => {
                            if let Some(form) = &mut self.view.new_item {
                                form.apply_choice(field, dropdown.selected);
                            }
                        }
                        DropdownTarget::AgentKind => {
                            if let Some(form) = &mut self.view.start_form {
                                form.agent_kind = choice;
                            }
                        }
                    }
                }
                _ => {}
            }
            return;
        }

        if self.view.start_form.is_some() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc => {
                    self.view.start_form = None;
                    self.view.info("start cancelled".to_string());
                }
                KeyCode::Tab | KeyCode::Down => {
                    if let Some(form) = &mut self.view.start_form {
                        form.next_field();
                    }
                }
                KeyCode::BackTab | KeyCode::Up => {
                    if let Some(form) = &mut self.view.start_form {
                        form.prev_field();
                    }
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    let Some(field) = self.view.start_form.as_ref().map(|form| form.field) else {
                        return;
                    };
                    match field {
                        StartField::Agent => self.open_agent_dropdown(),
                        StartField::DryRun => {
                            if let Some(form) = &mut self.view.start_form {
                                form.dry_run = !form.dry_run;
                            }
                        }
                        StartField::Start => self.run_start(),
                    }
                }
                _ => {}
            }
            return;
        }

        if self.view.link_form.is_some() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc => {
                    self.view.link_form = None;
                    self.view.info("link cancelled".to_string());
                }
                KeyCode::Tab | KeyCode::Down => {
                    if let Some(form) = &mut self.view.link_form {
                        form.next_field();
                    }
                }
                KeyCode::BackTab | KeyCode::Up => {
                    if let Some(form) = &mut self.view.link_form {
                        form.prev_field();
                    }
                }
                KeyCode::Enter => {
                    let Some(field) = self.view.link_form.as_ref().map(|form| form.field) else {
                        return;
                    };
                    match field {
                        LinkField::Workspace
                        | LinkField::Tab
                        | LinkField::Pane
                        | LinkField::Agent => {
                            if let Some(form) = &mut self.view.link_form {
                                form.next_field();
                            }
                        }
                        LinkField::Link => self.submit_link(),
                    }
                }
                KeyCode::Backspace => {
                    if let Some(form) = &mut self.view.link_form {
                        form.backspace();
                    }
                }
                KeyCode::Char(character) => {
                    if let Some(form) = &mut self.view.link_form {
                        form.input_char(character);
                    }
                }
                _ => {}
            }
            return;
        }

        if self.view.prompt_form.is_some() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc => {
                    self.view.prompt_form = None;
                    self.view.info("prompt cancelled".to_string());
                }
                KeyCode::Enter => self.submit_prompt(),
                KeyCode::Backspace => {
                    if let Some(form) = &mut self.view.prompt_form {
                        form.text.pop();
                    }
                }
                KeyCode::Char(character) => {
                    if let Some(form) = &mut self.view.prompt_form {
                        form.text.push(character);
                    }
                }
                _ => {}
            }
            return;
        }

        if self.view.note_form.is_some() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc => {
                    self.view.note_form = None;
                    self.view.info("note cancelled".to_string());
                }
                KeyCode::Enter => self.submit_note(),
                KeyCode::Backspace => {
                    if let Some(form) = &mut self.view.note_form {
                        form.text.pop();
                    }
                }
                KeyCode::Char(character) => {
                    if let Some(form) = &mut self.view.note_form {
                        form.text.push(character);
                    }
                }
                _ => {}
            }
            return;
        }

        if self.view.rename_form.is_some() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc => {
                    self.view.rename_form = None;
                    self.view.info("rename cancelled".to_string());
                }
                KeyCode::Enter => self.submit_rename(),
                KeyCode::Backspace => {
                    if let Some(form) = &mut self.view.rename_form {
                        form.text.pop();
                    }
                }
                KeyCode::Char(character) => {
                    if let Some(form) = &mut self.view.rename_form {
                        form.text.push(character);
                    }
                }
                _ => {}
            }
            return;
        }

        if self.view.new_item.is_some() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc => {
                    self.view.new_item = None;
                    self.view.dropdown = None;
                    self.view.info("new item cancelled".to_string());
                }
                KeyCode::Enter => {
                    let Some(field) = self.view.new_item.as_ref().map(|form| form.field) else {
                        return;
                    };
                    if field.is_select() {
                        self.open_dropdown();
                    } else if field.is_long_text() {
                        self.request_long_text();
                    } else if field == NewItemField::Create {
                        self.create_item_from_form();
                    } else if let Some(form) = &mut self.view.new_item {
                        form.next_field();
                    }
                }
                KeyCode::Char(' ') => {
                    if self
                        .view
                        .new_item
                        .as_ref()
                        .is_some_and(|form| form.field.is_select())
                    {
                        self.open_dropdown();
                    } else if let Some(form) = &mut self.view.new_item {
                        form.input_char(' ');
                    }
                }
                KeyCode::Tab | KeyCode::Down => {
                    if let Some(form) = &mut self.view.new_item {
                        form.next_field();
                    }
                }
                KeyCode::BackTab | KeyCode::Up => {
                    if let Some(form) = &mut self.view.new_item {
                        form.prev_field();
                    }
                }
                KeyCode::Left => {
                    if let Some(form) = &mut self.view.new_item {
                        form.adjust(-1);
                    }
                }
                KeyCode::Right => {
                    if let Some(form) = &mut self.view.new_item {
                        form.adjust(1);
                    }
                }
                KeyCode::Backspace => {
                    if let Some(form) = &mut self.view.new_item {
                        form.backspace();
                    }
                }
                KeyCode::Char(character) => {
                    if let Some(form) = &mut self.view.new_item {
                        form.input_char(character);
                    }
                }
                _ => {}
            }
            return;
        }

        if self.view.sprint_form.is_some() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc => {
                    self.view.sprint_form = None;
                    self.view.info("start sprint cancelled".to_string());
                }
                KeyCode::Enter => {
                    let Some(field) = self.view.sprint_form.as_ref().map(|form| form.field) else {
                        return;
                    };
                    if field == SprintField::Start {
                        self.submit_sprint_form();
                    } else if field == SprintField::Mode {
                        if let Some(form) = &mut self.view.sprint_form {
                            form.toggle_mode();
                        }
                    } else if let Some(form) = &mut self.view.sprint_form {
                        form.next_field();
                    }
                }
                KeyCode::Left | KeyCode::Right
                    if self.view.sprint_form.as_ref().map(|form| form.field)
                        == Some(SprintField::Mode) =>
                {
                    if let Some(form) = &mut self.view.sprint_form {
                        form.toggle_mode();
                    }
                }
                KeyCode::Char(' ')
                    if self.view.sprint_form.as_ref().map(|form| form.field)
                        == Some(SprintField::Mode) =>
                {
                    if let Some(form) = &mut self.view.sprint_form {
                        form.toggle_mode();
                    }
                }
                KeyCode::Tab | KeyCode::Down => {
                    if let Some(form) = &mut self.view.sprint_form {
                        form.next_field();
                    }
                }
                KeyCode::BackTab | KeyCode::Up => {
                    if let Some(form) = &mut self.view.sprint_form {
                        form.prev_field();
                    }
                }
                KeyCode::Backspace => {
                    if let Some(form) = &mut self.view.sprint_form {
                        form.backspace();
                    }
                }
                KeyCode::Char(character) => {
                    if let Some(form) = &mut self.view.sprint_form {
                        form.input_char(character);
                    }
                }
                _ => {}
            }
            return;
        }

        if self.view.sprint_edit_form.is_some() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc => {
                    self.view.sprint_edit_form = None;
                    self.view.info("sprint edit cancelled".to_string());
                }
                KeyCode::Enter => {
                    let Some(field) = self.view.sprint_edit_form.as_ref().map(|form| form.field)
                    else {
                        return;
                    };
                    if field == SprintEditField::Save {
                        self.submit_sprint_edit_form();
                    } else if let Some(form) = &mut self.view.sprint_edit_form {
                        form.next_field();
                    }
                }
                KeyCode::Tab | KeyCode::Down => {
                    if let Some(form) = &mut self.view.sprint_edit_form {
                        form.next_field();
                    }
                }
                KeyCode::BackTab | KeyCode::Up => {
                    if let Some(form) = &mut self.view.sprint_edit_form {
                        form.prev_field();
                    }
                }
                KeyCode::Backspace => {
                    if let Some(form) = &mut self.view.sprint_edit_form {
                        form.backspace();
                    }
                }
                KeyCode::Char(character) => {
                    if let Some(form) = &mut self.view.sprint_edit_form {
                        form.input_char(character);
                    }
                }
                _ => {}
            }
            return;
        }

        if self.view.pending_close_sprint.is_some() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Char('y') | KeyCode::Char('Y') => self.confirm_close_sprint(),
                KeyCode::Char('g') | KeyCode::Char('G') => {
                    if let Some(preview) = &mut self.view.pending_close_sprint {
                        preview.cycle_goal_met();
                    }
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    self.view.pending_close_sprint = None;
                    self.view.info("close sprint cancelled".to_string());
                }
                _ => {}
            }
            return;
        }

        if self.view.sprint_history.is_some() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('V') => {
                    self.view.sprint_history = None;
                    self.view
                        .info(super::ui::tr("sprint history closed").to_string());
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    let len = self.view.sprints.len() + 1;
                    if let Some(history) = &mut self.view.sprint_history {
                        history.selected = (history.selected + len - 1) % len;
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    let len = self.view.sprints.len() + 1;
                    if let Some(history) = &mut self.view.sprint_history {
                        history.selected = (history.selected + 1) % len;
                    }
                }
                KeyCode::Enter => self.apply_sprint_history_selection(),
                _ => {}
            }
            return;
        }

        if self.view.filter_mode {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Enter | KeyCode::Esc => self.view.filter_mode = false,
                KeyCode::Backspace => {
                    self.view.filter.pop();
                    self.view.clamp_selection();
                    self.view.clamp_details_scroll();
                }
                KeyCode::Char('u') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.view.filter.clear();
                    self.view.clamp_selection();
                    self.view.clamp_details_scroll();
                }
                KeyCode::Char(character) => {
                    self.view.filter.push(character);
                    self.view.clamp_selection();
                    self.view.clamp_details_scroll();
                }
                _ => {}
            }
            return;
        }

        if let KeyCode::Char(character) = code
            && !modifiers.contains(KeyModifiers::CONTROL)
            && !modifiers.contains(KeyModifiers::ALT)
            && let Some(action) = self.keymap.action_for(character)
        {
            self.run_key_action(action);
            return;
        }

        match code {
            KeyCode::Esc if !self.view.marked.is_empty() => {
                self.view.marked.clear();
                self.view
                    .info(super::ui::tr("selection cleared").to_string());
            }
            KeyCode::Esc => self.should_quit = true,
            KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                self.should_quit = true
            }
            KeyCode::Char('z') if modifiers.contains(KeyModifiers::CONTROL) => {
                self.undo_last_move()
            }
            KeyCode::Enter => self.open_item_detail(),
            KeyCode::Char('J') | KeyCode::PageDown => self.view.scroll_details(3),
            KeyCode::Char('K') | KeyCode::PageUp => self.view.scroll_details(-3),
            KeyCode::Home => self.view.details_scroll = 0,
            KeyCode::End => self.view.details_scroll = self.view.max_details_scroll(),
            KeyCode::Left | KeyCode::Char('h') => {
                self.view.selected_col = self.view.selected_col.saturating_sub(1);
                self.view.selected_row = 0;
                self.view.clamp_details_scroll();
            }
            KeyCode::Right | KeyCode::Char('l') => {
                self.view.selected_col =
                    (self.view.selected_col + 1).min(self.view.columns().len().saturating_sub(1));
                self.view.selected_row = 0;
                self.view.clamp_details_scroll();
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.view.selected_row = self.view.selected_row.saturating_sub(1);
                self.view.clamp_details_scroll();
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let len = self.view.items_in_column(self.view.selected_col).len();
                if len > 0 {
                    self.view.selected_row = (self.view.selected_row + 1).min(len - 1);
                }
                self.view.clamp_details_scroll();
            }
            _ => {}
        }
    }

    /// Block item mutations while a closed sprint is being browsed.
    fn guard_read_only(&mut self) -> bool {
        if self.view.read_only() {
            self.view.error(
                super::ui::tr("historical sprint is read-only · V → All items to edit").to_string(),
            );
            return true;
        }
        false
    }

    /// Archived cards are frozen: restore them (Space + A) before editing.
    fn guard_archived_selection(&mut self) -> bool {
        let Some(item) = self.view.selected_item() else {
            return false;
        };
        if item.archived_at.is_none() {
            return false;
        }
        self.view.error(format!(
            "{} is archived; restore it first (Space · A)",
            item.key
        ));
        true
    }

    fn request_new_item(&mut self) {
        if self.guard_read_only() {
            return;
        }
        self.view.new_item = Some(NewItemForm::default());
        self.view.dropdown = None;
        self.long_text_request = None;
        self.view.info("new item: type a title".to_string());
    }

    fn open_rename_form(&mut self) {
        self.view.rename_form = Some(RenameForm {
            text: self.board.name.clone(),
        });
        self.view
            .info("rename board: type a name (Enter to save)".to_string());
    }

    fn submit_rename(&mut self) {
        let Some(form) = self.view.rename_form.clone() else {
            return;
        };
        let name = form.text.trim().to_string();
        if name.is_empty() {
            self.view.error("rename: name is required".to_string());
            return;
        }

        match self.store.rename_board(self.board.id, &name) {
            Ok(board) => {
                self.board = board.clone();
                self.view.board_name = board.name.clone();
                self.view.rename_form = None;
                self.view.info(format!("board renamed to {}", board.name));
            }
            Err(error) => self.view.error(format!("rename: {error}")),
        }
    }

    fn open_dropdown(&mut self) {
        self.view.dropdown = self.view.new_item.as_ref().and_then(|form| form.dropdown());
    }

    fn request_long_text(&mut self) {
        let Some(form) = &self.view.new_item else {
            return;
        };
        let field = form.field;
        if !field.is_long_text() {
            return;
        }
        let initial = form.long_text(field).unwrap_or("").to_string();
        self.long_text_request = Some(TextEditRequest { field, initial });
    }

    fn create_item_from_form(&mut self) {
        let Some(form) = self.view.new_item.clone() else {
            return;
        };
        let title = form.title.trim().to_string();
        if title.is_empty() {
            self.view.error("new item: title is required".to_string());
            return;
        }

        let points = match form.points.trim() {
            "" => None,
            value => match value.parse::<u32>() {
                Ok(points) if points <= 100 => Some(points),
                _ => {
                    self.view
                        .error("new item: points must be 0..=100".to_string());
                    return;
                }
            },
        };
        let labels = form
            .labels
            .split(',')
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(str::to_string)
            .collect();

        let current_sprint = self.store.current_sprint(self.board.id).ok().flatten();
        let sprint_id = match form.sprint {
            SprintChoice::Auto => current_sprint.map(|sprint| sprint.id),
            SprintChoice::Current => match current_sprint {
                Some(sprint) => Some(sprint.id),
                None => {
                    self.view.error("new item: no active sprint".to_string());
                    return;
                }
            },
            SprintChoice::Backlog => None,
        };
        let new = NewItem {
            kind: form.kind,
            title: title.clone(),
            description: clean_option(&form.description),
            acceptance: clean_option(&form.acceptance),
            priority: form.priority,
            points,
            labels,
            external_ref: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            goal_item: false,
        };

        match self.store.create_item(self.board.id, &new, sprint_id) {
            Ok(item) => {
                self.view.new_item = None;
                self.view.filter.clear();
                self.view
                    .info(format!("created {} {}", item.key, item.title));
                self.pending_select = Some(item.key);
                self.reload_requested = true;
            }
            Err(error) => self.view.error(format!("create: {error}")),
        }
    }

    fn select_item(&mut self, key: &str) {
        for column in 0..self.view.columns().len() {
            if let Some(row) = self
                .view
                .items_in_column(column)
                .iter()
                .position(|item| item.key == key)
            {
                self.view.selected_col = column;
                self.view.selected_row = row;
                return;
            }
        }
    }

    fn request_edit(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some(key) = self.view.selected_item().map(|item| item.key.clone()) else {
            self.view
                .error(super::ui::tr("no item selected").to_string());
            return;
        };
        self.edit_requested = Some(key);
    }

    fn open_start_form(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some((key, status)) = self
            .view
            .selected_item()
            .map(|item| (item.key.clone(), item.status))
        else {
            self.view
                .error(super::ui::tr("no item selected").to_string());
            return;
        };

        if status != Status::Ready {
            self.view.error(format!(
                "{key} is {}; move it to Ready first",
                super::ui::status_label(status)
            ));
            return;
        }

        let config = self.config.clone();
        let agent_kind = config
            .default_agent_kind
            .unwrap_or_else(|| "claude".to_string());
        self.view.start_form = Some(StartForm {
            item_key: key,
            agent_kind,
            dry_run: false,
            field: StartField::Agent,
            mode: StartMode::Start,
        });
    }

    /// Open the same agent form for an independent review. The item must be in
    /// Review, and a pending reviewer already owns the next finish call.
    fn open_review_form(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some(item) = self.view.selected_item() else {
            self.view
                .error(super::ui::tr("no item selected").to_string());
            return;
        };
        let key = item.key.clone();
        if item.status != Status::Review {
            self.view.error(format!(
                "{key} is {}; only Review items can be reviewed",
                super::ui::status_label(item.status)
            ));
            return;
        }
        match self.store.current_review(item.id) {
            Ok(Some(review)) if review.is_pending() => {
                self.view.error(format!(
                    "{key} already has a pending review by {}; run `herdr-scrum item review cancel {key}` first",
                    review.reviewer_agent
                ));
                return;
            }
            Ok(_) => {}
            Err(error) => {
                self.view.error(format!("review: {error}"));
                return;
            }
        }
        match self.store.current_finalize(item.id) {
            Ok(Some(finalize)) if finalize.is_pending() => {
                self.view.error(format!(
                    "{key} has a pending finalize by {}; wait for it or cancel it first",
                    finalize.agent
                ));
                return;
            }
            Ok(_) => {}
            Err(error) => {
                self.view.error(format!("review: {error}"));
                return;
            }
        }

        let config = self.config.clone();
        let agent_kind = config.review_agent_kind();
        self.view.start_form = Some(StartForm {
            item_key: key,
            agent_kind,
            dry_run: false,
            field: StartField::Agent,
            mode: StartMode::Review,
        });
    }

    fn open_agent_dropdown(&mut self) {
        let Some(form) = &self.view.start_form else {
            return;
        };
        let current = form.agent_index();
        self.view.dropdown = Some(Dropdown {
            target: DropdownTarget::AgentKind,
            title: "Agent",
            options: form.agent_options(),
            selected: current,
            current,
        });
    }

    fn run_start(&mut self) {
        let Some(form) = self.view.start_form.clone() else {
            return;
        };
        let reviewing = form.mode == StartMode::Review;
        let verb = if reviewing { "review" } else { "start" };
        let agent_kind = form.agent_kind.trim().to_string();
        if agent_kind.is_empty() {
            self.view.error(format!("{verb}: agent kind is required"));
            return;
        }
        let Some(item) = self
            .store
            .get_item(self.board.id, &form.item_key)
            .ok()
            .flatten()
        else {
            self.view.error(format!("{verb}: item not found"));
            return;
        };

        let config = self.config.clone();
        let prompt_template = if reviewing {
            None
        } else {
            match config.start_prompt_template() {
                Ok(template) => template,
                Err(error) => {
                    self.view.error(format!("start: {error}"));
                    return;
                }
            }
        };
        let agent_args = config.agent_args_for(&agent_kind);
        let workspace_mode = config.workspace_mode();
        let start_options = StartOptions {
            agent_kind: agent_kind.clone(),
            agent_args: agent_args.clone(),
            dry_run: form.dry_run,
            workspace_mode,
            prompt_template,
            language: config.agent_language(),
            dod: config.dod_for(&self.board.slug).items.clone(),
        };
        let review_options = ReviewOptions {
            agent_kind,
            agent_args,
            dry_run: form.dry_run,
            workspace_mode,
            language: config.agent_language(),
            dod: config.dod_for(&self.board.slug).items.clone(),
        };

        if form.dry_run {
            self.view.start_form = None;
            let result = if reviewing {
                request_review(&mut self.store, &self.board, &item, &review_options)
            } else {
                start_item(&mut self.store, &self.board, &item, &start_options)
            };
            match result {
                Ok(outcome) => {
                    self.view.prompt_preview = Some(outcome.prompt);
                    match outcome.warning {
                        Some(warning) => {
                            self.view
                                .info(format!("dry run: prompt preview · {warning}"));
                        }
                        None => self.view.info("dry run: prompt preview".to_string()),
                    }
                }
                Err(error) => self.view.error(format!("{verb}: {error}")),
            }
            return;
        }

        if self.starting.contains_key(&item.key) {
            self.view.error(format!("{} is already starting", item.key));
            return;
        }

        // A real start waits for herdr to boot the agent (up to 30s). Close the
        // form now and run it on a worker so the board stays responsive and a
        // second Enter cannot start the same item twice. `pending` is set
        // immediately so the card shows the operation before SQLite changes.
        let kind = if reviewing {
            SpawnKind::Review
        } else {
            SpawnKind::Start
        };
        self.view.start_form = None;
        self.starting.insert(item.key.clone(), kind);
        self.view.pending.insert(item.key.clone(), kind);
        self.view.info(if reviewing {
            format!(
                "starting review for {} as {} (waiting for agent)…",
                item.key, review_options.agent_kind
            )
        } else {
            format!(
                "starting {} as {} (waiting for agent)…",
                item.key, start_options.agent_kind
            )
        });

        let tx = self.start_tx.clone();
        let key = item.key.clone();
        let board = self.board.clone();
        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<StartOutcome> {
                let mut store = Store::open_default()?;
                if reviewing {
                    request_review(&mut store, &board, &item, &review_options)
                } else {
                    start_item(&mut store, &board, &item, &start_options)
                }
            })();
            let _ = tx.send(StartResult {
                key,
                kind: if reviewing {
                    SpawnKind::Review
                } else {
                    SpawnKind::Start
                },
                outcome: result.map(Some).map_err(|error| format!("{error:#}")),
                warnings: Vec::new(),
            });
        });
    }

    /// Accept a Review item as Done.
    ///
    /// When `[finalize]` is configured, the worker starts a finalizer agent;
    /// otherwise it performs the ordinary move. `Ok(None)` from the worker
    /// means the move already happened without an agent.
    fn spawn_done_flow(&mut self, key: String) {
        if self.guard_read_only() {
            return;
        }
        let Some(item) = self.store.get_item(self.board.id, &key).ok().flatten() else {
            self.view.error("done: item not found".to_string());
            return;
        };
        if item.status != Status::Review {
            self.view.error(format!(
                "{} is {}; Done can only be accepted from Review",
                key,
                super::ui::status_label(item.status)
            ));
            return;
        }
        if self.starting.contains_key(&key) {
            self.view.error(format!("{key} is already starting"));
            return;
        }

        // Show "finalizing…" on the card immediately; the DB round only
        // appears after herdr has created the tab and written the finalize row.
        self.starting.insert(key.clone(), SpawnKind::Finalize);
        self.view.pending.insert(key.clone(), SpawnKind::Finalize);
        self.view
            .info(format!("accepting {key} (merge/cleanup before Done)…"));

        let tx = self.start_tx.clone();
        let board = self.board.clone();
        let config = self.config.clone();
        std::thread::spawn(move || {
            // The move service runs the DoD gate (which may run slow checks)
            // and the finalize gate, so the whole accept stays off the UI
            // thread. `Ok(None)` means the item moved without an agent.
            let mut warnings = Vec::new();
            let result = (|| -> anyhow::Result<Option<StartOutcome>> {
                let mut store = Store::open_default()?;
                let outcome = move_one(
                    &mut store,
                    &board,
                    &config,
                    &key,
                    Status::Done,
                    MoveOptions::default(),
                )?;
                warnings = outcome.warnings;
                Ok(outcome.finalize_started)
            })();
            let _ = tx.send(StartResult {
                key: key.clone(),
                kind: SpawnKind::Finalize,
                outcome: result.map_err(|error| format!("{error:#}")),
                warnings,
            });
        });
    }

    fn rank_selected(&mut self, down: bool) {
        if self.guard_read_only() {
            return;
        }
        let Some(item) = self.view.selected_item().cloned() else {
            self.view
                .error(super::ui::tr("no item selected").to_string());
            return;
        };

        let neighbor_key = {
            let column = self.view.items_in_column(self.view.selected_col);
            let candidates: Vec<&Item> = column
                .iter()
                .copied()
                .filter(|candidate| {
                    candidate.status == item.status && candidate.priority == item.priority
                })
                .collect();
            let Some(index) = candidates
                .iter()
                .position(|candidate| candidate.id == item.id)
            else {
                return;
            };
            let neighbor = if down {
                candidates.get(index + 1)
            } else {
                index.checked_sub(1).and_then(|index| candidates.get(index))
            };
            neighbor.map(|neighbor| neighbor.key.clone())
        };

        let Some(neighbor_key) = neighbor_key else {
            self.view.info(format!(
                "{} is already at the {} of its priority group",
                item.key,
                if down { "bottom" } else { "top" }
            ));
            return;
        };

        let target = if down {
            ReorderTarget::After(neighbor_key)
        } else {
            ReorderTarget::Before(neighbor_key)
        };
        match self.store.reorder_item(self.board.id, &item.key, target) {
            Ok(updated) => {
                self.view
                    .info(format!("{} moved (rank {})", updated.key, updated.rank));
                self.pending_select = Some(updated.key);
                self.reload_requested = true;
            }
            Err(error) => self.view.error(format!("rank: {error}")),
        }
    }

    fn toggle_mark(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some((key, archived)) = self
            .view
            .selected_item()
            .map(|item| (item.key.clone(), item.archived_at.is_some()))
        else {
            self.view
                .error(super::ui::tr("no item selected").to_string());
            return;
        };
        if self.view.marked.remove(&key) {
            self.view.info(format!(
                "unmarked {key} · {} marked",
                self.view.marked.len()
            ));
        } else {
            self.view.marked.insert(key.clone());
            let action = if archived { "A restore" } else { "A archive" };
            self.view.info(format!(
                "marked {key} · {} marked · m move · {action} · Esc clear",
                self.view.marked.len()
            ));
        }
    }

    fn open_batch_move_picker(&mut self) {
        let mut keys: Vec<String> = self.view.marked.iter().cloned().collect();
        keys.sort();
        if keys.is_empty() {
            self.view
                .error(super::ui::tr("no items marked").to_string());
            return;
        }

        let items: Vec<&Item> = keys
            .iter()
            .filter_map(|key| self.view.items.iter().find(|item| &item.key == key))
            .collect();
        if items.len() != keys.len() {
            self.view.error(
                super::ui::tr("some marked items are not visible; reload with r").to_string(),
            );
            return;
        }
        if let Some(archived) = items.iter().find(|item| item.archived_at.is_some()) {
            self.view.error(format!(
                "{} is archived; restore it first (Space · A)",
                archived.key
            ));
            return;
        }

        let mut options: Option<Vec<Status>> = None;
        for item in &items {
            let allowed: Vec<Status> = allowed_transitions(item.status)
                .into_iter()
                .filter(|status| *status != Status::Blocked)
                .collect();
            options = Some(match options {
                None => allowed,
                Some(current) => current
                    .into_iter()
                    .filter(|status| allowed.contains(status))
                    .collect(),
            });
        }
        let options = options.unwrap_or_default();
        if options.is_empty() {
            self.view
                .error(super::ui::tr("the marked items have no legal move in common").to_string());
            return;
        }

        self.view.batch_move = Some(BatchMovePicker {
            item_keys: keys,
            options,
            selected: 0,
        });
        self.view.info(format!(
            "batch move {} item(s): ↑/↓ select · Enter apply · Esc cancel",
            self.view.marked.len()
        ));
    }

    fn submit_batch_move(&mut self, keys: Vec<String>, target: Status) {
        let config = self.config.clone();
        if target == Status::Done && moves::done_gate_runs_checks(&config, &self.board) {
            self.view.error(
                "batch Done is disabled while Definition of Done checks are enabled; accept Review items one at a time (or use the CLI)"
                    .to_string(),
            );
            return;
        }
        match move_many(
            &mut self.store,
            &self.board,
            &config,
            &keys,
            target,
            MoveOptions::default(),
        ) {
            Ok(outcome) => {
                self.last_move = None;
                self.view.marked.clear();
                self.pending_select = outcome.items.first().map(|item| item.key.clone());
                let mut message = format!(
                    "moved {} item(s) to {}",
                    outcome.items.len(),
                    super::ui::status_label(target)
                );
                if !outcome.warnings.is_empty() {
                    message.push_str(&format!(" · {}", outcome.warnings.join("; ")));
                }
                self.view.info(message);
                self.reload_requested = true;
            }
            Err(error) => self.view.error(format!("batch move: {error:#}")),
        }
    }

    /// Archive marked items, or restore them when they are already archived.
    ///
    /// The Archived column doubles as the restore surface: marking an archived
    /// card and pressing `A` brings it back instead of archiving it again.
    fn archive_marked(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let mut keys: Vec<String> = self.view.marked.iter().cloned().collect();
        keys.sort();
        if keys.is_empty() {
            self.view
                .error(super::ui::tr("mark items with Space before archiving").to_string());
            return;
        }

        // Restoring is harmless, but archiving work that is already in the
        // flow changes sprint accounting (remaining, WIP, close carryover).
        let active: Vec<(String, Status)> = keys
            .iter()
            .filter_map(|key| self.view.items.iter().find(|item| &item.key == key))
            .filter(|item| item.archived_at.is_none() && item.status.is_in_flight())
            .map(|item| (item.key.clone(), item.status))
            .collect();
        if active.is_empty() {
            self.apply_archive(keys);
        } else {
            self.view.pending_archive = Some(PendingArchive { keys, active });
        }
    }

    fn apply_archive(&mut self, keys: Vec<String>) {
        let herdr = Herdr::new();
        let mut archived = 0;
        let mut restored = 0;
        let mut restored_from_closed = 0;
        for key in &keys {
            let Ok(Some(before)) = self.store.get_item(self.board.id, key) else {
                continue;
            };
            if before.archived_at.is_some() {
                match self.store.unarchive_item(self.board.id, key) {
                    Ok(item) => {
                        // In-flight work from a closed sprint is carried over
                        // to the backlog on restore; say so, because it will
                        // not reappear where it was archived.
                        if item.sprint_id != before.sprint_id {
                            restored_from_closed += 1;
                        }
                        restored += 1;
                    }
                    Err(error) => {
                        self.view.error(format!("restore {key}: {error}"));
                        return;
                    }
                }
                continue;
            }
            match self.store.archive_item(self.board.id, key) {
                Ok(item) => {
                    clear_item_badges(&herdr, &self.store, &before, self.config.workspace_mode());
                    release_managed_tab(&herdr, &self.store, &before, self.config.workspace_mode());
                    if item.workspace_id.is_some()
                        || item.tab_id.is_some()
                        || item.pane_id.is_some()
                        || item.agent_name.is_some()
                    {
                        let _ = self.store.unlink_item(self.board.id, &item.key);
                    }
                    archived += 1;
                }
                Err(error) => {
                    self.view.error(format!("archive {key}: {error}"));
                    return;
                }
            }
        }
        refresh_workspace_summary(
            &herdr,
            &self.store,
            &self.board,
            self.config.workspace_mode(),
        );
        self.view.marked.clear();
        let mut message = match (archived, restored) {
            (archived, 0) => format!("archived {archived} item(s)"),
            (0, restored) => format!("restored {restored} item(s)"),
            (archived, restored) => {
                format!("archived {archived} item(s) · restored {restored} item(s)")
            }
        };
        if restored_from_closed > 0 {
            message.push_str(&format!(
                " · {restored_from_closed} from closed sprint(s) returned to the backlog"
            ));
        }
        self.view.info(message);
        self.reload_requested = true;
    }

    /// Move one item through the shared move service (guards, warnings and
    /// Herdr side effects). Review -> Done goes through `spawn_done_flow`.
    fn move_with_side_effects(
        &mut self,
        key: &str,
        to: Status,
        force: bool,
    ) -> anyhow::Result<MoveOutcome> {
        let config = self.config.clone();
        move_one(
            &mut self.store,
            &self.board,
            &config,
            key,
            to,
            MoveOptions {
                force,
                skip_herdr: false,
            },
        )
    }

    fn undo_last_move(&mut self) {
        let Some(undo) = self.last_move.clone() else {
            self.view.info(super::ui::tr("nothing to undo").to_string());
            return;
        };
        if self.guard_read_only() {
            return;
        }
        match self.store.get_item(self.board.id, &undo.key) {
            Ok(Some(item)) if item.status == undo.to => {
                match self
                    .move_with_side_effects(&undo.key, undo.from, true)
                    .map(|outcome| outcome.items.into_iter().next())
                {
                    Ok(Some(item)) => {
                        self.last_move = None;
                        self.pending_select = Some(item.key.clone());
                        self.view.info(format!(
                            "undid {} -> {}",
                            item.key,
                            super::ui::status_label(item.status)
                        ));
                        self.reload_requested = true;
                    }
                    Ok(None) => self.reload_requested = true,
                    Err(error) => self.view.error(format!("undo: {error}")),
                }
            }
            Ok(Some(item)) => self.view.info(format!(
                "cannot undo: {} is now {}",
                item.key,
                super::ui::status_label(item.status)
            )),
            Ok(None) => self
                .view
                .error(format!("cannot undo: {} no longer exists", undo.key)),
            Err(error) => self.view.error(format!("undo: {error}")),
        }
    }

    fn open_move_picker(&mut self) {
        if self.guard_read_only() {
            return;
        }
        if !self.view.marked.is_empty() {
            self.open_batch_move_picker();
            return;
        }
        let Some((key, from)) = self
            .view
            .selected_item()
            .map(|item| (item.key.clone(), item.status))
        else {
            self.view
                .error(super::ui::tr("no item selected").to_string());
            return;
        };
        let options = allowed_transitions(from);
        if options.is_empty() {
            self.view
                .error(format!("{} has no available transitions", key));
            return;
        }
        self.view.move_picker = Some(MovePicker {
            item_key: key,
            from,
            options,
            selected: 0,
        });
    }

    fn open_link_form(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some(item) = self.view.selected_item() else {
            self.view
                .error(super::ui::tr("no item selected").to_string());
            return;
        };
        self.view.link_form = Some(LinkForm {
            item_key: item.key.clone(),
            workspace: item.workspace_id.clone().unwrap_or_default(),
            tab: item.tab_id.clone().unwrap_or_default(),
            pane: item.pane_id.clone().unwrap_or_default(),
            agent: item.agent_name.clone().unwrap_or_default(),
            field: LinkField::Workspace,
        });
    }

    fn open_unlink(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some(item) = self.view.selected_item() else {
            self.view
                .error(super::ui::tr("no item selected").to_string());
            return;
        };
        let has_link = item.workspace_id.is_some()
            || item.tab_id.is_some()
            || item.pane_id.is_some()
            || item.agent_name.is_some();
        if !has_link {
            self.view
                .error(format!("{} has no link to clear", item.key));
            return;
        }
        self.view.pending_unlink = Some(item.key.clone());
    }

    fn submit_link(&mut self) {
        let Some(form) = self.view.link_form.clone() else {
            return;
        };
        let workspace = clean_option(&form.workspace);
        let tab = clean_option(&form.tab);
        let pane = clean_option(&form.pane);
        let agent = clean_option(&form.agent);
        if workspace.is_none() && tab.is_none() && pane.is_none() && agent.is_none() {
            self.view
                .error("link: provide at least one field".to_string());
            return;
        }

        match self.store.link_item(
            self.board.id,
            &form.item_key,
            workspace.as_deref(),
            pane.as_deref(),
            tab.as_deref(),
            agent.as_deref(),
        ) {
            Ok(item) => {
                refresh_item_badges(
                    &Herdr::new(),
                    &self.store,
                    &item,
                    self.config.workspace_mode(),
                );
                self.view.info(format!("{} link updated", item.key));
                self.view.link_form = None;
                self.pending_select = Some(item.key);
                self.reload_requested = true;
            }
            Err(error) => self.view.error(format!("link: {error}")),
        }
    }

    fn request_done(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some((key, status)) = self
            .view
            .selected_item()
            .map(|item| (item.key.clone(), item.status))
        else {
            self.view
                .error(super::ui::tr("no item selected").to_string());
            return;
        };

        if status == Status::Review {
            self.view.pending_done = Some(key);
        } else {
            self.view.error(format!(
                "{} is {}; Done can only be accepted from Review",
                key,
                super::ui::status_label(status)
            ));
        }
    }

    fn open_note_form(&mut self, action: NoteAction) {
        if self.guard_read_only() {
            return;
        }
        let Some((key, status)) = self
            .view
            .selected_item()
            .map(|item| (item.key.clone(), item.status))
        else {
            self.view
                .error(super::ui::tr("no item selected").to_string());
            return;
        };

        // Reject early instead of opening a prompt that can only fail on submit.
        let prompt = match action {
            NoteAction::Block => {
                if !can_transition(status, Status::Blocked) {
                    self.view.error(format!(
                        "{key} is {}; only In Progress or Review can be blocked",
                        super::ui::status_label(status)
                    ));
                    return;
                }
                "block: type a reason (Enter to submit)"
            }
            NoteAction::Unblock => {
                if status != Status::Blocked {
                    self.view.error(format!(
                        "{key} is {}; only Blocked items can be unblocked",
                        super::ui::status_label(status)
                    ));
                    return;
                }
                "unblock: type a note (Enter to submit)"
            }
        };
        self.view.note_form = Some(NoteForm {
            item_key: key,
            action,
            text: String::new(),
        });
        self.view.info(prompt);
    }

    fn submit_note(&mut self) {
        let Some(form) = self.view.note_form.clone() else {
            return;
        };
        let note = clean_option(&form.text);
        let result = match form.action {
            NoteAction::Block => {
                self.store
                    .block_item(self.board.id, &form.item_key, note.as_deref())
            }
            NoteAction::Unblock => {
                self.store
                    .unblock_item(self.board.id, &form.item_key, note.as_deref())
            }
        };

        match result {
            Ok(item) => {
                refresh_item_badges(
                    &Herdr::new(),
                    &self.store,
                    &item,
                    self.config.workspace_mode(),
                );
                self.view.info(match form.action {
                    NoteAction::Block => format!("{} blocked", item.key),
                    NoteAction::Unblock => format!("{} unblocked", item.key),
                });
                self.view.note_form = None;
                self.pending_select = Some(item.key);
                self.reload_requested = true;
            }
            Err(error) => {
                let action = match form.action {
                    NoteAction::Block => "block",
                    NoteAction::Unblock => "unblock",
                };
                self.view.error(format!("{action}: {error}"));
            }
        }
    }

    fn open_prompt_form(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some((key, agent)) = self
            .view
            .selected_item()
            .map(|item| (item.key.clone(), item.agent_name.clone()))
        else {
            self.view
                .error(super::ui::tr("no item selected").to_string());
            return;
        };

        if agent.is_none() {
            self.view.error(format!(
                "{key} has no linked agent; press s to start it or L to link one"
            ));
            return;
        }

        self.view.prompt_form = Some(PromptForm {
            item_key: key,
            text: String::new(),
        });
        self.view
            .info("prompt: type a message (Enter to send, Esc to cancel)".to_string());
    }

    fn submit_prompt(&mut self) {
        let Some(form) = self.view.prompt_form.clone() else {
            return;
        };
        let board = self.board.clone();

        match prompt_item(&mut self.store, &board, &form.item_key, &form.text, None) {
            Ok(outcome) => {
                self.view.info(format!(
                    "sent {} chars to {} ({})",
                    outcome.chars, outcome.agent_name, outcome.key
                ));
                self.view.prompt_form = None;
                self.reload_requested = true;
            }
            Err(error) => self.view.error(format!("prompt: {error}")),
        }
    }

    fn focus_selected_agent(&mut self) {
        let Some(name) = self
            .view
            .selected_item()
            .and_then(|item| item.agent_name.clone())
        else {
            self.view
                .error("selected item has no linked agent".to_string());
            return;
        };

        match Herdr::new().agent_focus(&name) {
            Ok(()) => self.view.info(format!("focused agent {name}")),
            Err(error) => self.view.error(format!("focus: {error}")),
        }
    }

    fn open_sprint_form(&mut self) {
        let days = self.config.sprint_days();
        let mut form = SprintForm::new(days);
        // Scheduling is always allowed; starting is guarded by the store.
        if let Ok(Some(active)) = self.store.current_sprint(self.board.id) {
            form.mode = SprintMode::PlanOnly;
            self.view.info(format!(
                "{} is active; this form will plan the next sprint",
                active.name
            ));
        } else {
            self.view
                .info("start sprint: set days, goal and mode · Enter on [ Start ]".to_string());
        }
        self.view.sprint_form = Some(form);
    }

    fn submit_sprint_form(&mut self) {
        let Some(form) = self.view.sprint_form.clone() else {
            return;
        };
        let days = match form.days.trim().parse::<u32>() {
            Ok(days) if crate::domain::is_valid_sprint_length(days) => days,
            _ => {
                self.view.error(format!(
                    "start sprint: days must be 1..={}",
                    crate::domain::MAX_SPRINT_DAYS
                ));
                return;
            }
        };

        let name = format!("sprint-{}", ZonedDateTime::now().strftime("%Y-%m-%d"));
        let goal = clean_option(&form.goal);
        let result = match form.mode {
            SprintMode::StartNow => self
                .store
                .start_sprint(self.board.id, &name, days, goal.as_deref())
                .map(|sprint| (sprint, true)),
            SprintMode::PlanOnly => self
                .store
                .schedule_sprint(self.board.id, &name, days, goal.as_deref())
                .map(|sprint| (sprint, false)),
        };

        match result {
            Ok((sprint, started)) => {
                self.view.sprint_form = None;
                if started {
                    // A new sprint means new work: leave any history view
                    // behind and follow the freshly started sprint.
                    self.view.sprint_view = SprintView::Sprint(sprint.id);
                    self.view.selected_col = 0;
                    self.view.selected_row = 0;
                    self.view.details_scroll = 0;
                    self.view
                        .info(format!("started {} ({} days)", sprint.name, days));
                } else {
                    self.view
                        .info(format!("planned {} ({} days)", sprint.name, days));
                }
                self.reload_requested = true;
            }
            Err(error) => self.view.error(format!("sprint: {error}")),
        }
    }

    fn open_sprint_edit_form(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let SprintView::Sprint(id) = self.view.sprint_view else {
            self.view
                .error("select a sprint first (V), then press E".to_string());
            return;
        };
        let Some(sprint) = self.view.sprints.iter().find(|sprint| sprint.id == id) else {
            self.view
                .error("sprint not found; press r to reload".to_string());
            return;
        };
        if sprint.state.is_finished() {
            self.view
                .error(format!("{} is {} and read-only", sprint.name, sprint.state));
            return;
        }

        let days = sprint.total_days().unwrap_or(0);
        self.view.sprint_edit_form = Some(SprintEditForm {
            sprint_id: sprint.id,
            name: sprint.name.clone(),
            days: days.to_string(),
            goal: sprint.goal.clone().unwrap_or_default(),
            field: SprintEditField::Name,
        });
        self.view
            .info("edit sprint: Tab field · Enter on [ Save ] · Esc cancel".to_string());
    }

    fn submit_sprint_edit_form(&mut self) {
        let Some(form) = self.view.sprint_edit_form.clone() else {
            return;
        };
        let days = match form.days.trim().parse::<u32>() {
            Ok(days) if crate::domain::is_valid_sprint_length(days) => days,
            _ => {
                self.view.error(format!(
                    "edit sprint: days must be 1..={}",
                    crate::domain::MAX_SPRINT_DAYS
                ));
                return;
            }
        };
        let name = form.name.trim();
        if name.is_empty() {
            self.view
                .error("edit sprint: name must not be empty".to_string());
            return;
        }

        let goal = clean_option(&form.goal);
        let edit = SprintEdit {
            name: Some(name.to_string()),
            days: Some(days),
            goal: Some(goal),
        };
        match self
            .store
            .update_sprint(self.board.id, form.sprint_id, &edit)
        {
            Ok(sprint) => {
                self.view.sprint_edit_form = None;
                self.view
                    .info(format!("updated {} ({} days)", sprint.name, days));
                self.reload_requested = true;
            }
            Err(error) => self.view.error(format!("edit sprint: {error}")),
        }
    }

    fn request_close_sprint(&mut self) {
        let Some(sprint) = self.store.current_sprint(self.board.id).ok().flatten() else {
            self.view.error("no active sprint".to_string());
            return;
        };

        // Query the active sprint directly: the board may be showing a
        // historical sprint, whose item list must not affect this preview.
        let items = match self
            .store
            .list_items_for_sprint(self.board.id, sprint.id, true)
        {
            Ok(items) => items,
            Err(error) => {
                self.view.error(format!("close sprint: {error}"));
                return;
            }
        };

        let mut done_points = 0u32;
        let mut done_count = 0u32;
        let mut carryover_count = 0u32;
        let mut archived_count = 0u32;
        let mut archived_points = 0u32;
        for item in &items {
            match item.status {
                Status::Done => {
                    done_count += 1;
                    done_points += item.points.unwrap_or(0);
                }
                Status::Cancelled => {}
                // Archived work leaves the sprint as-is; it is not reopened
                // as backlog, but it is reported so the preview matches close.
                _ if item.archived_at.is_some() => {
                    archived_count += 1;
                    archived_points += item.points.unwrap_or(0);
                }
                _ => carryover_count += 1,
            }
        }

        let goal_progress = GoalProgress::of(&items);
        let goal_met = if sprint.goal.is_some() {
            goal_progress.suggested_outcome()
        } else {
            None
        };
        self.view.pending_close_sprint = Some(CloseSprintPreview {
            name: sprint.name,
            done_points,
            done_count,
            carryover_count,
            archived_count,
            archived_points,
            goal: sprint.goal,
            goal_progress,
            goal_met,
        });
    }

    fn confirm_close_sprint(&mut self) {
        let goal_met = self
            .view
            .pending_close_sprint
            .as_ref()
            .and_then(|preview| preview.goal_met);
        match self
            .store
            .close_sprint_with_goal(self.board.id, goal_met, None)
        {
            Ok(summary) => {
                let herdr = Herdr::new();
                for item in &summary.carryover {
                    clear_item_badges(&herdr, &self.store, item, self.config.workspace_mode());
                    release_managed_tab(&herdr, &self.store, item, self.config.workspace_mode());
                }
                refresh_workspace_summary(
                    &herdr,
                    &self.store,
                    &self.board,
                    self.config.workspace_mode(),
                );

                self.view.pending_close_sprint = None;
                let mut message = format!(
                    "closed {}: {} done ({} pts), {} to backlog, {} archived",
                    summary.sprint.name,
                    summary.done_count,
                    summary.done_points,
                    summary.carryover_count,
                    summary.archived_count
                );
                match crate::service::increment::tag_increment(
                    &self.config,
                    &self.board,
                    &summary.sprint,
                ) {
                    Ok(Some(tag)) => message.push_str(&format!(" · tagged {tag}")),
                    Ok(None) => {}
                    Err(error) => message.push_str(&format!(" · tag: {error:#}")),
                }
                self.view.info(message);
                self.reload_requested = true;
            }
            Err(error) => {
                self.view.pending_close_sprint = None;
                self.view.error(format!("close sprint: {error}"));
            }
        }
    }

    fn open_planner(&mut self) {
        self.view.planner_open = true;
        self.view.planner.scroll_back = 0;
        self.view
            .info("sprint planner: describe requirements · Ctrl+G drafts the sprint".to_string());
    }

    fn close_planner(&mut self) {
        self.view.planner_open = false;
        self.view.planner_preview = None;
        self.view
            .info("sprint planner closed · G to reopen".to_string());
    }

    /// Start over with a brand-new session id, so the headless agent also
    /// forgets the old conversation.
    fn clear_planner(&mut self) {
        self.view.planner = PlannerView::default();
        self.view.planner_preview = None;
        self.view
            .planner
            .note(ChatRole::Info, "conversation cleared · new session");
    }

    fn submit_planner_message(&mut self) {
        if self.view.planner.busy {
            return;
        }
        let text = self.view.planner.input.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.view.planner.input.clear();
        self.view.planner.note(ChatRole::User, text.clone());
        self.view.planner.busy = true;
        self.spawn_planner_turn(text, PlannerTurn::Chat);
    }

    fn generate_planner_plan(&mut self) {
        if self.view.planner.busy {
            return;
        }
        if !self
            .view
            .planner
            .messages
            .iter()
            .any(|message| message.role == ChatRole::User)
        {
            self.view.planner.note(
                ChatRole::Error,
                "describe your requirements before generating a plan",
            );
            return;
        }
        if let Ok(Some(active)) = self.store.current_sprint(self.board.id) {
            self.view.planner.note(
                ChatRole::Error,
                format!(
                    "{} is active; close it from the board (X) before starting a new sprint",
                    active.name
                ),
            );
            return;
        }

        self.view
            .planner
            .note(ChatRole::Info, "drafting the sprint plan…");
        self.view.planner.busy = true;
        self.spawn_planner_turn(PLAN_REQUEST.to_string(), PlannerTurn::Plan);
    }

    fn spawn_planner_turn(&mut self, message: String, turn: PlannerTurn) {
        let config = self.config.clone();
        let planner = config.sprint_planner.clone();
        let session = self.view.planner.session.clone();
        let board = self.board.clone();
        let today = ZonedDateTime::now().date();
        let cwd = self
            .board
            .repo_root
            .as_deref()
            .map(std::path::PathBuf::from)
            .filter(|path| path.is_dir())
            .unwrap_or_else(|| {
                std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."))
            });

        // The planner sees the unsprinted product backlog so it can reuse
        // existing keys instead of duplicating work.
        let backlog = self
            .store
            .list_items(
                self.board.id,
                ItemFilter {
                    status: None,
                    sprint: SprintFilter::Backlog,
                    include_archived: false,
                },
            )
            .unwrap_or_default();

        let product_goal = self.view.product_goal.clone();
        let forecast = crate::service::flow::velocity_forecast(
            &self.view.sprints,
            config.sprint.forecast_sprints(),
        );
        let result_session = session.clone();
        let tx = self.planner_tx.clone();
        std::thread::spawn(move || {
            // Detection walks the skill directories, so keep it off the UI
            // thread along with the rest of the planner turn.
            let workflow = detect_workflow(planner.skills);
            let system = crate::service::planner::system_prompt_with_context(
                &board,
                today,
                workflow.as_ref(),
                &backlog,
                product_goal.as_deref(),
                forecast.as_ref(),
            );
            let result = run_turn(&planner, &session, &system, &cwd, &message)
                .map_err(|error| format!("{error}"));
            let _ = tx.send(PlannerResult {
                session: result_session,
                turn,
                result,
                requirements_expected: workflow.is_some(),
            });
        });
    }

    fn accept_planner_plan(&mut self) {
        let Some(preview) = self.view.planner_preview.clone() else {
            return;
        };
        if let Ok(Some(active)) = self.store.current_sprint(self.board.id) {
            self.view.planner_preview = None;
            self.view.planner.note(
                ChatRole::Error,
                format!(
                    "{} is active; close it from the board (X), then press Ctrl+G again",
                    active.name
                ),
            );
            return;
        }

        let name = format!("sprint-{}", ZonedDateTime::now().strftime("%Y-%m-%d"));

        // Persist the requirements document before touching SQLite. If the
        // write fails the preview stays open, so the user can fix the path and
        // retry instead of ending up with a sprint and no document.
        let mut document_path = None;
        if let Some(document) = preview.plan.requirements.as_deref() {
            let repo_root = self.board.repo_root.clone();
            let Some(repo_root) = repo_root.filter(|path| std::path::Path::new(path).is_dir())
            else {
                self.view.planner.note(
                    ChatRole::Error,
                    "this board has no repository root, so the requirements document cannot be saved",
                );
                return;
            };
            match save_requirements_doc(std::path::Path::new(&repo_root), &name, document) {
                Ok(path) => {
                    document_path = Some(
                        path.strip_prefix(&repo_root)
                            .unwrap_or(&path)
                            .display()
                            .to_string(),
                    );
                }
                Err(error) => {
                    self.view.planner.note(
                        ChatRole::Error,
                        format!("could not save the requirements document: {error}"),
                    );
                    return;
                }
            }
        }

        let new_items: Vec<NewItem> = preview
            .plan
            .items
            .iter()
            .filter(|item| item.existing_key.is_none())
            .map(|item| item.to_new_item())
            .collect();
        let reuse_keys: Vec<String> = preview
            .plan
            .items
            .iter()
            .filter_map(|item| item.existing_key.clone())
            .collect();
        match self.store.start_sprint_with_plan(
            self.board.id,
            &name,
            preview.plan.days,
            preview.plan.goal.as_deref(),
            &new_items,
            &reuse_keys,
        ) {
            Ok((sprint, created, reused)) => {
                for item in preview.plan.items.iter().filter(|item| item.goal_item) {
                    if let Some(key) = &item.existing_key
                        && let Err(error) = self.store.set_goal_item(self.board.id, key, true)
                    {
                        self.view
                            .error(format!("mark {key} as a goal item: {error}"));
                    }
                }
                if let Some(path) = document_path.as_deref()
                    && let Err(error) =
                        self.store
                            .set_sprint_requirements(self.board.id, sprint.id, Some(path))
                {
                    self.view.error(format!(
                        "{} created, but linking the requirements document failed: {error}",
                        sprint.name
                    ));
                }
                self.view.planner_preview = None;
                self.view.planner_open = false;
                self.view.sprint_view = SprintView::Sprint(sprint.id);
                self.view.selected_col = 0;
                self.view.selected_row = 0;
                self.view.details_scroll = 0;
                self.pending_select = created
                    .first()
                    .or_else(|| reused.first())
                    .map(|item| item.key.clone());
                let mut message =
                    format!("started {} with {} new item(s)", sprint.name, created.len());
                if !reused.is_empty() {
                    message.push_str(&format!(" and {} reused", reused.len()));
                }
                if let Some(document) = document_path {
                    message.push_str(&format!(" · requirements: {document}"));
                }
                self.view.info(message);
                self.reload_requested = true;
            }
            Err(error) => {
                self.view.planner_preview = None;
                self.view.planner.note(
                    ChatRole::Error,
                    format!("could not create the sprint: {error}"),
                );
            }
        }
    }

    fn plan_selected_item(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some((key, sprint_id, status)) = self
            .view
            .selected_item()
            .map(|item| (item.key.clone(), item.sprint_id, item.status))
        else {
            self.view
                .error(super::ui::tr("no item selected").to_string());
            return;
        };

        if matches!(status, Status::Done | Status::Cancelled) {
            self.view.error(format!(
                "{key} is {}; cannot plan it",
                super::ui::status_label(status)
            ));
            return;
        }
        let Some(sprint) = self.store.current_sprint(self.board.id).ok().flatten() else {
            self.view.error("no active sprint".to_string());
            return;
        };

        let target = if sprint_id == Some(sprint.id) {
            None
        } else {
            Some(sprint.id)
        };
        match self.store.set_item_sprint(self.board.id, &key, target) {
            Ok(item) => {
                self.view.info(if target.is_some() {
                    format!("{} planned into {}", item.key, sprint.name)
                } else {
                    format!("{} returned to backlog", item.key)
                });
                self.pending_select = Some(item.key);
                self.reload_requested = true;
            }
            Err(error) => self.view.error(format!("plan: {error}")),
        }
    }

    fn open_sprint_history(&mut self) {
        match self.store.list_sprints(self.board.id) {
            Ok(sprints) => {
                self.view.sprints = sprints;
                let selected = match self.view.sprint_view {
                    SprintView::All => 0,
                    SprintView::Sprint(id) => self
                        .view
                        .sprints
                        .iter()
                        .position(|sprint| sprint.id == id)
                        .map(|index| index + 1)
                        .unwrap_or(0),
                };
                self.view.sprint_history = Some(SprintHistory { selected });
                self.view
                    .info("sprint history: ↑/↓ select · Enter view · Esc close".to_string());
            }
            Err(error) => self.view.error(format!("sprint history: {error}")),
        }
    }

    fn apply_sprint_history_selection(&mut self) {
        let Some(selected) = self
            .view
            .sprint_history
            .as_ref()
            .map(|history| history.selected)
        else {
            return;
        };

        let target = if selected == 0 {
            SprintView::All
        } else {
            let Some(sprint) = self.view.sprints.get(selected - 1) else {
                return;
            };
            SprintView::Sprint(sprint.id)
        };
        let label = match target {
            SprintView::All => "all items".to_string(),
            SprintView::Sprint(id) => self
                .view
                .sprints
                .iter()
                .find(|sprint| sprint.id == id)
                .map(|sprint| format!("{} ({})", sprint.name, sprint.state.as_str()))
                .unwrap_or_else(|| format!("#{id}")),
        };

        self.view.sprint_view = target;
        self.view.sprint_history = None;
        self.view.selected_col = 0;
        self.view.selected_row = 0;
        self.view.details_scroll = 0;
        match self.load_items() {
            Ok(()) => self.view.info(format!("viewing {label}")),
            Err(error) => self.view.error(format!("view: {error}")),
        }
    }

    fn open_burndown(&mut self) {
        let sprint = match self.store.current_sprint(self.board.id) {
            Ok(Some(sprint)) => sprint,
            Ok(None) => match self.store.last_closed_sprint(self.board.id) {
                Ok(Some(sprint)) => sprint,
                Ok(None) => {
                    self.view
                        .error(super::ui::tr("no active or closed sprint").to_string());
                    return;
                }
                Err(error) => {
                    self.view.error(format!("burndown: {error}"));
                    return;
                }
            },
            Err(error) => {
                self.view.error(format!("burndown: {error}"));
                return;
            }
        };

        match self.store.list_snapshots(sprint.id) {
            Ok(snapshots) => {
                self.view.burndown = Some(BurndownView { sprint, snapshots });
                self.view.info("burndown: Esc close".to_string());
            }
            Err(error) => self.view.error(format!("burndown: {error}")),
        }
    }

    fn open_cfd(&mut self) {
        let sprint = match self.store.current_sprint(self.board.id) {
            Ok(Some(sprint)) => sprint,
            Ok(None) => match self.store.last_closed_sprint(self.board.id) {
                Ok(Some(sprint)) => sprint,
                Ok(None) => {
                    self.view
                        .error(super::ui::tr("no active or closed sprint").to_string());
                    return;
                }
                Err(error) => {
                    self.view.error(format!("cfd: {error}"));
                    return;
                }
            },
            Err(error) => {
                self.view.error(format!("cfd: {error}"));
                return;
            }
        };

        match self.store.cfd_points(&sprint, ZonedDateTime::now().date()) {
            Ok(points) => {
                self.view.cfd = Some(CfdView { sprint, points });
                self.view.info("cfd: Esc close".to_string());
            }
            Err(error) => self.view.error(format!("cfd: {error}")),
        }
    }

    fn open_swimlane(&mut self) {
        self.view.swimlane = Some(SwimlaneView {
            items: self.view.items.clone(),
            group_by: SwimlaneGroup::Kind,
        });
        self.view.info("swimlane: g group · Esc close".to_string());
    }

    fn open_standup(&mut self) {
        match self.standup_snapshot() {
            Ok(standup) => {
                self.view.standup = Some(standup);
                self.view
                    .info("standup: ↑/↓ scroll · r refresh · w write · Esc close".to_string());
            }
            Err(error) => self.view.error(format!("standup: {error}")),
        }
    }

    /// The report covers the whole board, not just the sprint slice currently
    /// on screen, so it matches `herdr-scrum standup`.
    fn standup_snapshot(&self) -> Result<StandupView, StoreError> {
        let items = self.store.list_items(
            self.board.id,
            ItemFilter {
                status: None,
                sprint: SprintFilter::All,
                include_archived: false,
            },
        )?;
        let events = self.store.events_for_board(self.board.id)?;
        let now = Timestamp::now();
        let mut report = build_standup_report(
            &items,
            &events,
            &self.view.agent_status,
            now,
            now.checked_sub(SignedDuration::from_hours(24))
                .expect("24 hours before now is in range"),
        );
        let sprint = self.store.current_sprint(self.board.id)?;
        attach_sprint_goal(
            &mut report,
            sprint.as_ref(),
            &items,
            &self.view.agent_status,
        );
        Ok(StandupView {
            report,
            scroll: 0,
            message: None,
        })
    }

    fn refresh_standup(&mut self) {
        match self.standup_snapshot() {
            Ok(mut standup) => {
                standup.message = Some("standup refreshed".to_string());
                self.view.standup = Some(standup);
            }
            Err(error) => {
                if let Some(standup) = &mut self.view.standup {
                    standup.message = Some(format!("refresh: {error}"));
                }
            }
        }
    }

    fn scroll_standup(&mut self, delta: i32) {
        if let Some(standup) = &mut self.view.standup {
            let next = i32::from(standup.scroll) + delta;
            standup.scroll = next.clamp(0, i32::from(u16::MAX)) as u16;
        }
    }

    /// Snapshot the selected item (plus its events) into the detail overlay.
    /// Rendering clamps the scroll offset, so End can simply ask for u16::MAX.
    fn open_item_detail(&mut self) {
        let Some(item) = self.view.selected_item().cloned() else {
            self.view
                .error(super::ui::tr("no item selected").to_string());
            return;
        };
        if let Err(error) = self.ensure_selected_events() {
            self.view.error(format!("events: {error}"));
        }
        let events = self.view.events.get(&item.id).cloned().unwrap_or_default();
        let stamp = self.detail_stamp_for(item.id);
        self.view.item_detail = Some(ItemDetailView {
            item,
            events,
            scroll: 0,
        });
        self.detail_stamp = Some(stamp);
        self.view
            .info("details: ↑/↓ scroll · Esc close".to_string());
    }

    fn scroll_item_detail(&mut self, delta: i32) {
        if let Some(detail) = &mut self.view.item_detail {
            let next = i32::from(detail.scroll) + delta;
            detail.scroll = next.clamp(0, i32::from(u16::MAX)) as u16;
        }
    }

    /// Stamp identifying the current review/finalize round for an item.
    ///
    /// The detail overlay is a snapshot; comparing this before and after a
    /// reload lets an async verdict (`finalized`, `finalize failed`, a review
    /// result) refresh the overlay once, without reshuffling text every poll.
    fn detail_stamp_for(&self, item_id: i64) -> String {
        let review = self
            .view
            .reviews
            .get(&item_id)
            .map(|review| {
                format!(
                    "{}:{}",
                    review.state.as_str(),
                    review.finished_at.as_deref().unwrap_or("")
                )
            })
            .unwrap_or_default();
        let finalize = self
            .view
            .finalizes
            .get(&item_id)
            .map(|finalize| {
                format!(
                    "{}:{}",
                    finalize.state.as_str(),
                    finalize.finished_at.as_deref().unwrap_or("")
                )
            })
            .unwrap_or_default();
        format!("{review}|{finalize}")
    }

    /// Reload an open detail overlay from the store, keeping its scroll offset.
    /// Rendering clamps the offset to the new content, so a shorter snapshot is
    /// safe. This is deliberately separate from [`App::reload`]: background
    /// refreshes must not reshuffle text while it is being read.
    ///
    /// `quiet` suppresses the status message for automatic refreshes.
    fn refresh_item_detail(&mut self, quiet: bool) {
        let Some(key) = self
            .view
            .item_detail
            .as_ref()
            .map(|detail| detail.item.key.clone())
        else {
            return;
        };
        // Query by key instead of looking in `view.items`: the item may have
        // moved out of the current sprint view since the overlay opened.
        let item = match self.store.get_item(self.board.id, &key) {
            Ok(Some(item)) => item,
            Ok(None) => {
                self.view.error(format!("{key} is no longer available"));
                return;
            }
            Err(error) => {
                self.view.error(format!("refresh: {error}"));
                return;
            }
        };
        let events = match self.store.events_for_item(item.id) {
            Ok(events) => events,
            Err(error) => {
                self.view.error(format!("refresh: {error}"));
                return;
            }
        };
        let item_id = item.id;
        if let Some(detail) = &mut self.view.item_detail {
            detail.item = item;
            detail.events = events;
        }
        self.detail_stamp = Some(self.detail_stamp_for(item_id));
        if !quiet {
            self.view.info("details refreshed".to_string());
        }
    }

    /// Write the Markdown report next to the repository (or in the current
    /// directory when the board has no repo root).
    /// The sprint a review covers: the active one, else the last closed.
    fn review_sprint(&self) -> anyhow::Result<Sprint> {
        match self.store.current_sprint(self.board.id)? {
            Some(sprint) => Ok(sprint),
            None => self
                .store
                .last_closed_sprint(self.board.id)?
                .ok_or_else(|| anyhow::anyhow!("no active or closed sprint")),
        }
    }

    fn sprint_review_snapshot(&self) -> anyhow::Result<crate::service::increment::SprintReview> {
        let sprint = self.review_sprint()?;
        crate::service::increment::build_sprint_review(
            &self.store,
            &self.config,
            &self.board,
            &sprint,
        )
    }

    fn open_sprint_review(&mut self) {
        match self.sprint_review_snapshot() {
            Ok(review) => {
                self.view.sprint_review = Some(SprintReviewView {
                    review,
                    scroll: 0,
                    feedback_input: None,
                    message: None,
                });
                self.view.info(
                    "sprint review: ↑/↓ scroll · a add feedback · w write · Esc close".to_string(),
                );
            }
            Err(error) => self.view.error(format!("sprint review: {error:#}")),
        }
    }

    fn handle_sprint_review_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        if code == KeyCode::Char('c') && modifiers.contains(KeyModifiers::CONTROL) {
            self.should_quit = true;
            return;
        }
        let Some(view) = &mut self.view.sprint_review else {
            return;
        };
        if let Some(input) = &mut view.feedback_input {
            match code {
                KeyCode::Esc => view.feedback_input = None,
                KeyCode::Enter => {
                    let text = input.trim().to_string();
                    view.feedback_input = None;
                    if !text.is_empty() {
                        self.add_review_feedback(&text);
                    }
                }
                KeyCode::Backspace => {
                    input.pop();
                }
                KeyCode::Char(character) => input.push(character),
                _ => {}
            }
            return;
        }
        match code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('I') => {
                self.view.sprint_review = None;
                self.view.info("sprint review closed".to_string());
            }
            KeyCode::Up | KeyCode::Char('k') | KeyCode::PageUp => {
                view.scroll = view.scroll.saturating_sub(3);
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::PageDown => {
                view.scroll = view.scroll.saturating_add(3);
            }
            KeyCode::Home => view.scroll = 0,
            KeyCode::Char('a') => view.feedback_input = Some(String::new()),
            KeyCode::Char('w') => self.write_sprint_review(),
            KeyCode::Char('r') => self.refresh_sprint_review(None),
            _ => {}
        }
    }

    fn add_review_feedback(&mut self, text: &str) {
        let result = self.review_sprint().and_then(|sprint| {
            crate::service::increment::add_feedback(&mut self.store, &self.board, &sprint, text)
        });
        let message = match result {
            Ok(item) => {
                self.reload_requested = true;
                format!("{} added to the Product Backlog", item.key)
            }
            Err(error) => format!("feedback: {error:#}"),
        };
        self.refresh_sprint_review(Some(message));
    }

    fn refresh_sprint_review(&mut self, message: Option<String>) {
        let snapshot = self.sprint_review_snapshot();
        if let Some(view) = &mut self.view.sprint_review {
            match snapshot {
                Ok(review) => {
                    view.review = review;
                    view.message = message.or_else(|| Some("sprint review refreshed".to_string()));
                }
                Err(error) => view.message = Some(format!("refresh: {error:#}")),
            }
        }
    }

    fn write_sprint_review(&mut self) {
        let Some(view) = &self.view.sprint_review else {
            return;
        };
        let markdown = crate::service::increment::render_sprint_review_markdown(&view.review);
        let message =
            match crate::service::increment::review_doc_path(&self.board, &view.review.sprint) {
                Some(path) => {
                    let written = path
                        .parent()
                        .map(std::fs::create_dir_all)
                        .unwrap_or(Ok(()))
                        .and_then(|()| std::fs::write(&path, markdown));
                    match written {
                        Ok(()) => format!("wrote {}", path.display()),
                        Err(error) => format!("write: {error}"),
                    }
                }
                None => "write: the board has no repository root".to_string(),
            };
        if let Some(view) = &mut self.view.sprint_review {
            view.message = Some(message);
        }
    }

    fn write_standup(&mut self) {
        let Some(standup) = &self.view.standup else {
            return;
        };
        let markdown = render_standup_markdown(&standup.report);
        let dir = self
            .board
            .repo_root
            .as_deref()
            .filter(|path| std::path::Path::new(path).is_dir())
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        let path = dir.join(format!(
            "standup-{}.md",
            ZonedDateTime::now().strftime("%Y-%m-%d")
        ));

        let message = match std::fs::write(&path, markdown) {
            Ok(()) => format!("wrote {}", path.display()),
            Err(error) => format!("write: {error}"),
        };
        if let Some(standup) = &mut self.view.standup {
            standup.message = Some(message);
        }
    }
}

fn clean_option(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{ItemEvent, ItemKind};

    fn status_columns(statuses: &[Status]) -> Vec<BoardColumn> {
        statuses.iter().copied().map(BoardColumn::Status).collect()
    }

    fn test_app() -> App {
        let mut store = Store::open_in_memory().expect("in-memory store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        let (start_tx, start_rx) = mpsc::channel();
        let (planner_tx, planner_rx) = mpsc::channel();
        App {
            view: BoardView {
                board_name: board.name.clone(),
                ..BoardView::default()
            },
            store,
            board,
            keymap: Keymap::default(),
            config: Config::default(),
            config_path: None,
            should_quit: false,
            reload_requested: false,
            edit_requested: None,
            long_text_request: None,
            pending_select: None,
            last_move: None,
            starting: HashMap::new(),
            start_tx,
            start_rx,
            planner_tx,
            planner_rx,
            pending_status: None,
            detail_stamp: None,
            last_refresh: Instant::now(),
            db_mtime: None,
        }
    }

    fn blocked_view() -> BoardView {
        let item = Item {
            id: 7,
            board_id: 1,
            key: "S-7".to_string(),
            kind: ItemKind::Task,
            title: "block me".to_string(),
            description: Some("a description".to_string()),
            acceptance: None,
            status: Status::Blocked,
            priority: 2,
            points: Some(3),
            sprint_id: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            blocked_by: Some(crate::domain::BlockedBy::Human),
            labels: vec!["tui".to_string()],
            external_ref: None,
            created_at: "2026-12-10T00:00:00Z".to_string(),
            updated_at: "2026-12-10T00:00:00Z".to_string(),
            completed_at: None,
            archived_at: None,
            rank: 0,
            parent_id: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            awaiting_agent_work: false,
            goal_item: false,
        };

        let events = vec![
            ItemEvent {
                id: 1,
                item_id: 7,
                at: "2026-12-10T00:00:00Z".to_string(),
                kind: "created".to_string(),
                from_status: None,
                to_status: Some(Status::Backlog),
                // Created events duplicate the title, so they are hidden.
                note: Some("block me".to_string()),
            },
            ItemEvent {
                id: 2,
                item_id: 7,
                at: "2026-12-10T00:01:00Z".to_string(),
                kind: "blocked".to_string(),
                from_status: Some(Status::InProgress),
                to_status: Some(Status::Blocked),
                note: Some("need API key".to_string()),
            },
        ];

        let mut events_by_item = HashMap::new();
        events_by_item.insert(7, events);

        BoardView {
            selected_col: 3, // Blocked
            items: vec![item],
            events: events_by_item,
            ..BoardView::default()
        }
    }

    #[test]
    fn question_mark_toggles_the_help_overlay() {
        let mut app = test_app();

        app.handle_key(KeyCode::Char('?'), KeyModifiers::SHIFT);
        assert!(app.view.help_open);

        // While open, help owns the keys: `q` closes it instead of quitting.
        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert!(!app.view.help_open);
        assert!(!app.should_quit);

        app.handle_key(KeyCode::Char('?'), KeyModifiers::NONE);
        assert!(app.view.help_open);
        app.handle_key(KeyCode::Char('?'), KeyModifiers::NONE);
        assert!(!app.view.help_open);
        assert!(!app.should_quit);
    }

    #[test]
    fn enter_opens_a_read_only_detail_snapshot() {
        let mut app = test_app();
        app.view = blocked_view();

        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);

        let detail = app.view.item_detail.as_ref().expect("detail overlay");
        assert_eq!(detail.item.key, "S-7");
        assert_eq!(detail.events.len(), 2);
        assert_eq!(detail.scroll, 0);

        // Scrolling is clamped at zero and does not mutate the board.
        app.handle_key(KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(app.view.item_detail.as_ref().unwrap().scroll, 0);
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        app.handle_key(KeyCode::PageDown, KeyModifiers::NONE);
        assert_eq!(app.view.item_detail.as_ref().unwrap().scroll, 11);

        // Esc closes the overlay instead of quitting the app.
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.item_detail.is_none());
        assert!(!app.should_quit);
        assert_eq!(app.view.items[0].title, "block me");
    }

    #[test]
    fn enter_without_a_selected_item_reports_an_error() {
        let mut app = test_app();

        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);

        assert!(app.view.item_detail.is_none());
        assert!(app.view.status_is_error);
    }

    fn detail_test_item(app: &mut App) -> Item {
        app.store
            .create_item(
                app.board.id,
                &NewItem {
                    kind: ItemKind::Task,
                    title: "review me".to_string(),
                    description: None,
                    acceptance: None,
                    priority: 3,
                    points: None,
                    labels: Vec::new(),
                    external_ref: None,
                    workspace_id: None,
                    pane_id: None,
                    tab_id: None,
                    agent_name: None,
                    due_on: None,
                    estimate_minutes: None,
                    spent_minutes: None,
                    goal_item: false,
                },
                None,
            )
            .expect("item")
    }

    #[test]
    fn reload_picks_up_config_edits_and_keeps_the_last_good_config() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let mut app = test_app();
        app.config_path = Some(path.clone());

        std::fs::write(
            &path,
            "workspace_mode = \"per-item\"\n[keys]\nreload = \"z\"\n",
        )
        .expect("write config");
        assert_eq!(app.reload_config(), None);
        assert_eq!(
            app.config.workspace_mode(),
            crate::config::WorkspaceMode::PerItem
        );
        assert_eq!(app.keymap.action_for('z'), Some(KeyAction::Reload));

        std::fs::write(&path, "workspace_mode = [").expect("write broken config");
        let problem = app.reload_config().expect("parse error is reported");
        assert!(problem.contains("keeping the previous config"), "{problem}");
        assert_eq!(
            app.config.workspace_mode(),
            crate::config::WorkspaceMode::PerItem
        );
    }

    #[test]
    fn reload_loads_events_only_for_the_selected_item() {
        let mut app = test_app();
        for title in ["first", "second", "third"] {
            app.store
                .create_item(app.board.id, &sample_new_item(title), None)
                .expect("item");
        }
        app.reload();

        let selected = app.view.selected_item().expect("selection").id;
        assert_eq!(
            app.view.events.keys().copied().collect::<Vec<_>>(),
            vec![selected],
            "reload must not read the whole board history"
        );
        assert_eq!(app.view.events_for_selected().len(), 1, "created event");

        app.view.selected_row += 1;
        app.ensure_selected_events().expect("events");
        assert_eq!(app.view.events.len(), 2, "newly selected item is cached");

        app.reload();
        assert_eq!(app.view.events.len(), 1, "reload drops the cache");
    }

    #[test]
    fn reload_key_refreshes_an_open_detail_snapshot() {
        let mut app = test_app();
        let item = detail_test_item(&mut app);
        let events = app.store.events_for_item(item.id).expect("events");
        app.view.item_detail = Some(ItemDetailView {
            item: item.clone(),
            events,
            scroll: 11,
        });

        // A background task finishes while the overlay is open.
        app.store
            .move_item(app.board.id, &item.key, Status::Ready)
            .expect("move");

        app.handle_key(KeyCode::Char('r'), KeyModifiers::NONE);

        let detail = app.view.item_detail.as_ref().expect("detail stays open");
        assert_eq!(detail.item.status, Status::Ready);
        assert_eq!(detail.events.len(), 2, "move event is picked up");
        assert_eq!(detail.scroll, 11, "the scroll offset is preserved");
        assert!(!app.should_quit);
    }

    #[test]
    fn a_configured_reload_key_also_refreshes_the_detail() {
        let mut app = test_app();
        app.keymap = Keymap::from_config(&HashMap::from([("reload".to_string(), "z".to_string())]));
        let item = detail_test_item(&mut app);
        let events = app.store.events_for_item(item.id).expect("events");
        app.view.item_detail = Some(ItemDetailView {
            item: item.clone(),
            events,
            scroll: 0,
        });
        app.store
            .move_item(app.board.id, &item.key, Status::Ready)
            .expect("move");

        app.handle_key(KeyCode::Char('z'), KeyModifiers::NONE);

        let detail = app.view.item_detail.as_ref().expect("detail stays open");
        assert_eq!(detail.item.status, Status::Ready);
    }

    #[test]
    fn refreshing_a_detail_for_a_deleted_item_reports_an_error() {
        let mut app = test_app();
        let item = detail_test_item(&mut app);
        app.view.item_detail = Some(ItemDetailView {
            item,
            events: Vec::new(),
            scroll: 0,
        });
        // Point the snapshot at a key that is not in the store.
        if let Some(detail) = &mut app.view.item_detail {
            detail.item.key = "S-999".to_string();
        }

        app.handle_key(KeyCode::Char('r'), KeyModifiers::NONE);

        assert!(app.view.status_is_error);
        assert!(app.view.item_detail.is_some(), "the overlay stays open");
    }

    #[test]
    fn prompt_requires_a_linked_agent() {
        let mut app = test_app();
        app.view = blocked_view();

        app.handle_key(KeyCode::Char('p'), KeyModifiers::NONE);

        assert!(app.view.prompt_form.is_none());
        assert!(app.view.status_is_error);
    }

    #[test]
    fn prompt_opens_for_a_linked_item_and_esc_cancels() {
        let mut app = test_app();
        app.view = blocked_view();
        app.view.items[0].agent_name = Some("scrum-s-7".to_string());

        app.handle_key(KeyCode::Char('p'), KeyModifiers::NONE);
        let form = app.view.prompt_form.as_ref().expect("prompt form");
        assert_eq!(form.item_key, "S-7");
        assert!(form.text.is_empty());

        app.handle_key(KeyCode::Char('h'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('i'), KeyModifiers::NONE);
        assert_eq!(app.view.prompt_form.as_ref().unwrap().text, "hi");

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.prompt_form.is_none());
        assert!(!app.should_quit);
    }

    #[test]
    fn renaming_the_board_updates_the_header() {
        let mut app = test_app();

        app.handle_key(KeyCode::Char('R'), KeyModifiers::NONE);
        assert_eq!(
            app.view.rename_form.as_ref().map(|form| form.text.as_str()),
            Some("Demo")
        );

        if let Some(form) = &mut app.view.rename_form {
            form.text = "  我的新项目  ".to_string();
        }
        app.submit_rename();

        assert_eq!(app.view.board_name, "我的新项目");
        assert_eq!(app.board.name, "我的新项目");
        assert!(app.view.rename_form.is_none());
    }

    #[test]
    fn renaming_rejects_blank_names() {
        let mut app = test_app();
        app.view.rename_form = Some(RenameForm {
            text: "   ".to_string(),
        });

        app.submit_rename();

        assert_eq!(app.board.name, "Demo");
        assert!(app.view.rename_form.is_some());
    }

    #[test]
    fn blocking_moves_use_the_block_and_unblock_prompts() {
        assert_eq!(
            note_action_for_move(Status::InProgress, Status::Blocked),
            Some(NoteAction::Block)
        );
        assert_eq!(
            note_action_for_move(Status::Review, Status::Blocked),
            Some(NoteAction::Block)
        );
        assert_eq!(
            note_action_for_move(Status::Blocked, Status::InProgress),
            Some(NoteAction::Unblock)
        );
        assert_eq!(
            note_action_for_move(Status::InProgress, Status::Review),
            None
        );
    }

    #[test]
    fn unblock_rejects_items_that_are_not_blocked() {
        let mut app = test_app();
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("work"), None)
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::Ready)
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::InProgress)
            .unwrap();
        app.load_items().unwrap();
        app.select_item(&item.key);

        app.open_note_form(NoteAction::Unblock);

        // No prompt to fill in: the error shows up immediately.
        assert!(app.view.note_form.is_none());
        assert!(app.view.status_is_error);
        assert!(app.view.status.contains("only Blocked items"));
    }

    #[test]
    fn block_rejects_statuses_that_cannot_be_blocked() {
        let mut app = test_app();
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("work"), None)
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::Ready)
            .unwrap();
        app.load_items().unwrap();
        app.select_item(&item.key);

        app.open_note_form(NoteAction::Block);
        assert!(app.view.note_form.is_none());
        assert!(app.view.status_is_error);
        assert!(app.view.status.contains("can be blocked"));

        // In Progress is workable, so the prompt opens as before.
        app.store
            .move_item(app.board.id, &item.key, Status::InProgress)
            .unwrap();
        app.load_items().unwrap();
        app.select_item(&item.key);
        app.open_note_form(NoteAction::Block);
        assert!(app.view.note_form.is_some());
        assert!(!app.view.status_is_error);
    }

    #[test]
    fn unlink_without_a_link_reports_immediately() {
        let mut app = test_app();
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("work"), None)
            .unwrap();
        app.load_items().unwrap();
        app.select_item(&item.key);

        app.open_unlink();

        assert!(app.view.pending_unlink.is_none());
        assert!(app.view.status_is_error);
        assert!(app.view.status.contains("no link"));
    }

    #[test]
    fn details_count_includes_visible_notes_only() {
        let mut view = blocked_view();
        // 2 header + sprint + description + labels + blocked + 2 events + 1 note + version
        assert_eq!(view.details_line_count(), 10);
        assert_eq!(view.max_details_scroll(), 3);

        view.scroll_details(10);
        assert_eq!(view.details_scroll, 3);
        view.scroll_details(-10);
        assert_eq!(view.details_scroll, 0);
    }

    #[test]
    fn toggling_cancelled_expands_the_board_and_clamps_selection() {
        let mut view = blocked_view();
        assert_eq!(view.columns(), status_columns(&Status::BOARD));
        // The hidden column is safely out of range.
        assert!(view.items_in_column(6).is_empty());

        view.toggle_cancelled();
        assert_eq!(
            view.columns(),
            status_columns(&Status::BOARD_WITH_CANCELLED)
        );
        assert_eq!(view.columns()[6], BoardColumn::Status(Status::Cancelled));

        view.selected_col = 6;
        view.toggle_cancelled();
        assert_eq!(view.columns(), status_columns(&Status::BOARD));
        assert_eq!(view.selected_col, 5);
        assert_eq!(view.selected_row, 0);
        assert!(view.items_in_column(6).is_empty());
    }

    #[test]
    fn cancelled_items_appear_only_in_the_extra_column() {
        let mut view = blocked_view();
        view.items[0].status = Status::Cancelled;

        assert!(view.items_in_column(5).is_empty());
        assert!(view.items_in_column(6).is_empty());

        view.show_cancelled = true;
        let cancelled = view.items_in_column(6);
        assert_eq!(cancelled.len(), 1);
        assert_eq!(cancelled[0].key, "S-7");
    }

    #[test]
    fn changing_selection_resets_details_scroll() {
        let mut view = blocked_view();
        view.scroll_details(2);
        assert_eq!(view.details_scroll, 2);

        view.selected_col = 0;
        view.clamp_details_scroll();
        assert_eq!(view.details_scroll, 0);
        assert_eq!(view.details_key.as_deref(), None);
    }

    fn sample_new_item(title: &str) -> NewItem {
        NewItem {
            kind: ItemKind::Task,
            title: title.to_string(),
            description: None,
            acceptance: None,
            priority: 3,
            points: Some(3),
            labels: Vec::new(),
            external_ref: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            goal_item: false,
        }
    }

    fn load_all_items(app: &mut App) {
        app.view.items = app
            .store
            .list_items(
                app.board.id,
                ItemFilter {
                    status: None,
                    sprint: SprintFilter::All,
                    include_archived: false,
                },
            )
            .expect("items");
    }

    #[test]
    fn sprint_form_starts_a_sprint() {
        let mut app = test_app();
        assert!(app.store.current_sprint(app.board.id).unwrap().is_none());

        app.view.sprint_form = Some(SprintForm {
            days: "7".to_string(),
            goal: "ship it".to_string(),
            mode: SprintMode::StartNow,
            field: SprintField::Start,
        });
        app.submit_sprint_form();

        let sprint = app.store.current_sprint(app.board.id).unwrap().unwrap();
        assert_eq!(sprint.goal.as_deref(), Some("ship it"));
        assert_eq!(sprint.total_days(), Some(7));
        assert!(app.view.sprint_form.is_none());
        // The board follows the sprint that was just started.
        assert_eq!(app.view.sprint_view, SprintView::Sprint(sprint.id));
    }

    #[test]
    fn launch_view_follows_the_active_sprint() {
        let mut store = Store::open_in_memory().expect("in-memory store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        // No active sprint yet: show everything.
        assert_eq!(initial_sprint_view(&store, board.id), SprintView::All);

        let sprint = store.start_sprint(board.id, "s1", 7, None).unwrap();
        assert_eq!(
            initial_sprint_view(&store, board.id),
            SprintView::Sprint(sprint.id)
        );
    }

    #[test]
    fn sprint_form_rejects_out_of_range_days() {
        let mut app = test_app();
        app.view.sprint_form = Some(SprintForm {
            days: "0".to_string(),
            goal: String::new(),
            mode: SprintMode::StartNow,
            field: SprintField::Start,
        });
        app.submit_sprint_form();

        assert!(app.store.current_sprint(app.board.id).unwrap().is_none());
        assert!(app.view.sprint_form.is_some());
    }

    #[test]
    fn sprint_form_can_plan_without_starting() {
        let mut app = test_app();
        app.view.sprint_form = Some(SprintForm {
            days: "7".to_string(),
            goal: "later".to_string(),
            mode: SprintMode::PlanOnly,
            field: SprintField::Start,
        });
        app.submit_sprint_form();

        assert!(app.store.current_sprint(app.board.id).unwrap().is_none());
        let planned = app
            .store
            .next_planned_sprint(app.board.id)
            .unwrap()
            .expect("planned sprint");
        assert_eq!(planned.total_days(), Some(7));
        assert_eq!(planned.goal.as_deref(), Some("later"));
    }

    #[test]
    fn sprint_edit_form_updates_fields() {
        let mut app = test_app();
        let sprint = app
            .store
            .start_sprint(app.board.id, "base", 10, Some("old"))
            .unwrap();
        app.view.sprints = app.store.list_sprints(app.board.id).unwrap();
        app.view.sprint_view = SprintView::Sprint(sprint.id);

        app.open_sprint_edit_form();
        assert!(app.view.sprint_edit_form.is_some());

        app.view.sprint_edit_form = Some(SprintEditForm {
            sprint_id: sprint.id,
            name: "renamed".to_string(),
            days: "4".to_string(),
            goal: "new".to_string(),
            field: SprintEditField::Save,
        });
        app.submit_sprint_edit_form();

        let updated = app.store.sprint_by_id(sprint.id).unwrap().unwrap();
        assert_eq!(updated.name, "renamed");
        assert_eq!(updated.goal.as_deref(), Some("new"));
        assert_eq!(updated.total_days(), Some(4));
        assert!(app.view.sprint_edit_form.is_none());
    }

    #[test]
    fn planned_sprints_are_editable_and_closed_sprints_are_read_only() {
        let mut app = test_app();
        let old = app
            .store
            .start_sprint(app.board.id, "old", 5, None)
            .unwrap();
        app.store.close_sprint(app.board.id).unwrap();
        let planned = app
            .store
            .schedule_sprint(app.board.id, "next", 5, None)
            .unwrap();
        app.view.sprints = app.store.list_sprints(app.board.id).unwrap();

        app.view.sprint_view = SprintView::Sprint(planned.id);
        assert!(!app.view.read_only());
        app.view.sprint_view = SprintView::Sprint(old.id);
        assert!(app.view.read_only());
        app.view.sprint_view = SprintView::All;
        assert!(!app.view.read_only());
    }

    #[test]
    fn bracket_keys_reorder_within_a_priority_group() {
        let mut app = test_app();
        for title in ["first", "second", "third"] {
            app.store
                .create_item(app.board.id, &sample_new_item(title), None)
                .expect("item");
        }
        for key in ["S-1", "S-2", "S-3"] {
            app.store
                .move_item(app.board.id, key, Status::Ready)
                .expect("ready");
        }
        let filter = ItemFilter {
            status: Some(Status::Ready),
            sprint: SprintFilter::All,
            include_archived: false,
        };
        app.view.items = app.store.list_items(app.board.id, filter).expect("items");
        app.view.sprint_view = SprintView::All;
        app.view.selected_col = 1; // Ready
        app.view.selected_row = 0;

        app.handle_key(KeyCode::Char(']'), KeyModifiers::NONE);

        let keys: Vec<String> = app
            .store
            .list_items(app.board.id, filter)
            .expect("items")
            .into_iter()
            .map(|item| item.key)
            .collect();
        assert_eq!(keys, vec!["S-2", "S-1", "S-3"]);
    }

    #[test]
    fn space_marks_items_and_batch_moves_them() {
        let mut app = test_app();
        for title in ["first", "second"] {
            app.store
                .create_item(app.board.id, &sample_new_item(title), None)
                .expect("item");
        }
        for key in ["S-1", "S-2"] {
            app.store
                .move_item(app.board.id, key, Status::Ready)
                .expect("ready");
        }
        let filter = ItemFilter {
            status: Some(Status::Ready),
            sprint: SprintFilter::All,
            include_archived: false,
        };
        app.view.items = app.store.list_items(app.board.id, filter).expect("items");
        app.view.sprint_view = SprintView::All;
        app.view.selected_col = 1;
        app.view.selected_row = 0;

        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert!(app.view.marked.contains("S-1"));
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert_eq!(app.view.marked.len(), 2);

        app.open_batch_move_picker();
        let picker = app.view.batch_move.as_ref().expect("batch picker");
        let index = picker
            .options
            .iter()
            .position(|status| *status == Status::InProgress)
            .expect("in progress option");
        app.view.batch_move.as_mut().expect("picker").selected = index;

        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);

        let statuses: Vec<Status> = app
            .store
            .list_items(app.board.id, filter)
            .expect("items")
            .into_iter()
            .map(|item| item.status)
            .collect();
        assert!(statuses.iter().all(|status| *status == Status::InProgress));
        assert!(app.view.marked.is_empty());
    }

    #[test]
    fn esc_clears_marks_before_quitting() {
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("marked"), None)
            .expect("item");
        app.view = blocked_view();
        app.view.items[0].key = "S-1".to_string();

        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert_eq!(app.view.marked.len(), 1);
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.marked.is_empty());
        assert!(!app.should_quit);
    }

    #[test]
    fn uppercase_a_archives_marked_items() {
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("archive me"), None)
            .expect("item");
        app.view.items = app
            .store
            .list_items(
                app.board.id,
                ItemFilter {
                    status: None,
                    sprint: SprintFilter::All,
                    include_archived: false,
                },
            )
            .expect("items");
        app.view.sprint_view = SprintView::All;
        app.view.selected_col = 0;

        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert_eq!(app.view.marked.len(), 1);
        app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);

        let item = app
            .store
            .get_item(app.board.id, "S-1")
            .expect("get")
            .expect("item");
        assert!(item.archived_at.is_some());
        assert!(app.view.marked.is_empty());
    }

    #[test]
    fn archiving_active_items_asks_for_confirmation() {
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("active"), None)
            .expect("item");
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            app.store
                .move_item(app.board.id, "S-1", status)
                .expect("move");
        }
        load_all_items(&mut app);
        app.view.selected_col = 4; // Review
        app.view.selected_row = 0;

        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);

        let pending = app.view.pending_archive.clone().expect("confirmation");
        assert_eq!(pending.keys, vec!["S-1".to_string()]);
        assert_eq!(pending.active, vec![("S-1".to_string(), Status::Review)]);
        let item = app.store.get_item(app.board.id, "S-1").unwrap().unwrap();
        assert!(item.archived_at.is_none());

        // Cancelling keeps the marks so the user can pick another action.
        app.handle_key(KeyCode::Char('n'), KeyModifiers::NONE);
        assert!(app.view.pending_archive.is_none());
        assert!(app.view.marked.contains("S-1"));
        assert!(
            app.store
                .get_item(app.board.id, "S-1")
                .unwrap()
                .unwrap()
                .archived_at
                .is_none()
        );

        // Confirming archives the batch.
        app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);
        assert!(app.view.pending_archive.is_some());
        app.handle_key(KeyCode::Char('y'), KeyModifiers::NONE);
        assert!(app.view.pending_archive.is_none());
        assert!(
            app.store
                .get_item(app.board.id, "S-1")
                .unwrap()
                .unwrap()
                .archived_at
                .is_some()
        );
    }

    #[test]
    fn archived_column_lists_soft_archived_items() {
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("stash me"), None)
            .expect("item");
        app.store
            .archive_item(app.board.id, "S-1")
            .expect("archive");
        app.view.sprint_view = SprintView::All;
        app.view.toggle_archived();
        app.view.items = app
            .store
            .list_items(
                app.board.id,
                ItemFilter {
                    status: None,
                    sprint: SprintFilter::All,
                    include_archived: true,
                },
            )
            .expect("items");

        let columns = app.view.columns();
        assert_eq!(columns.last(), Some(&BoardColumn::Archived));
        let archived = app.view.items_in_column(columns.len() - 1);
        assert_eq!(archived.len(), 1);
        assert_eq!(archived[0].key, "S-1");
        // The archived item leaves its workflow column.
        assert!(
            app.view
                .items_in_column(0)
                .iter()
                .all(|item| item.key != "S-1")
        );
    }

    #[test]
    fn uppercase_a_restores_marked_archived_items() {
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("restore me"), None)
            .expect("item");
        app.store
            .archive_item(app.board.id, "S-1")
            .expect("archive");
        app.view.sprint_view = SprintView::All;
        app.view.toggle_archived();
        app.view.items = app
            .store
            .list_items(
                app.board.id,
                ItemFilter {
                    status: None,
                    sprint: SprintFilter::All,
                    include_archived: true,
                },
            )
            .expect("items");
        app.view.selected_col = app.view.columns().len() - 1;
        app.view.selected_row = 0;

        // Frozen cards refuse workflow actions until restored.
        app.handle_key(KeyCode::Char('d'), KeyModifiers::NONE);
        assert!(app.view.status_is_error);

        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);

        let item = app
            .store
            .get_item(app.board.id, "S-1")
            .expect("get")
            .expect("item");
        assert!(item.archived_at.is_none());
        assert!(app.view.marked.is_empty());
    }

    #[test]
    fn db_changes_from_another_connection_are_detected() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        let (start_tx, start_rx) = mpsc::channel();
        let (planner_tx, planner_rx) = mpsc::channel();
        let mut app = App {
            view: BoardView::default(),
            store,
            board: board.clone(),
            keymap: Keymap::default(),
            config: Config::default(),
            config_path: None,
            should_quit: false,
            reload_requested: false,
            edit_requested: None,
            long_text_request: None,
            pending_select: None,
            last_move: None,
            starting: HashMap::new(),
            start_tx,
            start_rx,
            planner_tx,
            planner_rx,
            pending_status: None,
            detail_stamp: None,
            last_refresh: Instant::now(),
            db_mtime: None,
        };
        app.db_mtime = app.db_stamp();

        let mut other = Store::open(&path).expect("second store");
        other
            .create_item(board.id, &sample_new_item("external write"), None)
            .expect("item");

        assert!(app.db_changed(), "a write from another connection is seen");
        assert!(!app.db_changed(), "the stamp is updated after detection");
    }

    #[test]
    fn burndown_opens_for_the_active_sprint() {
        let mut app = test_app();
        let sprint = app
            .store
            .start_sprint(app.board.id, "demo", 7, None)
            .expect("sprint");
        app.store.snapshot_sprint(app.board.id).expect("snapshot");

        app.open_burndown();
        let burndown = app.view.burndown.as_ref().expect("burndown");
        assert_eq!(burndown.sprint.id, sprint.id);
        assert_eq!(burndown.snapshots.len(), 1);

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.burndown.is_none());
        assert!(!app.should_quit);
    }

    #[test]
    fn cfd_opens_for_the_active_sprint() {
        let mut app = test_app();
        let sprint = app
            .store
            .start_sprint(app.board.id, "demo", 7, None)
            .expect("sprint");

        app.open_cfd();
        let cfd = app.view.cfd.as_ref().expect("cfd");
        assert_eq!(cfd.sprint.id, sprint.id);
        assert_eq!(cfd.points.len(), 1);

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.cfd.is_none());
        assert!(!app.should_quit);
    }

    #[test]
    fn swimlane_opens_cycles_and_closes() {
        let mut app = test_app();
        app.open_swimlane();
        let swimlane = app.view.swimlane.as_ref().expect("swimlane");
        assert_eq!(swimlane.group_by, SwimlaneGroup::Kind);

        app.handle_key(KeyCode::Char('g'), KeyModifiers::NONE);
        assert_eq!(
            app.view.swimlane.as_ref().expect("swimlane").group_by,
            SwimlaneGroup::Label
        );
        app.handle_key(KeyCode::Char('g'), KeyModifiers::NONE);
        assert_eq!(
            app.view.swimlane.as_ref().expect("swimlane").group_by,
            SwimlaneGroup::Agent
        );

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.swimlane.is_none());
        assert!(!app.should_quit);
    }

    #[test]
    fn custom_keybindings_replace_defaults() {
        let mut app = test_app();
        let mut keys = std::collections::HashMap::new();
        keys.insert("new_item".to_string(), "N".to_string());
        app.keymap = Keymap::from_config(&keys);

        app.handle_key(KeyCode::Char('N'), KeyModifiers::NONE);
        assert!(app.view.new_item.is_some(), "the override opens the form");

        app.view.new_item = None;
        app.handle_key(KeyCode::Char('n'), KeyModifiers::NONE);
        assert!(
            app.view.new_item.is_none(),
            "the old default no longer opens the form"
        );
    }

    #[test]
    fn conflicting_keybindings_keep_the_default() {
        let mut keys = std::collections::HashMap::new();
        keys.insert("new_item".to_string(), "e".to_string());
        let keymap = Keymap::from_config(&keys);
        assert_eq!(keymap.action_for('e'), Some(KeyAction::Edit));
        assert_eq!(keymap.action_for('n'), Some(KeyAction::NewItem));
    }

    #[test]
    fn sprint_review_overlay_records_feedback_as_backlog_items() {
        let mut app = test_app();
        app.store
            .start_sprint(app.board.id, "s1", 7, Some("ship"))
            .expect("sprint");
        app.handle_key(KeyCode::Char('I'), KeyModifiers::NONE);
        assert!(app.view.sprint_review.is_some(), "overlay opens on I");

        app.handle_key(KeyCode::Char('a'), KeyModifiers::NONE);
        for character in "dark mode".chars() {
            app.handle_key(KeyCode::Char(character), KeyModifiers::NONE);
        }
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);

        let review = app.view.sprint_review.as_ref().expect("still open");
        assert_eq!(review.review.feedback.len(), 1);
        assert_eq!(review.review.feedback[0].title, "dark mode");
        let item = app
            .store
            .get_item(app.board.id, &review.review.feedback[0].key)
            .expect("get")
            .expect("item");
        assert_eq!(item.external_ref.as_deref(), Some("review:s1"));
        assert_eq!(item.sprint_id, None);

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.sprint_review.is_none());
    }

    #[test]
    fn close_dialog_cycles_and_records_the_goal_outcome() {
        let mut app = test_app();
        let sprint = app
            .store
            .start_sprint(app.board.id, "s1", 7, Some("ship"))
            .expect("sprint");
        let mut new = sample_new_item("goal work");
        new.goal_item = true;
        app.store
            .create_item(app.board.id, &new, Some(sprint.id))
            .expect("item");
        app.request_close_sprint();
        let preview = app.view.pending_close_sprint.clone().expect("preview");
        assert_eq!(preview.goal_progress.total, 1);
        assert_eq!(preview.goal_met, Some(GoalOutcome::No));
        app.handle_key(KeyCode::Char('g'), KeyModifiers::NONE);
        assert_eq!(
            app.view.pending_close_sprint.as_ref().unwrap().goal_met,
            None
        );
        app.handle_key(KeyCode::Char('g'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('g'), KeyModifiers::NONE);
        assert_eq!(
            app.view.pending_close_sprint.as_ref().unwrap().goal_met,
            Some(GoalOutcome::Partial)
        );
        app.handle_key(KeyCode::Char('y'), KeyModifiers::NONE);
        let closed = app.store.sprint_by_id(sprint.id).unwrap().unwrap();
        assert_eq!(closed.goal_met, Some(GoalOutcome::Partial));
        assert_eq!(closed.goal_progress.unwrap().total, 1);
    }

    #[test]
    fn ctrl_z_undoes_the_last_single_move() {
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("undo me"), None)
            .expect("item");
        app.view.items = app
            .store
            .list_items(
                app.board.id,
                ItemFilter {
                    status: None,
                    sprint: SprintFilter::All,
                    include_archived: false,
                },
            )
            .expect("items");
        app.view.sprint_view = SprintView::All;
        app.view.selected_col = 0;
        app.view.selected_row = 0;

        app.open_move_picker();
        let picker = app.view.move_picker.as_ref().expect("picker");
        let index = picker
            .options
            .iter()
            .position(|status| *status == Status::Ready)
            .expect("ready option");
        app.view.move_picker.as_mut().expect("picker").selected = index;
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);

        assert_eq!(
            app.store
                .get_item(app.board.id, "S-1")
                .expect("get")
                .expect("item")
                .status,
            Status::Ready
        );
        assert!(app.last_move.is_some());

        app.handle_key(KeyCode::Char('z'), KeyModifiers::CONTROL);

        assert_eq!(
            app.store
                .get_item(app.board.id, "S-1")
                .expect("get")
                .expect("item")
                .status,
            Status::Backlog
        );
        assert!(app.last_move.is_none());
    }

    #[test]
    fn planning_toggles_item_between_sprint_and_backlog() {
        let mut app = test_app();
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("plan me"), None)
            .unwrap();
        load_all_items(&mut app);
        app.view.selected_col = 0; // Backlog column
        app.view.selected_row = 0;

        app.plan_selected_item();
        let planned = app
            .store
            .get_item(app.board.id, &item.key)
            .unwrap()
            .unwrap();
        assert_eq!(planned.sprint_id, Some(sprint.id));

        load_all_items(&mut app);
        app.view.selected_col = 0;
        app.view.selected_row = 0;
        app.plan_selected_item();
        let unplanned = app
            .store
            .get_item(app.board.id, &item.key)
            .unwrap()
            .unwrap();
        assert_eq!(unplanned.sprint_id, None);
    }

    #[test]
    fn closing_sprint_returns_unfinished_items_to_backlog() {
        let mut app = test_app();
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        let item = app
            .store
            .create_item(
                app.board.id,
                &sample_new_item("unfinished"),
                Some(sprint.id),
            )
            .unwrap();
        load_all_items(&mut app);

        app.request_close_sprint();
        let preview = app.view.pending_close_sprint.clone().expect("preview");
        assert_eq!(preview.done_count, 0);
        assert_eq!(preview.done_points, 0);
        assert_eq!(preview.carryover_count, 1);

        app.confirm_close_sprint();
        let carried = app
            .store
            .get_item(app.board.id, &item.key)
            .unwrap()
            .unwrap();
        assert_eq!(carried.sprint_id, None);
        assert_eq!(carried.status, Status::Backlog);
        assert!(app.store.current_sprint(app.board.id).unwrap().is_none());
        assert!(app.view.pending_close_sprint.is_none());
    }

    #[test]
    fn closing_sprint_reports_archived_items_without_reopening_them() {
        let mut app = test_app();
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("archived"), Some(sprint.id))
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::Ready)
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::InProgress)
            .unwrap();
        app.store.archive_item(app.board.id, &item.key).unwrap();
        load_all_items(&mut app);

        app.request_close_sprint();
        let preview = app.view.pending_close_sprint.clone().expect("preview");
        assert_eq!(preview.carryover_count, 0);
        assert_eq!(preview.archived_count, 1);

        app.confirm_close_sprint();
        let archived = app
            .store
            .get_item(app.board.id, &item.key)
            .unwrap()
            .unwrap();
        assert!(archived.archived_at.is_some());
        assert_eq!(archived.status, Status::InProgress);
        assert_eq!(archived.sprint_id, Some(sprint.id));
    }

    #[test]
    fn sprint_view_includes_archived_items_when_the_column_is_shown() {
        let mut app = test_app();
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("archived"), Some(sprint.id))
            .unwrap();
        app.store.archive_item(app.board.id, &item.key).unwrap();

        app.view.sprint_view = SprintView::Sprint(sprint.id);
        app.view.toggle_archived();
        app.load_items().unwrap();

        assert_eq!(app.view.items.len(), 1);
        let columns = app.view.columns();
        assert_eq!(columns.last(), Some(&BoardColumn::Archived));
        let archived = app.view.items_in_column(columns.len() - 1);
        assert_eq!(archived.len(), 1);
        assert_eq!(archived[0].key, item.key);
    }

    #[test]
    fn restoring_an_item_from_a_closed_sprint_warns() {
        let mut app = test_app();
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("archived"), Some(sprint.id))
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::Ready)
            .unwrap();
        app.store.archive_item(app.board.id, &item.key).unwrap();
        app.store.close_sprint(app.board.id).unwrap();

        app.view.toggle_archived();
        app.view.items = app
            .store
            .list_items(
                app.board.id,
                ItemFilter {
                    status: None,
                    sprint: SprintFilter::All,
                    include_archived: true,
                },
            )
            .unwrap();
        app.view.selected_col = app.view.columns().len() - 1;
        app.view.selected_row = 0;

        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);

        assert!(app.view.status.contains("returned to the backlog"));
        let restored = app
            .store
            .get_item(app.board.id, &item.key)
            .unwrap()
            .unwrap();
        assert!(restored.archived_at.is_none());
        assert_eq!(restored.status, Status::Backlog);
        assert_eq!(restored.sprint_id, None);
    }

    #[test]
    fn sprint_view_filters_items_to_the_selected_sprint() {
        let mut app = test_app();
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        let in_sprint = app
            .store
            .create_item(app.board.id, &sample_new_item("in sprint"), Some(sprint.id))
            .unwrap();
        app.store
            .create_item(app.board.id, &sample_new_item("backlog"), None)
            .unwrap();

        app.view.sprint_view = SprintView::Sprint(sprint.id);
        app.load_items().unwrap();
        assert_eq!(app.view.items.len(), 1);
        assert_eq!(app.view.items[0].key, in_sprint.key);

        app.view.sprint_view = SprintView::All;
        app.load_items().unwrap();
        assert_eq!(app.view.items.len(), 2);
    }

    fn outcome(key: &str) -> StartOutcome {
        StartOutcome {
            key: key.to_string(),
            workspace_id: Some("w9".to_string()),
            tab_id: Some("w9:t2".to_string()),
            pane_id: Some("w9:p1".to_string()),
            agent_name: "scrum-s-1".to_string(),
            workspace_label: "demo · scrum".to_string(),
            tab_label: "[S-1] task".to_string(),
            workspace_mode: "shared".to_string(),
            branch: None,
            worktree_path: None,
            prompt: "do the work".to_string(),
            agent_args: Vec::new(),
            dry_run: false,
            prompt_error: None,
            warning: None,
        }
    }

    #[test]
    fn polls_a_finished_background_start() {
        let mut app = test_app();
        app.starting.insert("S-1".to_string(), SpawnKind::Start);
        app.start_tx
            .send(StartResult {
                key: "S-1".to_string(),
                kind: SpawnKind::Start,
                outcome: Ok(Some(outcome("S-1"))),
                warnings: Vec::new(),
            })
            .unwrap();

        app.poll_start_results();

        assert!(app.starting.is_empty());
        assert_eq!(app.pending_select.as_deref(), Some("S-1"));
        assert!(app.reload_requested);
        assert_eq!(
            app.pending_status.as_deref(),
            Some("started S-1 as scrum-s-1")
        );
    }

    #[test]
    fn polls_a_finished_background_review() {
        let mut app = test_app();
        app.starting.insert("S-1".to_string(), SpawnKind::Start);
        app.start_tx
            .send(StartResult {
                key: "S-1".to_string(),
                kind: SpawnKind::Review,
                outcome: Ok(Some(outcome("S-1"))),
                warnings: Vec::new(),
            })
            .unwrap();

        app.poll_start_results();

        assert_eq!(
            app.pending_status.as_deref(),
            Some("review started for S-1 as scrum-s-1")
        );
    }

    #[test]
    fn polls_a_finalize_that_completed_without_an_agent() {
        let mut app = test_app();
        app.starting.insert("S-1".to_string(), SpawnKind::Start);
        app.start_tx
            .send(StartResult {
                key: "S-1".to_string(),
                kind: SpawnKind::Finalize,
                outcome: Ok(None),
                warnings: Vec::new(),
            })
            .unwrap();

        app.poll_start_results();

        assert!(app.starting.is_empty());
        assert!(app.reload_requested);
        assert_eq!(app.pending_select.as_deref(), Some("S-1"));
        assert_eq!(app.pending_status.as_deref(), Some("S-1 accepted as Done"));
    }

    #[test]
    fn polls_a_failed_background_start() {
        let mut app = test_app();
        app.starting.insert("S-1".to_string(), SpawnKind::Start);
        app.start_tx
            .send(StartResult {
                key: "S-1".to_string(),
                kind: SpawnKind::Start,
                outcome: Err("herdr timed out".to_string()),
                warnings: Vec::new(),
            })
            .unwrap();

        app.poll_start_results();

        assert!(app.starting.is_empty());
        assert_eq!(app.view.status, "start: herdr timed out");
        assert!(!app.reload_requested);
    }

    #[test]
    fn history_selection_switches_the_board_view() {
        let mut app = test_app();
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("in sprint"), Some(sprint.id))
            .unwrap();

        app.open_sprint_history();
        assert_eq!(
            app.view.sprint_history.as_ref().map(|h| h.selected),
            Some(0)
        );

        app.view.sprint_history.as_mut().unwrap().selected = 1;
        app.apply_sprint_history_selection();

        assert_eq!(app.view.sprint_view, SprintView::Sprint(sprint.id));
        assert_eq!(app.view.items.len(), 1);
        assert_eq!(app.view.items[0].key, item.key);
        assert!(app.view.sprint_history.is_none());
    }

    #[test]
    fn closed_sprint_view_is_read_only() {
        let mut app = test_app();
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        app.store.close_sprint(app.board.id).unwrap();
        app.view.sprint = None; // what reload leaves after the sprint closes
        app.view.sprint_view = SprintView::Sprint(sprint.id);

        assert!(app.view.read_only());
        app.request_done();
        assert!(app.view.status.contains("read-only"));
    }

    #[test]
    fn undo_is_blocked_while_browsing_a_closed_sprint() {
        let mut app = test_app();
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("moved"), None)
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::Ready)
            .unwrap();
        app.last_move = Some(UndoMove {
            key: item.key.clone(),
            from: Status::Backlog,
            to: Status::Ready,
        });
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        app.store.close_sprint(app.board.id).unwrap();
        app.view.sprint = None;
        app.view.sprint_view = SprintView::Sprint(sprint.id);

        app.handle_key(KeyCode::Char('z'), KeyModifiers::CONTROL);

        assert!(app.view.status.contains("read-only"));
        let item = app
            .store
            .get_item(app.board.id, &item.key)
            .unwrap()
            .unwrap();
        assert_eq!(item.status, Status::Ready);
    }

    #[test]
    fn g_opens_the_planner_with_a_greeting() {
        let mut app = test_app();

        app.handle_key(KeyCode::Char('G'), KeyModifiers::NONE);

        assert!(app.view.planner_open);
        assert_eq!(app.view.planner.messages.len(), 1);
        assert_eq!(app.view.planner.messages[0].role, ChatRole::Assistant);
        assert!(!app.view.planner.session.is_empty());
    }

    #[test]
    fn planner_sessions_are_lowercase_uuid_v4() {
        let first = new_planner_session();
        let second = new_planner_session();

        assert_ne!(first, second);
        assert_eq!(first.len(), 36);
        assert_eq!(first.matches('-').count(), 4);
        assert_eq!(&first[14..15], "4");
        assert!(matches!(&first[19..20], "8" | "9" | "a" | "b"));
        assert!(first.chars().all(|ch| ch.is_ascii_hexdigit() || ch == '-'));
        assert!(!first.chars().any(|ch| ch.is_ascii_uppercase()));
    }

    #[test]
    fn clearing_the_conversation_starts_a_new_session() {
        let mut app = test_app();
        app.view.planner_open = true;
        app.view.planner.input = "draft".to_string();
        app.view.planner.note(ChatRole::User, "hello");
        let old_session = app.view.planner.session.clone();

        app.handle_key(KeyCode::Char('l'), KeyModifiers::CONTROL);

        assert_ne!(app.view.planner.session, old_session);
        assert!(app.view.planner.input.is_empty());
        assert_eq!(app.view.planner.messages[0].role, ChatRole::Assistant);
        assert!(
            app.view
                .planner
                .messages
                .iter()
                .any(|message| message.text.contains("cleared"))
        );
    }

    #[test]
    fn chat_replies_are_appended_and_clear_busy() {
        let mut app = test_app();
        app.view.planner_open = true;
        app.view.planner.busy = true;
        let session = app.view.planner.session.clone();
        app.planner_tx
            .send(PlannerResult {
                session,
                turn: PlannerTurn::Chat,
                result: Ok("What is the goal?".to_string()),
                requirements_expected: false,
            })
            .unwrap();

        app.poll_planner_results();

        assert!(!app.view.planner.busy);
        assert_eq!(
            app.view
                .planner
                .messages
                .last()
                .map(|message| message.text.as_str()),
            Some("What is the goal?")
        );
    }

    #[test]
    fn replies_from_a_cleared_session_are_ignored() {
        let mut app = test_app();
        app.view.planner_open = true;
        app.view.planner.busy = true;
        let old_session = app.view.planner.session.clone();
        app.clear_planner();
        app.planner_tx
            .send(PlannerResult {
                session: old_session,
                turn: PlannerTurn::Chat,
                result: Ok("stale reply".to_string()),
                requirements_expected: false,
            })
            .unwrap();

        app.poll_planner_results();

        assert!(
            app.view
                .planner
                .messages
                .iter()
                .all(|message| message.text != "stale reply")
        );
    }

    #[test]
    fn plan_replies_open_a_preview() {
        let mut app = test_app();
        app.view.planner_open = true;
        app.view.planner.busy = true;
        let session = app.view.planner.session.clone();
        app.planner_tx
            .send(PlannerResult {
                session,
                turn: PlannerTurn::Plan,
                result: Ok(
                    r#"{"goal":"ship it","days":7,"items":[{"title":"Do it"}]}"#.to_string(),
                ),
                requirements_expected: false,
            })
            .unwrap();

        app.poll_planner_results();

        let preview = app.view.planner_preview.as_ref().expect("preview");
        assert_eq!(preview.plan.goal.as_deref(), Some("ship it"));
        assert_eq!(preview.plan.days, 7);
        assert_eq!(preview.plan.items.len(), 1);
    }

    #[test]
    fn a_missing_requirements_document_is_surfaced() {
        let mut app = test_app();
        app.view.planner_open = true;
        app.view.planner.busy = true;
        let session = app.view.planner.session.clone();
        app.planner_tx
            .send(PlannerResult {
                session,
                turn: PlannerTurn::Plan,
                result: Ok(
                    r#"{"goal":"ship it","days":7,"items":[{"title":"Do it"}]}"#.to_string(),
                ),
                requirements_expected: true,
            })
            .unwrap();

        app.poll_planner_results();

        assert!(app.view.planner_preview.is_some());
        assert!(app.view.planner.messages.iter().any(|message| {
            message
                .text
                .contains("did not include a requirements document")
        }));
    }

    #[test]
    fn accepting_a_plan_starts_a_sprint_and_creates_items() {
        let mut app = test_app();
        let plan = crate::service::parse_plan(
            r#"{"goal":"ship it","days":7,"items":[{"title":"Do it","kind":"bug","priority":1,"points":2}]}"#,
            14,
        )
        .expect("plan");
        app.view.planner_open = true;
        app.view.planner_preview = Some(PlannerPreview { plan, scroll: 0 });

        app.accept_planner_plan();

        let sprint = app.store.current_sprint(app.board.id).unwrap().unwrap();
        assert_eq!(sprint.goal.as_deref(), Some("ship it"));
        let items = app
            .store
            .list_items_for_sprint(app.board.id, sprint.id, false)
            .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Do it");
        assert_eq!(items[0].kind, ItemKind::Bug);
        assert_eq!(items[0].status, Status::Backlog);
        assert!(!app.view.planner_open);
        assert!(app.view.planner_preview.is_none());
        assert_eq!(app.pending_select.as_deref(), Some(items[0].key.as_str()));
        assert!(app.reload_requested);
    }

    #[test]
    fn accepting_a_plan_writes_the_requirements_document() {
        let repo = tempfile::tempdir().unwrap();
        let mut app = test_app();
        app.board.repo_root = Some(repo.path().display().to_string());
        let plan = crate::service::parse_plan(
            r##"{"goal":"ship it","days":7,"requirements":"# Spec\n\nBody","items":[{"title":"Do it"}]}"##,
            14,
        )
        .expect("plan");
        app.view.planner_open = true;
        app.view.planner_preview = Some(PlannerPreview { plan, scroll: 0 });

        app.accept_planner_plan();

        let name = format!("sprint-{}.md", ZonedDateTime::now().strftime("%Y-%m-%d"));
        let doc = repo.path().join("docs/requirements").join(name);
        assert_eq!(std::fs::read_to_string(doc).unwrap(), "# Spec\n\nBody\n");
        assert!(app.view.status.contains("requirements: docs/requirements/"));
        assert!(app.store.current_sprint(app.board.id).unwrap().is_some());
    }

    #[test]
    fn a_plan_without_a_document_does_not_touch_docs() {
        let repo = tempfile::tempdir().unwrap();
        let mut app = test_app();
        app.board.repo_root = Some(repo.path().display().to_string());
        let plan = crate::service::parse_plan(
            r#"{"goal":"ship it","days":7,"items":[{"title":"Do it"}]}"#,
            14,
        )
        .expect("plan");
        app.view.planner_open = true;
        app.view.planner_preview = Some(PlannerPreview { plan, scroll: 0 });

        app.accept_planner_plan();

        assert!(!repo.path().join("docs").exists());
        assert!(app.store.current_sprint(app.board.id).unwrap().is_some());
    }

    #[test]
    fn generating_before_describing_requirements_is_rejected() {
        let mut app = test_app();

        app.generate_planner_plan();

        assert!(!app.view.planner.busy);
        assert_eq!(
            app.view.planner.messages.last().map(|message| message.role),
            Some(ChatRole::Error)
        );
    }

    #[test]
    fn generating_while_a_sprint_is_active_is_rejected() {
        let mut app = test_app();
        app.store
            .start_sprint(app.board.id, "current", 7, None)
            .unwrap();
        app.view.planner.note(ChatRole::User, "plan the next one");

        app.generate_planner_plan();

        assert!(!app.view.planner.busy);
        assert!(
            app.view
                .planner
                .messages
                .last()
                .is_some_and(|message| message.text.contains("is active"))
        );
    }

    #[test]
    fn start_form_picks_the_agent_from_a_dropdown() {
        let mut app = test_app();
        app.view.start_form = Some(StartForm {
            item_key: "S-1".to_string(),
            agent_kind: "claude".to_string(),
            dry_run: false,
            field: StartField::Agent,
            mode: StartMode::Start,
        });

        // Enter on the Agent field opens the picker at the current kind.
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        let dropdown = app.view.dropdown.as_ref().expect("dropdown open");
        assert_eq!(dropdown.target, DropdownTarget::AgentKind);
        assert_eq!(dropdown.options[dropdown.selected], "claude");

        // Move to codex and confirm.
        let codex = dropdown
            .options
            .iter()
            .position(|option| option == "codex")
            .expect("codex option");
        app.view.dropdown.as_mut().unwrap().selected = codex;
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);

        assert!(app.view.dropdown.is_none());
        assert_eq!(
            app.view.start_form.as_ref().expect("form").agent_kind,
            "codex"
        );
    }

    #[test]
    fn t_opens_a_standup_covering_review_work_and_blockers() {
        let mut app = test_app();
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();

        let reviewed = app
            .store
            .create_item(
                app.board.id,
                &sample_new_item("reviewed yesterday"),
                Some(sprint.id),
            )
            .unwrap();
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            app.store
                .move_item(app.board.id, &reviewed.key, status)
                .unwrap();
        }

        let working = app
            .store
            .create_item(
                app.board.id,
                &sample_new_item("working now"),
                Some(sprint.id),
            )
            .unwrap();
        app.store
            .move_item(app.board.id, &working.key, Status::Ready)
            .unwrap();
        app.store
            .move_item(app.board.id, &working.key, Status::InProgress)
            .unwrap();

        let blocked = app
            .store
            .create_item(app.board.id, &sample_new_item("stuck"), Some(sprint.id))
            .unwrap();
        app.store
            .move_item(app.board.id, &blocked.key, Status::Ready)
            .unwrap();
        app.store
            .move_item(app.board.id, &blocked.key, Status::InProgress)
            .unwrap();
        app.store
            .block_item(app.board.id, &blocked.key, Some("need API key"))
            .unwrap();

        app.handle_key(KeyCode::Char('t'), KeyModifiers::NONE);

        let standup = app.view.standup.as_ref().expect("standup open");
        assert_eq!(standup.report.yesterday[0].key, reviewed.key);
        assert_eq!(standup.report.today[0].key, working.key);
        assert_eq!(standup.report.blockers[0].key, blocked.key);
        // The impediment log adds how long the block has stood and why.
        assert_eq!(
            standup.report.blockers[0].note.as_deref(),
            Some("blocked by human for 0h: need API key")
        );
        assert!(!app.view.status_is_error);
    }

    #[test]
    fn standup_scrolls_and_closes() {
        let mut app = test_app();
        app.handle_key(KeyCode::Char('t'), KeyModifiers::NONE);
        assert!(app.view.standup.is_some());

        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('j'), KeyModifiers::NONE);
        app.handle_key(KeyCode::PageDown, KeyModifiers::NONE);
        assert_eq!(app.view.standup.as_ref().map(|s| s.scroll), Some(9));

        app.handle_key(KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(app.view.standup.as_ref().map(|s| s.scroll), Some(6));

        app.handle_key(KeyCode::Home, KeyModifiers::NONE);
        assert_eq!(app.view.standup.as_ref().map(|s| s.scroll), Some(0));

        // Scrolling up cannot go negative.
        app.handle_key(KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(app.view.standup.as_ref().map(|s| s.scroll), Some(0));

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.standup.is_none());
        assert_eq!(app.view.status, "standup closed");
    }

    #[test]
    fn standup_refresh_rebuilds_the_snapshot() {
        let mut app = test_app();
        app.handle_key(KeyCode::Char('t'), KeyModifiers::NONE);
        assert!(app.view.standup.as_ref().unwrap().report.today.is_empty());

        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("new work"), None)
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::Ready)
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::InProgress)
            .unwrap();

        app.handle_key(KeyCode::Char('r'), KeyModifiers::NONE);

        let standup = app.view.standup.as_ref().expect("standup open");
        assert_eq!(standup.report.today[0].key, item.key);
        assert_eq!(standup.message.as_deref(), Some("standup refreshed"));
    }

    #[test]
    fn standup_writes_markdown_to_the_repository() {
        let repo = tempfile::tempdir().unwrap();
        let mut app = test_app();
        app.board.repo_root = Some(repo.path().display().to_string());
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("ship it"), None)
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::Ready)
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::InProgress)
            .unwrap();

        app.handle_key(KeyCode::Char('t'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('w'), KeyModifiers::NONE);

        let name = format!("standup-{}.md", ZonedDateTime::now().strftime("%Y-%m-%d"));
        let path = repo.path().join(name);
        let markdown = std::fs::read_to_string(&path).expect("standup markdown written");
        assert!(markdown.contains("# Standup"));
        assert!(markdown.contains("ship it"));
        let message = app
            .view
            .standup
            .as_ref()
            .and_then(|standup| standup.message.as_deref())
            .expect("write feedback");
        assert!(message.starts_with("wrote "), "message: {message}");
        assert!(message.contains("standup-"), "message: {message}");
    }
}
