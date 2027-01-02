//! State of the modal forms, pickers and confirmation dialogs.

use std::cell::Cell;

use serde::{Deserialize, Serialize};

use super::forms_elsewhere::AskedNewItem;
use super::input::Input;
use super::targets::FormField;
use super::view::{BoardView, Modal, scroll_by};
use super::{App, clean_option};
use crate::domain::{
    Difficulty, EditedField, GoalOutcome, GoalProgress, Item, ItemEdit, ItemKind, Message,
    QueuedStart, Sprint, Status,
};
use crate::service::edit_in_form::FormEdit;
use crate::service::{Recipient, Round, ScopeChange};
use crate::tui::ui::{StatusText, difficulty_label, status_text, tr};

/// Why a form was not submitted, and the field that has to change first.
#[derive(Debug, Clone, Default)]
pub struct FormProblem {
    pub text: StatusText,
    pub field: Option<FormField>,
    /// The editable content of the form when it failed. Changing it takes the reason away.
    content: Vec<String>,
    /// First line of the reason that is on the screen, and how far it can scroll.
    pub scroll: Cell<u16>,
    pub max_scroll: Cell<u16>,
}

impl BoardView {
    /// The words of that reason, if there is one.
    pub(crate) fn form_problem_text(&self, modal: Modal) -> Option<StatusText> {
        let problems = self.form_problems.borrow();
        let text = &problems.get(&modal)?.text;
        (!text.is_empty()).then(|| text.clone())
    }

    /// Remember why the form of `modal` was not submitted, and keep its content as it is now.
    pub(crate) fn set_form_problem(
        &mut self,
        modal: Modal,
        text: StatusText,
        field: Option<FormField>,
    ) {
        let content = self.form_content(modal).unwrap_or_default();
        let mut problems = self.form_problems.borrow_mut();
        let problem = problems.entry(modal).or_default();
        problem.text = text;
        problem.field = field;
        problem.content = content;
        problem.scroll.set(0);
        problem.max_scroll.set(0);
    }

    pub(crate) fn clear_form_problem(&mut self, modal: Modal) {
        self.form_problems.borrow_mut().remove(&modal);
    }

    /// Take the reason of every form that has closed, or whose content has changed since it
    /// appeared.
    pub(crate) fn prune_form_problems(&self) {
        if self.form_problems.borrow().is_empty() {
            return;
        }
        let open = self.open_modals();
        let mut problems = self.form_problems.borrow_mut();
        problems.retain(|modal, problem| {
            open.contains(modal)
                && self
                    .form_content(*modal)
                    .is_none_or(|content| content == problem.content)
        });
    }

    /// Clamp how far the reason of `modal` can scroll, and return the first line to show.
    pub(crate) fn problem_offset(&self, modal: Modal, max: u16) -> u16 {
        let mut problems = self.form_problems.borrow_mut();
        let Some(problem) = problems.get_mut(&modal) else {
            return 0;
        };
        problem.max_scroll.set(max);
        let offset = problem.scroll.get().min(max);
        problem.scroll.set(offset);
        offset
    }

    /// How far the reason of `modal` can scroll, as the last frame found it.
    pub(crate) fn problem_max_scroll(&self, modal: Modal) -> u16 {
        self.form_problems
            .borrow()
            .get(&modal)
            .map_or(0, |problem| problem.max_scroll.get())
    }

    /// Scroll the reason of `modal` by `lines`. Returns whether it moved.
    pub(crate) fn scroll_form_problem(&self, modal: Modal, lines: i16) -> bool {
        let mut problems = self.form_problems.borrow_mut();
        let Some(problem) = problems.get_mut(&modal) else {
            return false;
        };
        let max = problem.max_scroll.get();
        if max == 0 {
            return false;
        }
        let before = problem.scroll.get().min(max);
        let after = before.saturating_add_signed(lines).min(max);
        if after == before {
            return false;
        }
        problem.scroll.set(after);
        true
    }

    /// What there is in a form that the human can change; the reason of its failure goes
    /// when this changes. `None` for overlays that are no form.
    fn form_content(&self, modal: Modal) -> Option<Vec<String>> {
        Some(match modal {
            Modal::NewItem => {
                let form = self.new_item.as_ref()?;
                form.content()
            }
            Modal::StartForm => {
                let form = self.start_form.as_ref()?;
                vec![
                    form.agent_kind.clone(),
                    format!("{:?}", form.fallback),
                    form.dry_run.to_string(),
                ]
            }
            Modal::LinkForm => {
                let form = self.link_form.as_ref()?;
                vec![
                    form.workspace.clone(),
                    form.tab.clone(),
                    form.pane.clone(),
                    form.agent.clone(),
                ]
            }
            Modal::ReworkForm => vec![self.rework_form.as_ref()?.text.clone()],
            Modal::SprintForm => {
                let form = self.sprint_form.as_ref()?;
                vec![
                    form.days.clone(),
                    form.goal.clone(),
                    format!("{:?}", form.mode),
                ]
            }
            Modal::SprintEditForm => {
                let form = self.sprint_edit_form.as_ref()?;
                vec![form.name.clone(), form.days.clone(), form.goal.clone()]
            }
            Modal::MachineForm => {
                let form = self.machine_form.as_ref()?;
                vec![form.alias.clone(), form.color.clone()]
            }
            Modal::NoteForm => vec![self.note_form.as_ref()?.text.clone()],
            Modal::PromptForm => vec![self.prompt_form.as_ref()?.text.clone()],
            Modal::RenameForm => vec![self.rename_form.as_ref()?.text.clone()],
            _ => return None,
        })
    }
}

impl App {
    /// Say why the form of `modal` was not submitted: on the status line as before, and
    /// inside the form itself, with the keys on the field that has to change.
    pub(super) fn form_failed(&mut self, modal: Modal, text: StatusText, field: Option<FormField>) {
        if let Some(field) = field {
            self.view.focus(field);
        }
        if self.view.open_modals().contains(&modal) {
            self.view.set_form_problem(modal, text.clone(), field);
        }
        self.view.error(text);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewItemField {
    Title,
    Kind,
    Priority,
    Sprint,
    Points,
    Difficulty,
    Labels,
    Description,
    Acceptance,
    Create,
}

impl NewItemField {
    const ALL: [Self; 10] = [
        Self::Title,
        Self::Kind,
        Self::Priority,
        Self::Sprint,
        Self::Points,
        Self::Difficulty,
        Self::Labels,
        Self::Description,
        Self::Acceptance,
        Self::Create,
    ];

    /// All but the button, from top to bottom.
    pub const INPUTS: [Self; 9] = [
        Self::Title,
        Self::Kind,
        Self::Priority,
        Self::Sprint,
        Self::Points,
        Self::Difficulty,
        Self::Labels,
        Self::Description,
        Self::Acceptance,
    ];

    fn index(self) -> usize {
        match self {
            Self::Title => 0,
            Self::Kind => 1,
            Self::Priority => 2,
            Self::Sprint => 3,
            Self::Points => 4,
            Self::Difficulty => 5,
            Self::Labels => 6,
            Self::Description => 7,
            Self::Acceptance => 8,
            Self::Create => 9,
        }
    }

    fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    fn prev(self) -> Self {
        Self::ALL[(self.index() + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    pub fn is_select(self) -> bool {
        matches!(
            self,
            Self::Kind | Self::Priority | Self::Sprint | Self::Difficulty
        )
    }

    pub fn is_long_text(self) -> bool {
        matches!(self, Self::Description | Self::Acceptance)
    }

    pub fn options(self) -> Option<Vec<String>> {
        let named = |name| tr(name).to_string();
        match self {
            Self::Kind => Some(ItemKind::ALL.map(|kind| named(kind.label())).into()),
            Self::Priority => Some(["1", "2", "3", "4", "5"].map(String::from).into()),
            Self::Sprint => Some(["auto", "current", "backlog"].map(named).into()),
            Self::Difficulty => Some(DIFFICULTIES.map(difficulty_choice).into()),
            _ => None,
        }
    }
}

/// What there is to choose from for the difficulty: first none at all.
const DIFFICULTIES: [Option<Difficulty>; 4] = [
    None,
    Some(Difficulty::Easy),
    Some(Difficulty::Medium),
    Some(Difficulty::Hard),
];

fn difficulty_choice(difficulty: Option<Difficulty>) -> String {
    difficulty.map_or_else(|| tr("not set").to_string(), difficulty_label)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
    /// The colour of a Machine. Each option is shown in its colour.
    MachineColor,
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

/// Where a text from the Text Box or from `$EDITOR` goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextTarget {
    NewItem(NewItemField),
    Rework,
    Retro,
    /// The message to the agent of an item.
    Prompt,
    /// Why an item is blocked, or the note about what unblocks it.
    Note,
    /// The message to the sprint planner.
    Planner,
}

impl TextTarget {
    /// The overlay that has the text.
    pub(super) fn modal(self) -> Modal {
        match self {
            Self::NewItem(_) => Modal::NewItem,
            Self::Rework => Modal::ReworkForm,
            Self::Retro => Modal::Retro,
            Self::Prompt => Modal::PromptForm,
            Self::Note => Modal::NoteForm,
            Self::Planner => Modal::Planner,
        }
    }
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

/// What an item depends on, chosen from the other items of the board. Each choice is
/// saved at once, so there is nothing to lose when it is closed.
#[derive(Debug, Clone)]
pub struct DependencyPicker {
    pub item_id: i64,
    pub item_key: String,
    /// In the order in which it opened, so that a choice does not move the others:
    /// first what the item depends on already, then what is unfinished.
    pub items: Vec<Item>,
    pub filter: String,
    /// Row among the items that are [`Self::shown`].
    pub selected: usize,
    /// The first row on the screen. Drawing keeps the selected one in view.
    pub top: Cell<usize>,
    /// What the last choice came to, and whether it was refused.
    pub message: Option<(StatusText, bool)>,
}

impl DependencyPicker {
    pub fn new(item: &Item, items: Vec<Item>) -> Self {
        Self {
            item_id: item.id,
            item_key: item.key.clone(),
            items,
            filter: String::new(),
            selected: 0,
            top: Cell::default(),
            message: None,
        }
    }

    /// The items whose key or title has the text of the filter in it.
    pub fn shown(&self) -> Vec<&Item> {
        let text = self.filter.trim().to_lowercase();
        let matches = |field: &str| field.to_lowercase().contains(&text);
        let items = self.items.iter();
        items
            .filter(|item| matches(&item.key) || matches(&item.title))
            .collect()
    }

    pub(super) fn select(&mut self, step: isize) {
        let rows = self.shown().len();
        if rows > 0 {
            self.selected = (self.selected + rows).saturating_add_signed(step) % rows;
        }
    }

    /// Select the item whose key is the filter, or else the first one shown. `Space`
    /// saves at once, so typing `S-3` must not leave the cursor on S-30.
    pub(super) fn filter_changed(&mut self) {
        let key = self.filter.trim();
        let shown = self.shown();
        let row = shown
            .iter()
            .position(|item| item.key.eq_ignore_ascii_case(key));
        self.selected = row.unwrap_or(0);
        self.top.set(0);
        self.message = None;
    }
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

/// An item in the form that starts agents, and what will become of it.
#[derive(Debug, Clone)]
pub struct PlannedStart {
    pub key: String,
    pub outcome: PlannedOutcome,
}

#[derive(Debug, Clone)]
pub enum PlannedOutcome {
    /// It gets into the Start Queue, and out of it at once if it can start.
    Queued(QueuedStart),
    /// It was in there before the form, which changes nothing about it.
    Kept(QueuedStart),
}

impl PlannedStart {
    /// Whether confirming the form starts its agent.
    pub fn starts_now(&self) -> bool {
        match &self.outcome {
            PlannedOutcome::Queued(queued) => queued.is_starting(),
            PlannedOutcome::Kept(_) => false,
        }
    }

    pub fn is_kept(&self) -> bool {
        matches!(self.outcome, PlannedOutcome::Kept(_))
    }

    fn queued(&self) -> &QueuedStart {
        match &self.outcome {
            PlannedOutcome::Queued(queued) | PlannedOutcome::Kept(queued) => queued,
        }
    }

    /// Whether there is something to say about its Machine: that is another one, or the queue
    /// chooses it.
    pub fn has_machine(&self) -> bool {
        self.queued().destination.is_some() || self.queued().choice.is_some()
    }

    /// If the queue chooses its Machine, what there is to say about that after the
    /// [`outlook`](Self::outlook).
    pub fn chosen(&self) -> Option<Message> {
        self.queued().chosen_as_well()
    }

    pub fn outlook(&self) -> Message {
        match &self.outcome {
            PlannedOutcome::Queued(queued) => queued.outlook(),
            PlannedOutcome::Kept(queued) => queued.already(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct StartForm {
    /// One item, or every marked one when starting a batch.
    pub item_keys: Vec<String>,
    pub agent_kind: String,
    /// Who reviews if `agent_kind` is short of its quota. `None` once the human has chosen an
    /// agent: then that one does, whatever is left.
    pub fallback: Option<String>,
    pub dry_run: bool,
    pub field: StartField,
    pub mode: StartMode,
    /// What will become of each item, in the order in which they start, and then those that
    /// are in the Start Queue already. Empty for a review.
    pub plan: Vec<PlannedStart>,
}

impl StartForm {
    /// Whether Enter only puts the items into the Start Queue.
    pub fn only_queues(&self) -> bool {
        !self.plan.is_empty() && !self.plan.iter().any(PlannedStart::starts_now)
    }

    /// The items that confirming the form is about.
    pub fn keys_to_start(&self) -> Vec<&str> {
        let new = self.plan.iter().filter(|planned| !planned.is_kept());
        let new: Vec<&str> = new.map(|planned| planned.key.as_str()).collect();
        if new.is_empty() {
            return self.item_keys.iter().map(String::as_str).collect();
        }
        new
    }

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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

impl NoteForm {
    pub(super) fn is_changed(&self) -> bool {
        !self.text.is_empty()
    }
}

/// Prompt sent to the agent linked to an item.
#[derive(Debug, Clone)]
pub struct PromptForm {
    pub item_key: String,
    pub text: String,
    /// The text at first: a message that did not arrive comes back.
    pub opened_with: String,
}

impl PromptForm {
    pub fn new(item_key: String, text: String) -> Self {
        Self {
            item_key,
            opened_with: text.clone(),
            text,
        }
    }

    pub(super) fn is_changed(&self) -> bool {
        self.text != self.opened_with
    }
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
    /// What a Review or a merge had to say.
    pub suggestion: String,
    pub text: String,
    /// The text at first: the suggestion, or a reason that could not be sent.
    pub opened_with: String,
    pub recipient: Recipient,
    pub field: ReworkField,
    /// First visible line of the reason. Only drawing knows how many lines the
    /// text takes, so it also keeps this in range.
    pub scroll: Cell<u16>,
}

impl ReworkForm {
    pub fn new(item_key: String, suggestion: String, text: String, recipient: Recipient) -> Self {
        Self {
            item_key,
            suggestion,
            opened_with: text.clone(),
            text,
            recipient,
            field: ReworkField::Reason,
            scroll: Cell::default(),
        }
    }

    pub(super) fn is_changed(&self) -> bool {
        self.text != self.opened_with
    }

    /// The input that has the keyboard.
    pub(super) fn input(&mut self) -> Option<Input<'_>> {
        match self.field {
            ReworkField::Reason => Some(Input::lines(&mut self.text)),
            ReworkField::Send => None,
        }
    }

    pub fn input_char(&mut self, character: char) {
        self.text.push(character);
        self.show_end();
    }

    pub fn backspace(&mut self) {
        self.text.pop();
        self.show_end();
    }

    /// Typing changes the end of the text, so that part has to be visible.
    pub(super) fn show_end(&self) {
        self.scroll.set(u16::MAX);
    }

    pub fn scroll_by(&self, lines: i16) {
        scroll_by(&self.scroll, lines);
    }

    pub fn switch_field(&mut self) {
        self.field = match self.field {
            ReworkField::Reason => ReworkField::Send,
            ReworkField::Send => ReworkField::Reason,
        };
    }
}

/// The review or merge that goes on for an item, and what the human may do about it.
#[derive(Debug, Clone)]
pub struct RoundDialog {
    pub item_key: String,
    pub round: Round,
    /// Whether it asks if the round really is to be cancelled.
    pub confirms: bool,
}

#[derive(Debug, Clone)]
pub struct RenameForm {
    pub text: String,
    /// The name so far.
    pub opened_with: String,
}

impl RenameForm {
    pub fn new(name: &str) -> Self {
        Self {
            text: name.to_string(),
            opened_with: name.to_string(),
        }
    }

    pub(super) fn is_changed(&self) -> bool {
        self.text != self.opened_with
    }
}

/// Whether the sprint form starts a sprint now or only schedules it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SprintMode {
    #[default]
    StartNow,
    PlanOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SprintField {
    Days,
    Goal,
    Mode,
    Start,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SprintForm {
    pub days: String,
    pub goal: String,
    pub mode: SprintMode,
    pub field: SprintField,
    /// The length and the mode that the form proposes.
    pub proposed: (u32, SprintMode),
}

impl SprintForm {
    pub fn new(days: u32, mode: SprintMode) -> Self {
        Self {
            days: days.to_string(),
            goal: String::new(),
            mode,
            field: SprintField::Days,
            proposed: (days, mode),
        }
    }

    pub(super) fn is_changed(&self) -> bool {
        let (days, mode) = self.proposed;
        let unchanged = Self {
            field: self.field,
            ..Self::new(days, mode)
        };
        *self != unchanged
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

    /// The input that has the keyboard.
    pub(super) fn input(&mut self) -> Option<Input<'_>> {
        match self.field {
            SprintField::Days => Some(Input::digits(&mut self.days, usize::MAX)),
            SprintField::Goal => Some(Input::line(&mut self.goal)),
            SprintField::Mode | SprintField::Start => None,
        }
    }

    pub(super) fn input_char(&mut self, character: char) {
        if let Some(mut input) = self.input() {
            input.push(character);
        }
    }

    pub(super) fn backspace(&mut self) {
        if let Some(mut input) = self.input() {
            input.pop();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
    /// The three texts so far.
    pub opened_with: [String; 3],
}

impl SprintEditForm {
    pub fn new(sprint: &Sprint) -> Self {
        let name = sprint.name.clone();
        let days = sprint.total_days().unwrap_or(0).to_string();
        let goal = sprint.goal.clone().unwrap_or_default();
        Self {
            sprint_id: sprint.id,
            opened_with: [name.clone(), days.clone(), goal.clone()],
            name,
            days,
            goal,
            field: SprintEditField::Name,
        }
    }

    pub(super) fn is_changed(&self) -> bool {
        [&self.name, &self.days, &self.goal] != self.opened_with.each_ref()
    }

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

    /// The input that has the keyboard.
    pub(super) fn input(&mut self) -> Option<Input<'_>> {
        match self.field {
            SprintEditField::Name => Some(Input::line(&mut self.name)),
            SprintEditField::Days => Some(Input::digits(&mut self.days, usize::MAX)),
            SprintEditField::Goal => Some(Input::line(&mut self.goal)),
            SprintEditField::Save => None,
        }
    }

    pub(super) fn input_char(&mut self, character: char) {
        if let Some(mut input) = self.input() {
            input.push(character);
        }
    }

    pub(super) fn backspace(&mut self) {
        if let Some(mut input) = self.input() {
            input.pop();
        }
    }
}

#[derive(Debug, Clone)]
pub struct CloseSprintPreview {
    pub name: String,
    pub done_points: u32,
    pub done_count: u32,
    pub carryover_count: u32,
    /// How many of them are at another Machine.
    pub elsewhere_count: u32,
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
    /// The keys that were archived already when `A` was pressed, and are restored now.
    pub restoring: Vec<String>,
}

/// Confirmation shown before work that already entered the flow leaves the sprint,
/// which changes the sprint's figures just as archiving it does.
#[derive(Debug, Clone)]
pub struct PendingUnplan {
    pub sprint: Sprint,
    /// What happens on confirm.
    pub change: ScopeChange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
    /// The four texts so far.
    pub opened_with: [String; 4],
}

impl LinkForm {
    /// `link` is what the item has now: workspace, tab, pane and agent.
    pub fn new(item_key: String, link: [Option<String>; 4]) -> Self {
        let link = link.map(Option::unwrap_or_default);
        let [workspace, tab, pane, agent] = link.clone();
        Self {
            item_key,
            workspace,
            tab,
            pane,
            agent,
            field: LinkField::Workspace,
            opened_with: link,
        }
    }

    pub(super) fn is_changed(&self) -> bool {
        [&self.workspace, &self.tab, &self.pane, &self.agent] != self.opened_with.each_ref()
    }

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

    /// The input that has the keyboard.
    pub(super) fn input(&mut self) -> Option<Input<'_>> {
        match self.field {
            LinkField::Workspace => Some(Input::line(&mut self.workspace)),
            LinkField::Tab => Some(Input::line(&mut self.tab)),
            LinkField::Pane => Some(Input::line(&mut self.pane)),
            LinkField::Agent => Some(Input::line(&mut self.agent)),
            LinkField::Link => None,
        }
    }

    pub(super) fn input_char(&mut self, character: char) {
        if let Some(mut input) = self.input() {
            input.push(character);
        }
    }

    pub(super) fn backspace(&mut self) {
        if let Some(mut input) = self.input() {
            input.pop();
        }
    }
}

/// The item that a form changes instead of creating one.
#[derive(Debug, Clone, PartialEq)]
pub struct EditedInForm {
    pub edit: FormEdit,
    /// What was in the form at first.
    opened_with: Vec<String>,
}

/// The form for a new item, which is also the one for changing an item on the board.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewItemForm {
    pub title: String,
    pub kind: ItemKind,
    pub priority: u8,
    pub sprint: SprintChoice,
    pub points: String,
    pub difficulty: Option<Difficulty>,
    pub labels: String,
    pub description: String,
    pub acceptance: String,
    pub field: NewItemField,
    /// Set from when it was sent to the Main Machine of a Joined Board until that is known to have
    /// created it or not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<AskedNewItem>,
    /// Set if it changes an item. What the human writes then is kept as an edit and not as a
    /// draft of this form, so that their editor can go on with it.
    #[serde(skip)]
    pub edits: Option<Box<EditedInForm>>,
}

impl Default for NewItemForm {
    fn default() -> Self {
        Self {
            title: String::new(),
            kind: ItemKind::Task,
            priority: 3,
            sprint: SprintChoice::Auto,
            points: String::new(),
            difficulty: None,
            labels: String::new(),
            description: String::new(),
            acceptance: String::new(),
            field: NewItemField::Title,
            asked: None,
            edits: None,
        }
    }
}

impl NewItemForm {
    /// The form for this `edit`, with what is written in it.
    pub fn editing(edit: FormEdit) -> Self {
        let text = |field| edit.written().text_of(field).unwrap_or_default();
        let mut form = Self {
            title: text(EditedField::Title),
            kind: edit.written().kind.unwrap_or(ItemKind::Task),
            priority: edit.written().priority.unwrap_or(3),
            points: text(EditedField::Points),
            difficulty: edit.written().difficulty.flatten(),
            labels: text(EditedField::Labels),
            description: text(EditedField::Description),
            acceptance: text(EditedField::Acceptance),
            ..Self::default()
        };
        let opened_with = form.content();
        form.edits = Some(Box::new(EditedInForm { edit, opened_with }));
        form
    }

    /// The key of the item that it changes, if it is not for a new one.
    pub fn edited_key(&self) -> Option<&str> {
        self.edits.as_ref().map(|edits| edits.edit.key())
    }

    /// All that the human can change in it, as they see it.
    fn content(&self) -> Vec<String> {
        vec![
            self.title.clone(),
            format!("{:?}", self.kind),
            self.priority.to_string(),
            format!("{:?}", self.sprint),
            self.points.clone(),
            format!("{:?}", self.difficulty),
            self.labels.clone(),
            self.description.clone(),
            self.acceptance.clone(),
        ]
    }

    /// The fields of an item as they are in the form. Which sprint it is in is not one of them.
    pub(super) fn fields(&self) -> ItemEdit {
        let labels = self.labels.split(',').map(str::trim);
        let labels = labels.filter(|label| !label.is_empty());
        ItemEdit {
            title: Some(self.title.trim().to_string()),
            kind: Some(self.kind),
            priority: Some(self.priority),
            points: Some(self.points.trim().parse().ok()),
            difficulty: Some(self.difficulty),
            description: Some(clean_option(&self.description)),
            acceptance: Some(clean_option(&self.acceptance)),
            labels: Some(labels.map(str::to_string).collect()),
            ..ItemEdit::default()
        }
    }

    /// What has to change before an item can be as in the form, and where.
    pub(super) fn problem(&self) -> Option<(StatusText, NewItemField)> {
        let is_new = self.edits.is_none();
        if self.title.trim().is_empty() {
            let text = if is_new {
                status_text!("new item: title is required")
            } else {
                status_text!("edit: title is required")
            };
            return Some((text, NewItemField::Title));
        }
        let points = self.points.trim();
        let fits = points.is_empty() || points.parse().is_ok_and(|points: u32| points <= 100);
        let text = || {
            if is_new {
                status_text!("new item: points must be 0..=100")
            } else {
                status_text!("edit: points must be 0..=100")
            }
        };
        (!fits).then(|| (text(), NewItemField::Points))
    }

    pub(super) fn is_changed(&self) -> bool {
        if let Some(edits) = &self.edits {
            return self.content() != edits.opened_with;
        }
        let unchanged = Self {
            field: self.field,
            ..Self::default()
        };
        *self != unchanged
    }

    /// Whether it has this field. Another key moves an item to a sprint.
    pub fn has(&self, field: NewItemField) -> bool {
        field != NewItemField::Sprint || self.edits.is_none()
    }

    pub fn next_field(&mut self) {
        self.field = self.field.next();
        if !self.has(self.field) {
            self.field = self.field.next();
        }
    }

    pub fn prev_field(&mut self) {
        self.field = self.field.prev();
        if !self.has(self.field) {
            self.field = self.field.prev();
        }
    }

    /// The input that has the keyboard.
    pub(super) fn input(&mut self) -> Option<Input<'_>> {
        match self.field {
            NewItemField::Title => Some(Input::line(&mut self.title)),
            NewItemField::Points => Some(Input::digits(&mut self.points, 3)),
            NewItemField::Labels => Some(Input::line(&mut self.labels)),
            NewItemField::Description => Some(Input::lines(&mut self.description)),
            NewItemField::Acceptance => Some(Input::lines(&mut self.acceptance)),
            NewItemField::Kind
            | NewItemField::Priority
            | NewItemField::Sprint
            | NewItemField::Difficulty
            | NewItemField::Create => None,
        }
    }

    pub fn input_char(&mut self, character: char) {
        if let Some(mut input) = self.input() {
            input.push(character);
        }
    }

    pub fn backspace(&mut self) {
        if let Some(mut input) = self.input() {
            input.pop();
        }
    }

    pub fn adjust(&mut self, delta: i32) {
        match self.field {
            NewItemField::Kind => self.cycle_kind(delta),
            NewItemField::Priority => {
                self.priority = (i32::from(self.priority) + delta).clamp(1, 5) as u8;
            }
            NewItemField::Sprint => self.cycle_sprint(delta),
            NewItemField::Difficulty => {
                let next = self.difficulty_index() as i32 + delta;
                self.difficulty = DIFFICULTIES[next.rem_euclid(4) as usize];
            }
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
            NewItemField::Difficulty => self.difficulty_index(),
            _ => 0,
        };
        let title = match self.field {
            NewItemField::Kind => "Kind",
            NewItemField::Priority => "Priority",
            NewItemField::Sprint => "Sprint",
            NewItemField::Difficulty => "Difficulty",
            _ => return None,
        };
        let options = self.field.options()?;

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
            NewItemField::Difficulty => {
                self.difficulty = DIFFICULTIES[selected % DIFFICULTIES.len()];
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

    pub fn difficulty_label(&self) -> String {
        difficulty_choice(self.difficulty)
    }

    fn difficulty_index(&self) -> usize {
        let choice = |it: &Option<Difficulty>| *it == self.difficulty;
        DIFFICULTIES.iter().position(choice).unwrap_or_default()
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
