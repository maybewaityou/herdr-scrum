//! What the board shows: columns, selection, filters and overlay snapshots.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};

use super::PendingOperation;
use super::forms::{
    BatchMovePicker, CloseSprintPreview, Dropdown, LinkForm, MovePicker, NewItemForm, NoteForm,
    PendingArchive, PromptForm, RenameForm, ReworkForm, SprintEditForm, SprintForm, StartForm,
};
use super::keymap::Keymap;
use crate::domain::{
    Acceptance, AcceptancePart, AutoReview, AutoReviewStep, CfdPoint, CheckRound, Completion,
    DodStatus, Item, ItemEvent, ItemFinalize, ItemReview, ScrumEvent, Sprint, SprintSnapshot,
    Status,
};
use crate::service::retro::{Retro, RetroNotes};
use crate::service::{SprintPlan, StandupReport};

/// Which slice of items the board is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SprintView {
    /// Every unfinished item and what the active sprint has finished. It names
    /// no sprint, so each reload follows whichever is active by then.
    #[default]
    CurrentWork,
    All,
    Sprint(i64),
}

/// The list to choose a [`SprintView`] from.
#[derive(Debug, Clone)]
pub struct SprintHistory {
    /// The view itself rather than its position, because a sprint that starts
    /// while the list is open moves the others down.
    pub selected: SprintView,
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

pub(super) fn new_planner_session() -> String {
    crate::service::planner::new_session_id()
}

/// The briefs a dry run would send, one after another.
#[derive(Debug, Clone)]
pub struct PromptPreview {
    pub text: String,
    pub scroll: u16,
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
    /// The document that exists already, while the human decides about it.
    pub existing: Option<String>,
    /// The sprint just closed, so the Retrospective comes next.
    pub retro_next: bool,
    pub message: Option<String>,
}

/// Asked once a sprint has closed: whether to hold its Sprint Review or its
/// Retrospective now.
#[derive(Debug, Clone)]
pub struct SprintEventPrompt {
    pub sprint: Sprint,
    pub event: ScrumEvent,
    /// The document of the event before this one.
    pub wrote: Option<String>,
}

/// The human's work on a Retrospective. It outlives the overlay until it is in
/// the document.
#[derive(Debug, Clone, Default)]
pub struct RetroWork {
    pub notes: RetroNotes,
    /// The notes differ from the document.
    pub changed: bool,
    /// The notes contain a draft that has not been in the human's editor yet.
    pub unedited_draft: bool,
    /// The planner is at work.
    pub drafting: bool,
}

/// Retrospective overlay: the sprint's data and the human's notes.
#[derive(Debug, Clone)]
pub struct RetroView {
    pub retro: Retro,
    pub work: RetroWork,
    /// Index into the proposed actions of the notes.
    pub selected_action: usize,
    /// Only drawing knows how many lines the text takes, so it keeps this in
    /// range and brings the selected action into view when asked to.
    pub scroll: Cell<u16>,
    pub show_action: Cell<bool>,
    /// The document that exists already, while the human decides about it.
    pub existing: Option<String>,
    pub message: Option<String>,
}

impl RetroView {
    pub(super) fn scroll_by(&self, lines: i16) {
        self.scroll
            .set(self.scroll.get().saturating_add_signed(lines));
    }

    pub(super) fn next_action(&mut self, step: isize) {
        let count = self.work.notes.actions.len();
        if count > 0 {
            self.selected_action =
                (self.selected_action + count).saturating_add_signed(step) % count;
            self.show_action.set(true);
        }
    }

    pub(super) fn toggle_action(&mut self) {
        if let Some(action) = self.work.notes.actions.get_mut(self.selected_action) {
            action.selected = !action.selected;
            self.work.changed = true;
            self.show_action.set(true);
        }
    }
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
    /// Latest check round per item id, open or finished. Only items in Review
    /// have one.
    pub checks: HashMap<i64, CheckRound>,
    /// Automatic Review per item id. Only items in Review have one; see
    /// [`Self::auto_review`].
    pub auto_reviews: HashMap<i64, AutoReview>,
    /// How the current work ended per item id, once it did: with a Completion
    /// Report, or only with the agent stopping.
    pub completions: HashMap<i64, Completion>,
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
    pub pending: HashMap<String, PendingOperation>,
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
    /// Lines scrolled down in the Done dialog.
    pub done_scroll: u16,
    pub pending_archive: Option<PendingArchive>,
    pub pending_unlink: Option<String>,
    pub note_form: Option<NoteForm>,
    pub rework_form: Option<ReworkForm>,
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
    pub prompt_preview: Option<PromptPreview>,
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
    /// Retrospective overlay; `None` when it is closed.
    pub retro: Option<RetroView>,
    /// What to hold now that a sprint has closed.
    pub event_prompt: Option<SprintEventPrompt>,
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
    /// What the last action came to; empty from the next key on. A reload
    /// leaves it alone.
    pub status: String,
    /// Whether `status` is an error, so the header can colour it.
    pub status_is_error: bool,
    /// What the last reload has to say: its problems, or else the columns over
    /// their WIP limit.
    pub notice: String,
    pub notice_is_error: bool,
    pub keymap: Keymap,
    pub herdr_version: String,
    /// Vertical offset of the Details panel, in rendered lines.
    pub details_scroll: u16,
    /// Item whose details the scroll offset belongs to; resets scroll on change.
    pub details_key: Option<String>,
}

/// An overlay that takes over the keyboard while open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modal {
    PlannerPreview,
    Planner,
    Help,
    Burndown,
    Cfd,
    Swimlane,
    SprintReview,
    Retro,
    Standup,
    ItemDetail,
    PendingDone,
    PendingArchive,
    PromptPreview,
    PendingUnlink,
    BatchMove,
    MovePicker,
    Dropdown,
    StartForm,
    LinkForm,
    ReworkForm,
    PromptForm,
    NoteForm,
    RenameForm,
    NewItem,
    SprintForm,
    SprintEditForm,
    PendingCloseSprint,
    SprintHistory,
    EventPrompt,
}

impl BoardView {
    /// Every open overlay, topmost first. This one order decides which
    /// overlay receives keys (`App::handle_key`), whether the board is
    /// covered (`App::has_modal`) and the drawing order (`ui::draw` paints
    /// it bottom-up), so what is on top is always what the keys go to.
    pub fn open_modals(&self) -> Vec<Modal> {
        let open = [
            (
                self.planner_open && self.planner_preview.is_some(),
                Modal::PlannerPreview,
            ),
            (self.planner_open, Modal::Planner),
            (self.help_open, Modal::Help),
            (self.burndown.is_some(), Modal::Burndown),
            (self.cfd.is_some(), Modal::Cfd),
            (self.swimlane.is_some(), Modal::Swimlane),
            (self.sprint_review.is_some(), Modal::SprintReview),
            (self.retro.is_some(), Modal::Retro),
            (self.standup.is_some(), Modal::Standup),
            (self.item_detail.is_some(), Modal::ItemDetail),
            (self.pending_done.is_some(), Modal::PendingDone),
            (self.pending_archive.is_some(), Modal::PendingArchive),
            (self.prompt_preview.is_some(), Modal::PromptPreview),
            (self.pending_unlink.is_some(), Modal::PendingUnlink),
            (self.batch_move.is_some(), Modal::BatchMove),
            (self.move_picker.is_some(), Modal::MovePicker),
            // The dropdown sits above every form so its keys are captured
            // while a form (new item or start) is open behind it.
            (self.dropdown.is_some(), Modal::Dropdown),
            (self.start_form.is_some(), Modal::StartForm),
            (self.link_form.is_some(), Modal::LinkForm),
            (self.rework_form.is_some(), Modal::ReworkForm),
            (self.prompt_form.is_some(), Modal::PromptForm),
            (self.note_form.is_some(), Modal::NoteForm),
            (self.rename_form.is_some(), Modal::RenameForm),
            (self.new_item.is_some(), Modal::NewItem),
            (self.sprint_form.is_some(), Modal::SprintForm),
            (self.sprint_edit_form.is_some(), Modal::SprintEditForm),
            (
                self.pending_close_sprint.is_some(),
                Modal::PendingCloseSprint,
            ),
            (self.sprint_history.is_some(), Modal::SprintHistory),
            // A sprint can also close by itself, so this waits below whatever
            // the human is doing.
            (self.event_prompt.is_some(), Modal::EventPrompt),
        ];
        open.into_iter()
            .filter_map(|(is_open, modal)| is_open.then_some(modal))
            .collect()
    }

    /// The overlay that currently owns the keyboard.
    pub fn active_modal(&self) -> Option<Modal> {
        self.open_modals().into_iter().next()
    }

    /// Details panel is 9 rows tall with a one-row border on each side.
    pub const DETAILS_INNER_ROWS: u16 = 7;
    /// Lines of output shown there for a failed check; the overlay has all.
    pub const FAILURE_LINES: usize = 10;

    /// Show an informational status line (default colour).
    pub fn info(&mut self, message: impl Into<String>) {
        self.set_status(message.into(), false);
    }

    /// Show an error status line (rendered in a warning colour).
    pub fn error(&mut self, message: impl Into<String>) {
        self.set_status(message.into(), true);
    }

    pub(super) fn set_status(&mut self, message: String, is_error: bool) {
        self.status = message;
        self.status_is_error = is_error;
    }

    /// The views to choose from, in the order they are listed.
    pub fn sprint_views(&self) -> Vec<SprintView> {
        let sprints = self.sprints.iter();
        [SprintView::CurrentWork, SprintView::All]
            .into_iter()
            .chain(sprints.map(|sprint| SprintView::Sprint(sprint.id)))
            .collect()
    }

    /// The sprint on screen: the chosen one, or else the active one.
    pub fn viewed_sprint(&self) -> Option<&Sprint> {
        match self.sprint_view {
            SprintView::Sprint(id) => self.sprints.iter().find(|sprint| sprint.id == id),
            SprintView::CurrentWork | SprintView::All => self.sprint.as_ref(),
        }
    }

    /// Whether the card should say that this item is in the active sprint. The
    /// Backlog column mixes such items with the rest of the Product Backlog.
    pub fn marks_sprint(&self, item: &Item) -> bool {
        !matches!(self.sprint_view, SprintView::Sprint(_))
            && item.status == Status::Backlog
            && self
                .sprint
                .as_ref()
                .is_some_and(|sprint| item.sprint_id == Some(sprint.id))
    }

    /// A closed sprint is shown read-only so history cannot be rewritten.
    pub fn read_only(&self) -> bool {
        match self.sprint_view {
            SprintView::Sprint(_) => self
                .viewed_sprint()
                .is_none_or(|sprint| sprint.state.is_finished()),
            SprintView::CurrentWork | SprintView::All => false,
        }
    }

    /// The Automatic Review of an item, while it says more than the checks and
    /// the review that belong to it.
    pub fn auto_review(&self, item_id: i64) -> Option<&AutoReview> {
        self.auto_reviews
            .get(&item_id)
            .filter(|review| review.needs_process() || review.step == AutoReviewStep::Stopped)
    }

    /// The acceptance criteria of an item with the verdicts of its last review.
    pub fn acceptance(&self, item: &Item) -> Acceptance {
        let review = self.reviews.get(&item.id);
        let verdicts = review.map(|review| review.criteria.as_slice());
        Acceptance::read(item.acceptance.as_deref(), verdicts.unwrap_or_default())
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
        let acceptance = self.acceptance(item);
        if acceptance.is_judged() {
            lines += acceptance.parts.iter().map(part_lines).sum::<usize>();
        }
        if item.workspace_id.is_some()
            || item.tab_id.is_some()
            || item.pane_id.is_some()
            || item.agent_name.is_some()
        {
            lines += 1;
        }
        lines += match self.completions.get(&item.id) {
            Some(Completion::Reported { summary, .. }) => summary.lines().count().max(1),
            Some(Completion::Missing) => 1,
            None => 0,
        };
        if self.checks.contains_key(&item.id) {
            lines += 1;
        }
        if self.auto_review(item.id).is_some() {
            lines += 1;
        }
        if let Some(dod) = self.dod.get(&item.id).filter(|dod| !dod.is_empty()) {
            lines += 1;
            for entry in &dod.entries {
                lines += 1;
                if let Some(failure) = &entry.check_failure {
                    lines += 1 + failure.last_lines(Self::FAILURE_LINES).len();
                }
            }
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
                if let Some(note) = self.history_note(event) {
                    lines += note.lines().count().max(1);
                }
            }
        }

        lines + 1 // herdr version
    }

    /// The note to show under an event in the history. The current Completion
    /// Report has its own section, so it is not repeated.
    pub fn history_note<'a>(&self, event: &'a ItemEvent) -> Option<&'a str> {
        match self.completions.get(&event.item_id) {
            Some(Completion::Reported { event_id, .. }) if *event_id == event.id => None,
            _ => visible_event_note(event),
        }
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
fn visible_event_note(event: &ItemEvent) -> Option<&str> {
    if !matches!(
        event.kind.as_str(),
        "blocked"
            | "unblocked"
            | "agent_sync"
            | "completion_reported"
            | "sprint_closed"
            | "review_approved"
            | "review_rejected"
            | "review_cancelled"
            | "review_aborted"
            | "finalize_failed"
            | "rework_requested"
            | "auto_rework_requested"
            | "dod_checked"
            | "dod_check_interrupted"
            | "auto_review_stopped"
    ) {
        return None;
    }
    event
        .note
        .as_deref()
        .map(str::trim)
        .filter(|note| !note.is_empty())
}

/// How many lines the details use for a part of the acceptance criteria.
fn part_lines(part: &AcceptancePart) -> usize {
    match part {
        AcceptancePart::Context(text) => text.lines().count(),
        AcceptancePart::Criterion(criterion) => {
            let note = criterion.note.as_deref().unwrap_or_default();
            criterion.text.lines().count() + note.lines().count()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::Status;
    use crate::tui::app::test_support::*;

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
}
