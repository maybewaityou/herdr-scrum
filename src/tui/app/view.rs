//! What the board shows: columns, selection, filters and overlay snapshots.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use jiff::civil::Date;
use jiff::{SignedDuration, Timestamp};
use ratatui::layout::Size;

use super::away::AwayDialog;
use super::change_elsewhere::NEW_ITEM;
use super::click_question::ClickQuestion;
use super::column_window::ColumnWindow;
use super::edit_elsewhere::ConflictDialog;
use super::follow_ups::FollowUpsView;
use super::forms::{
    BatchMovePicker, CloseSprintPreview, DependencyPicker, Dropdown, FormProblem, LinkForm,
    MovePicker, NewItemForm, NoteForm, PendingArchive, PendingUnplan, PromptForm, RenameForm,
    ReworkForm, RoundDialog, SprintEditForm, SprintForm, StartForm,
};
use super::keymap::{KeyAction, Keymap};
use super::machine_form::MachineForm;
use super::machines::MachinePicker;
use super::more::More;
use super::motion::Motion;
use super::take_back::TakeBackDialog;
use super::targets::{FormView, Targets};
use super::text_box::TextBox;
use super::{PendingOperation, PushDialog, SpawnKind};
use crate::domain::dispatch::Dispatch;
use crate::domain::{
    Acceptance, AutoReview, AutoReviewStep, CfdPoint, CheckRound, CheckState, Completion,
    CurrentRework, DodStatus, EventKind, FollowUp, HubLink, Item, ItemEvent, ItemFinalize,
    ItemReview, Machine, MachineColor, Message, OpenCheck, Presence, ProgressBar, QueuedStart,
    ReviewStages, ReviewState, ScrumEvent, SharedBoard, Sprint, SprintProgress, SprintSnapshot,
    Status, Steps, event_note, markdown_excerpt, markdown_plain,
};
use crate::service::flow::FlowReport;
use crate::service::joined_boards::{CopyTrouble, MayChange};
use crate::service::live_connection::LiveStatus;
use crate::service::push_apart::BoardPush;
use crate::service::retro::{Retro, RetroDraft, RetroNotes};
use crate::service::unpushed::Unpushed;
use crate::service::{
    AgentKinds, ArrivedReport, BoardOverview, Changes, KeptText, SprintPlan, StandupReport,
};
use crate::store::{CycleTime, ProgressElsewhere};
use crate::tui::ui::{StatusText, joined_label, status_text};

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

/// One of all boards that are not archived, as the list of them and the header show it.
#[derive(Debug, Clone)]
pub struct ListedBoard {
    pub overview: BoardOverview,
    /// The name, with the slug if another board has the same name.
    pub label: String,
    /// It is the one on the screen.
    pub is_open: bool,
    /// What the workers do there; see [`BoardView::pending`].
    pub pending: HashMap<String, PendingOperation>,
    /// The human left it, and since then a worker has come to something.
    pub has_report: bool,
}

impl ListedBoard {
    pub fn id(&self) -> i64 {
        self.overview.board.id
    }

    /// How many items wait for the human, counted as in [`BoardView::turns`].
    pub fn turns(&self) -> usize {
        let turns = self.overview.your_turns.iter();
        turns.filter(|key| !self.pending.contains_key(*key)).count()
    }
}

/// The list to choose a board from.
#[derive(Debug, Clone)]
pub struct BoardList {
    /// Its id rather than its position, which changes when another one begins to wait.
    pub selected: i64,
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
/// Only a message that was not sent is gone then.
#[derive(Debug, Clone)]
pub struct PlannerView {
    pub session: String,
    pub messages: Vec<ChatMessage>,
    pub input: String,
    pub busy: bool,
    /// Lines scrolled up from the bottom; 0 follows the newest message. Drawing
    /// keeps it in range, like every `scroll` below.
    pub scroll_back: Cell<u16>,
}

impl Default for PlannerView {
    fn default() -> Self {
        Self {
            session: new_planner_session(),
            messages: vec![ChatMessage {
                role: ChatRole::Assistant,
                text: status_text!(
                    "Describe what this sprint should achieve. I will ask clarifying questions. \
                     Once they are answered, generate the plan."
                )
                .to_string(),
            }],
            input: String::new(),
            busy: false,
            scroll_back: Cell::default(),
        }
    }
}

impl PlannerView {
    /// What the board itself has to say.
    pub fn note(&mut self, role: ChatRole, text: StatusText) {
        self.say(role, text.to_string());
    }

    /// What the human or the planner says.
    pub fn say(&mut self, role: ChatRole, text: impl Into<String>) {
        self.messages.push(ChatMessage {
            role,
            text: text.into(),
        });
        self.scroll_back.set(0);
    }
}

pub(super) fn new_planner_session() -> String {
    crate::service::planner::new_session_id()
}

/// The briefs a dry run would send, one after another.
#[derive(Debug, Clone)]
pub struct PromptPreview {
    pub text: String,
    pub scroll: Cell<u16>,
}

#[derive(Debug, Clone)]
pub struct PlannerPreview {
    pub plan: SprintPlan,
    /// What the plan will warn about once it is accepted, such as an item that becomes too hard
    /// for its Machine. See [`crate::service::plan_warnings`].
    pub warnings: Vec<Message>,
    pub scroll: Cell<u16>,
}

/// Sprint Review overlay: the Increment summary plus a feedback input.
#[derive(Debug, Clone)]
pub struct SprintReviewView {
    pub review: crate::service::increment::SprintReview,
    pub scroll: Cell<u16>,
    /// `Some` while typing a feedback entry.
    pub feedback_input: Option<String>,
    /// The document that exists already, while the human decides about it.
    pub existing: Option<String>,
    /// The sprint just closed, so the Retrospective comes next.
    pub retro_next: bool,
    pub message: Option<StatusText>,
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

impl RetroWork {
    /// Whether there are notes that no document has. Who has deleted all of them has none.
    pub(super) fn is_unwritten(&self) -> bool {
        self.changed && self.notes != RetroNotes::default()
    }

    /// Add what the planner proposes. It gets into the document only once the human has edited it.
    pub(super) fn add_draft(&mut self, draft: &RetroDraft) {
        self.notes.add_draft(draft);
        self.changed = true;
        self.unedited_draft = true;
    }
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
    /// Whether the human is asked about discarding the notes that no document has.
    pub asks_to_discard_notes: bool,
    pub message: Option<StatusText>,
}

impl SprintReviewView {
    /// Show `message` where the human can see it, even when the text was scrolled down.
    pub(super) fn show_message(&mut self, message: StatusText) {
        self.message = Some(message);
        self.scroll.set(0);
    }
}

impl RetroView {
    /// Whether it asks something. That comes before everything else in it, for clicks as well as
    /// for keys.
    pub fn asks(&self) -> bool {
        self.existing.is_some() || self.asks_to_discard_notes
    }

    /// Whether there are notes to discard, which the document does not have.
    pub fn can_discard_notes(&self) -> bool {
        self.work.is_unwritten() && !self.asks()
    }

    /// Show `message` where the human can see it, even when the text was scrolled down
    /// or a selected action asked to be brought into view.
    pub(super) fn show_message(&mut self, message: StatusText) {
        self.message = Some(message);
        self.scroll.set(0);
        self.show_action.set(false);
    }

    pub(super) fn scroll_by(&self, lines: i16) {
        scroll_by(&self.scroll, lines);
    }

    pub(super) fn next_action(&mut self, step: isize) {
        let count = self.work.notes.actions.len();
        if count > 0 {
            self.select_action((self.selected_action + count).saturating_add_signed(step) % count);
        }
    }

    /// Select one, and bring it into view.
    pub(super) fn select_action(&mut self, index: usize) {
        self.selected_action = index;
        self.show_action.set(true);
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
    pub scroll: Cell<u16>,
    /// Feedback from `w` (or a failed refresh), in the footer while it fits on one
    /// line, otherwise at the top of the scrollable text.
    pub message: Option<StatusText>,
}

impl StandupView {
    /// Show `message` where the human can see it, even when the text was scrolled down.
    pub(super) fn show_message(&mut self, message: StatusText) {
        self.message = Some(message);
        self.scroll.set(0);
    }
}

/// Burndown overlay for the active (or last closed) sprint.
#[derive(Debug, Clone)]
pub struct BurndownView {
    pub sprint: Sprint,
    pub snapshots: Vec<SprintSnapshot>,
    /// The day on which it was opened.
    pub today: Date,
}

/// Cumulative flow overlay for the active (or last closed) sprint.
#[derive(Debug, Clone)]
pub struct CfdView {
    pub sprint: Sprint,
    pub points: Vec<CfdPoint>,
}

/// Flow overlay for the active (or last closed) sprint: the summary of `report flow`.
#[derive(Debug, Clone)]
pub struct FlowView {
    pub sprint: Sprint,
    pub report: FlowReport,
    pub scroll: Cell<u16>,
}

/// Grouping dimension for the swimlane overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwimlaneGroup {
    Kind,
    Label,
    Agent,
    Machine,
}

impl SwimlaneGroup {
    pub fn next(self) -> Self {
        match self {
            Self::Kind => Self::Label,
            Self::Label => Self::Agent,
            Self::Agent => Self::Machine,
            Self::Machine => Self::Kind,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Kind => "by kind",
            Self::Label => "by label",
            Self::Agent => "by agent",
            Self::Machine => "by machine",
        }
    }
}

/// Read-only swimlane overlay built from the items currently shown on the board.
#[derive(Debug, Clone)]
pub struct SwimlaneView {
    /// Those that match the filter. The items of each status are in the order of its column.
    pub items: Vec<Item>,
    /// The filter of the board, or empty without one.
    pub filter: String,
    /// How many more items there would be without the filter.
    pub hidden: usize,
    pub group_by: SwimlaneGroup,
}

impl SwimlaneView {
    /// Whether there is a column for this item.
    pub fn has_column_for(item: &Item) -> bool {
        item.archived_at.is_none() && Status::BOARD.contains(&item.column())
    }

    /// The next way to group the items. That by machine is left out if none of them is
    /// assigned to one.
    pub(super) fn next_group(&self) -> SwimlaneGroup {
        let next = self.group_by.next();
        let is_assigned = self.items.iter().any(|item| item.machine.is_some());
        if next == SwimlaneGroup::Machine && !is_assigned {
            return next.next();
        }
        next
    }
}

/// Read-only item detail overlay, opened with Enter on the selected card, or with two
/// clicks on the card when its column is expanded.
///
/// It holds a snapshot of the item and its events so a background refresh
/// cannot reshuffle the text while it is being read. Pressing the reload key
/// (`r` by default) re-snapshots it in place while keeping the scroll offset.
#[derive(Debug, Clone)]
pub struct ItemDetailView {
    pub item: Item,
    pub events: Vec<ItemEvent>,
    pub scroll: Cell<u16>,
}

/// A rendered board column.
///
/// Archived items are orthogonal to workflow status (they keep their last
/// status while soft-archived), so they get their own bucket instead of a
/// synthetic `Status` variant that would leak into the state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BoardColumn {
    Status(Status),
    Archived,
}

impl BoardColumn {
    /// The one that an item belongs in.
    pub fn of(item: &Item) -> Self {
        if item.archived_at.is_some() {
            BoardColumn::Archived
        } else {
            BoardColumn::Status(item.column())
        }
    }

    /// Where it stands from the left if nobody has set another order.
    pub(super) fn standard_place(self) -> usize {
        match self {
            BoardColumn::Status(status) => status as usize,
            BoardColumn::Archived => usize::MAX,
        }
    }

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

/// Where an item stands in its column, from the top. Only a column that goes by what happens to
/// its items has such places.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    Ready(ReadyPlace),
    /// In Progress or Blocked.
    Lasting(LastingPlace),
    Review(ReviewPlace),
}

/// Where an item stands in the Ready column: what needs the human first, then the rest in the
/// order in which the items start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReadyPlace {
    /// It does not start without the human, because its last start has failed. That took it out
    /// of the Start Queue, so the human decides about the order here, too.
    YourTurn,
    /// Its agent is being started, on this computer or at another Machine.
    Starting,
    /// In the Start Queue, and it waits for nothing but room.
    WaitsForRoom {
        /// How many others are before it that do so too, as its card says.
        ahead: u32,
        /// Its number in the queue: the items for each Machine are counted on their own.
        number: usize,
    },
    /// In the Start Queue with this number, but it also waits for other items or for a Machine.
    WaitsForMore(usize),
    /// Not in the Start Queue. The human decides about the order.
    NotQueued,
}

/// Where an item stands in the columns In Progress and Blocked. The one that came first is on
/// top.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LastingPlace {
    /// It does not go on without the human.
    YourTurn(Timestamp),
    Since(Timestamp),
}

/// Where an item stands in the Review column: in the order in which the items are dealt with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReviewPlace {
    /// Its Finalizer is at work or being started. The board merges one item at a time.
    Merging,
    /// This board has just set out to have it merged, which the database does not say yet.
    /// It may have to queue behind the one that is being merged.
    AboutToMerge,
    /// It does not go on without the human.
    YourTurn,
    /// In the Merge Queue, with this many items before it.
    Queued(u32),
    /// Its checks and its review have gone on since then.
    Reviewing(Timestamp),
    Rest,
}

/// Why there is no card on the board, if there is something to say about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoCards {
    /// The board is new.
    NoItems,
    /// It is that of another Machine, and there is no copy of it here yet.
    NoCopy,
    /// The filter hides all that the columns have.
    Filtered,
}

/// How far a column is scrolled, always by whole cards. Only drawing knows how
/// tall they are, so it decides, and keeps this for the next frame and the mouse.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ColumnScroll {
    /// The row of the first card on the screen.
    pub top: usize,
    /// How many cards the column had then, and the room for them.
    pub cards: usize,
    pub size: Size,
}

/// How long something has lasted, in the largest unit of which it is at least one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lasted {
    /// Only [`Self::since_contact`] is that exact.
    Seconds(i64),
    Minutes(i64),
    Hours(i64),
    Days(i64),
}

impl Lasted {
    fn between(since: Timestamp, now: Timestamp) -> Self {
        Self::of(now.duration_since(since))
    }

    pub fn of(lasted: SignedDuration) -> Self {
        // The clock may have been set back.
        match lasted.as_mins().max(0) {
            minutes @ ..60 => Self::Minutes(minutes),
            minutes @ 60..1440 => Self::Hours(minutes / 60),
            minutes => Self::Days(minutes / 1440),
        }
    }

    /// For how long a Machine or the Hub has been away: in the first minute, `0m` would look as if
    /// it was not.
    pub fn since_contact(lasted: SignedDuration) -> Self {
        match lasted.as_secs().max(0) {
            seconds @ ..60 => Self::Seconds(seconds),
            _ => Self::of(lasted),
        }
    }
}

/// What the header says about the copy that a board of another Machine is shown from.
#[derive(Debug, Clone)]
pub struct JoinedView {
    pub main_machine: String,
    /// When the copy on the screen was made. `None` if there is none yet.
    pub made_at: Option<Timestamp>,
    /// Why there is no newer one, or none.
    pub trouble: Option<CopyTrouble>,
    /// How the Live Connection is that gets them.
    pub live: LiveStatus,
    /// Whether the Background Timer runs, which does so once a minute without that.
    pub timer_runs: bool,
    /// The connection of this computer. [`BoardView::hub`] is that of the Main Machine.
    pub hub: Option<HubLink>,
    /// Whether the Main Machine changes the board when this computer asks for it.
    pub may_change: MayChange,
}

/// What a card in an expanded column shows in addition to what every card of its column
/// shows. Built when the board is read, so that drawing only reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CardMore {
    /// The first paragraph of the description without Markdown marks.
    pub description: Option<String>,
    /// The labels, joined for one row.
    pub labels: Option<String>,
    /// The keys of the items that it waits for, joined for one row.
    pub waits_for: Option<String>,
    /// The step that the agent is doing now and how many steps there are, while one is
    /// left to do.
    pub step: Option<(u32, u32)>,
    /// How many acceptance criteria are met, such as `2/3`.
    pub acceptance: Option<String>,
    /// Why an item in Blocked is blocked.
    pub blocked: Option<BlockedReason>,
    /// The first paragraph of the Completion Report without Markdown marks.
    pub report: Option<String>,
    /// The first paragraph of the Reviewer's note without Markdown marks.
    pub review: Option<String>,
    /// The first line of the latest Rework's reason.
    pub rework: Option<String>,
}

/// The reason why an item is Blocked, as the last event that blocked it says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedReason {
    /// The kind of the event, by which the program's own notes are shown in the language of
    /// the TUI.
    pub kind: Option<EventKind>,
    /// The note without Markdown marks.
    pub note: String,
}

#[derive(Debug, Default)]
pub struct BoardView {
    pub board_name: String,
    /// The board has been deleted while it was open here. Nothing of it is left in this
    /// view, and nothing is read or written for it any more.
    pub is_deleted: bool,
    /// It was that of another Machine, and this computer had none of its own there.
    pub was_joined: bool,
    /// Set if this is the board of another Machine, which can only be looked at here.
    pub joined: Option<JoinedView>,
    /// Active Product Goal text, shown in the header.
    pub product_goal: Option<String>,
    pub sprint: Option<Sprint>,
    /// Of the sprint on screen, see [`Self::viewed_sprint`]. All of its items count,
    /// whatever the filter hides.
    pub progress: Option<SprintProgress>,
    pub items: Vec<Item>,
    /// The board has never had an item. `items` is also empty if the view lacks those
    /// that there are.
    pub no_items: bool,
    /// Per-item event cache; holds the selected item (and items selected
    /// since the last reload), not the whole board history.
    pub events: HashMap<i64, Vec<ItemEvent>>,
    /// How the agent of an item is doing, per item id. Only those that have an agent in
    /// this Herdr session have it, see [`agent_statuses`](crate::service::agent_statuses).
    pub agent_status: HashMap<i64, String>,
    /// Of what kind the agents and the Reviewers of the items are, also once they are gone.
    pub agent_kinds: AgentKinds,
    /// Since when an item has had its status, per item id. Only those that are In
    /// Progress, Blocked or in Review have it; see [`Self::lasted`].
    pub status_since: HashMap<i64, Timestamp>,
    /// From the first In Progress to completion for each Done item, per item id; see
    /// [`Self::cycle_time`].
    pub cycle_times: HashMap<i64, CycleTime>,
    /// What the times on the screen are counted up to, see [`Self::advance_to`].
    pub now: Timestamp,
    /// Latest review round per item id, shown on Review cards.
    pub reviews: HashMap<i64, ItemReview>,
    /// Latest finalize round per item id, shown while merging/cleaning up.
    pub finalizes: HashMap<i64, ItemFinalize>,
    /// The place in the Start Queue per item id, also while the agent is being started.
    pub queued_starts: HashMap<i64, QueuedStart>,
    /// The ids of these items in the order of the queue.
    pub start_order: Vec<i64>,
    /// The Completion Report from another machine per item id, until the item is in Review
    /// with it.
    pub arrived_reports: HashMap<i64, ArrivedReport>,
    /// The Dispatch per item id, for those that are at another Machine or on their way there.
    pub dispatches: HashMap<i64, Dispatch>,
    /// How far the work on these items has come at other Machines, as far as it is saved here.
    pub elsewhere: HashMap<i64, ProgressElsewhere>,
    /// How many steps of its work the agent of an item says that it has done, and how many there
    /// are, per item id. It has none before the agent has said so in this round of work.
    pub steps: HashMap<i64, Steps>,
    /// Latest check round per item id, open or finished. Only items in Review
    /// have one.
    pub checks: HashMap<i64, CheckRound>,
    /// How many runs of checks come before the one that accepts an item, per item id, while
    /// that waits for its turn in the Check Queue.
    pub acceptances_ahead: HashMap<i64, u32>,
    /// Automatic Review per item id. Only items in Review have one; see
    /// [`Self::auto_review`].
    pub auto_reviews: HashMap<i64, AutoReview>,
    /// How the current work ended per item id, once it did: with a Completion
    /// Report, or only with the agent stopping.
    pub completions: HashMap<i64, Completion>,
    /// How much an item changes per item id, as far as it is known; see [`Self::changes_of`].
    pub changes: HashMap<i64, Changes>,
    /// How an item stands with its checks, its review and its merge, per item id. Only items in
    /// Review have it; see [`Self::progress_bar`].
    pub stages: HashMap<i64, ReviewStages>,
    /// The commit that the work on an item in Review is at, per item id, as far as it is known.
    pub commits: HashMap<i64, String>,
    /// Keys of the items that wait for the human, on the whole board and not only in
    /// the part of it on screen. See [`Self::turns`].
    pub your_turns: HashSet<String>,
    /// Definition of Done state per item id (Review and Done items only).
    pub dod: HashMap<i64, DodStatus>,
    /// What agents left for later on any item of the board, oldest first.
    pub follow_ups: Vec<FollowUp>,
    /// What the human wrote about an item and is not saved, per item id.
    pub unsaved: HashMap<i64, KeptText>,
    /// Unmet Definition of Ready rules per Backlog/Ready item id.
    pub not_ready: HashMap<i64, Vec<Message>>,
    /// Item key -> operation currently being spawned in the background.
    ///
    /// Unlike `reviews`/`finalizes` (which only appear after the worker has
    /// written to SQLite), this is set the moment the user confirms, so the
    /// card and detail overlay show "starting…/reviewing…/finalizing…"
    /// immediately instead of after herdr has booted an agent.
    pub pending: HashMap<String, PendingOperation>,
    /// `blocked item id -> blocker item ids`.
    pub dependencies: HashMap<i64, Vec<i64>>,
    /// The last event that blocked each item of the Blocked column, per item id, read with
    /// the board. Items whose current block has no reason are not among them.
    pub blocked_reasons: HashMap<i64, ItemEvent>,
    /// The latest Rework since each item was last accepted, and how many there were, per
    /// item id, read with the board in one query.
    pub reworks: HashMap<i64, CurrentRework>,
    /// What the cards of an expanded column show in addition, per item id. Built from what
    /// the board has read, so that drawing does not read anything again.
    pub card_more: HashMap<i64, CardMore>,
    /// The Machines that items of the board are assigned to, in this view or not. Their
    /// colours depend on all of them.
    pub machines: BTreeSet<String>,
    /// What the Machines are called on the board, by their names. For the board of another
    /// Machine, its copy says that.
    pub machine_aliases: BTreeMap<String, String>,
    /// The colours that the human has chosen for Machines, by their names, from where the aliases
    /// are. The others have one that depends on [`Self::machines`].
    pub machine_colors: BTreeMap<String, MachineColor>,
    /// The connection of this computer to the Hub, which knows all Machines there are.
    pub hub: Option<HubLink>,
    /// The keys of the items that are being worked on on each Machine, in this view or not.
    pub work_by_machine: BTreeMap<String, Vec<String>>,
    /// The same for those in the Start Queue that wait for nothing but their Machine.
    pub queued_by_machine: BTreeMap<String, Vec<String>>,
    /// Set if the board is shared with those.
    pub shared: Option<SharedBoard>,
    /// Where the items stand in their columns per item id, see [`Self::arrange`].
    pub places: HashMap<i64, Place>,
    pub filter: String,
    pub filter_mode: bool,
    /// The column that the human was in before the filter being typed selected
    /// anything. See [`Self::start_filter`].
    pub filter_home: usize,
    /// The id of the item that the filter being typed would have selected if its text
    /// had never been a key, while another one is selected. See [`Self::edit_filter`].
    pub filter_from: Option<i64>,
    /// Show the Cancelled column (hidden by default).
    pub show_cancelled: bool,
    /// Show the Archived column (hidden by default).
    pub show_archived: bool,
    /// Show the Details panel under the columns (hidden by default).
    pub show_details: bool,
    /// Configured column order; empty means the standard six.
    pub columns: Vec<Status>,
    pub selected_col: usize,
    pub selected_row: usize,
    /// The column that the human has expanded. While one is expanded, the screen shows
    /// only it and its neighbours, and it takes the width of the columns that are hidden.
    /// This belongs to the open board, not to the config: leaving the board lets go of it.
    pub expanded: Option<BoardColumn>,
    /// Which columns have room, see [`Self::fit_columns`].
    pub column_window: Cell<ColumnWindow>,
    /// The item id selected last in each column that the selection has left.
    pub last_selected: HashMap<BoardColumn, i64>,
    pub column_scroll: RefCell<HashMap<BoardColumn, ColumnScroll>>,
    /// The first entry on the screen in the list of each open overlay. Drawing keeps the
    /// selected one in view. Two lists that scroll in their own way have it elsewhere:
    /// [`DependencyPicker::top`] and [`FollowUpsView::scroll`].
    pub list_tops: RefCell<HashMap<Modal, usize>>,
    /// Where the fields of each open form are scrolled to, in rows below their header.
    /// Drawing keeps it in range and moves it so that the field with the keys is visible.
    pub form_scroll: RefCell<HashMap<Modal, u16>>,
    /// The fields of the form on top as the last frame drew them, for the wheel.
    pub form_view: RefCell<Option<FormView>>,
    /// Why a form was not submitted, by the overlay of that form.
    pub form_problems: RefCell<HashMap<Modal, FormProblem>>,
    /// What a click can hit in the last frame.
    pub targets: RefCell<Targets>,
    /// Whether a card glides to another column and is highlighted there, and a light moves over
    /// the progress bar while somebody is at work.
    pub animations: bool,
    /// What moves now, see [`Self::follow_cards`] and [`Self::follow_light`].
    pub motion: RefCell<Motion>,
    /// The terminal reports the mouse, so the help explains it.
    pub mouse: bool,
    /// What can be done now, opened with a click on `⋯` in the last line.
    pub more: Option<More>,
    /// What a click asks before it does what its key does at once.
    pub click_question: Option<ClickQuestion>,
    /// A long text that is being written, over the form that it belongs to.
    pub text_box: Option<TextBox>,
    pub pending_done: Option<String>,
    /// Why the checks of that item cannot run, or nothing can merge it. The status line, which
    /// says it once the human has accepted, has no room for the command that helps.
    pub done_obstacle: Option<String>,
    /// Lines scrolled down in the Done dialog. Only drawing knows how many there
    /// are, so it keeps this in range.
    pub done_scroll: Cell<u16>,
    /// The review or merge that `v` or `d` found under way.
    pub round_dialog: Option<RoundDialog>,
    pub pending_archive: Option<PendingArchive>,
    pub pending_unplan: Option<PendingUnplan>,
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
    /// Every board that is not archived. Those that wait for the human come first.
    pub boards: Vec<ListedBoard>,
    pub board_list: Option<BoardList>,
    pub move_picker: Option<MovePicker>,
    pub batch_move: Option<BatchMovePicker>,
    pub dependency_picker: Option<DependencyPicker>,
    pub machine_picker: Option<MachinePicker>,
    pub machine_form: Option<MachineForm>,
    pub away: Option<AwayDialog>,
    pub take_back: Option<TakeBackDialog>,
    /// What is merged and not pushed yet, as far as this computer knows it.
    pub unpushed: Unpushed,
    /// The last push that was confirmed here, while it goes on or if it has failed.
    pub push: Option<BoardPush>,
    pub push_dialog: Option<PushDialog>,
    /// Item keys marked with Space for batch actions.
    pub marked: HashSet<String>,
    pub start_form: Option<StartForm>,
    pub link_form: Option<LinkForm>,
    pub prompt_preview: Option<PromptPreview>,
    /// What the human and somebody else have changed in the same item of a Joined Board.
    pub conflict: Option<ConflictDialog>,
    /// Read-only details of the selected item, opened with Enter or a double click on its
    /// card in the expanded column.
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
    /// The list of Follow-ups; `None` when it is closed.
    pub follow_up_list: Option<FollowUpsView>,
    /// What to hold now that a sprint has closed.
    pub event_prompt: Option<SprintEventPrompt>,
    /// Esc was the last key, and the next one discards what was entered in the
    /// overlay on top. See [`Self::has_unsaved_input`].
    pub asks_to_discard: bool,
    /// Burndown overlay; `None` when it is closed.
    pub burndown: Option<BurndownView>,
    /// Cumulative flow overlay; `None` when it is closed.
    pub cfd: Option<CfdView>,
    /// Flow overlay; `None` when it is closed.
    pub flow: Option<FlowView>,
    /// Swimlane overlay; `None` when it is closed.
    pub swimlane: Option<SwimlaneView>,
    /// Full key-binding reference overlay, opened with `?`.
    pub help_open: bool,
    /// Vertical offset of the help overlay, in rendered lines. Drawing keeps it in
    /// range.
    pub help_scroll: Cell<u16>,
    /// What the last action came to; empty from the next key on. A reload
    /// leaves it alone.
    pub status: StatusText,
    /// Whether `status` is an error, so the header can colour it.
    pub status_is_error: bool,
    /// What the last reload has to say: its problems, or else the columns over
    /// their WIP limit.
    pub notice: StatusText,
    pub notice_is_error: bool,
    /// What in `[keys]` has no effect. It is only a warning: the rest of the config counts.
    pub ignored_keys: StatusText,
    /// The plugin was updated while this board was open, which still runs the
    /// version before.
    pub new_version: bool,
    pub keymap: Keymap,
    pub herdr_version: String,
    /// Vertical offset of the Details panel, in rendered lines. Drawing keeps it
    /// in range.
    pub details_scroll: Cell<u16>,
    /// Item whose details the scroll offset belongs to; resets scroll on change.
    pub details_key: Option<String>,
}

/// An overlay that takes over the keyboard while open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Modal {
    /// See [`More`].
    More,
    ClickQuestion,
    TextBox,
    PlannerPreview,
    Planner,
    Help,
    Burndown,
    Cfd,
    Flow,
    Swimlane,
    SprintReview,
    Retro,
    FollowUps,
    Standup,
    ItemDetail,
    PendingDone,
    Round,
    PendingArchive,
    PendingUnplan,
    PromptPreview,
    PendingUnlink,
    EditConflict,
    BatchMove,
    MovePicker,
    Dependencies,
    Dropdown,
    MachineForm,
    Away,
    Machines,
    TakeBack,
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
    Boards,
    Push,
    EventPrompt,
    /// In place of a board that has been deleted. It cannot be closed.
    Deleted,
}

impl Modal {
    /// Whether this overlay is a form whose reason for not submitting is shown inside it.
    pub fn is_form(self) -> bool {
        matches!(
            self,
            Modal::NewItem
                | Modal::RenameForm
                | Modal::StartForm
                | Modal::LinkForm
                | Modal::ReworkForm
                | Modal::SprintForm
                | Modal::SprintEditForm
                | Modal::MachineForm
                | Modal::NoteForm
                | Modal::PromptForm
        )
    }
}

impl BoardView {
    /// The alias of the Machine `name`, if it has one.
    pub fn machine_alias(&self, name: &str) -> Option<&str> {
        self.machine_aliases.get(name).map(String::as_str)
    }

    /// How the Machine `name` is shown to the human: its alias if it has one, otherwise its name.
    pub fn display_name<'a>(&'a self, name: &'a str) -> &'a str {
        crate::domain::machine_display_name(name, self.machine_alias(name))
    }

    /// The alias and the real name in parentheses, for the details and the list of Machines.
    pub fn display_name_with_name(&self, name: &str) -> String {
        match self.machine_alias(name) {
            Some(alias) => format!("{alias} ({name})"),
            None => name.to_string(),
        }
    }

    /// Take what belongs to the window and not to a board from the view that was in it
    /// before.
    pub(super) fn take_window_from(&mut self, before: &Self) {
        self.keymap = before.keymap.clone();
        self.columns = before.columns.clone();
        self.show_details = before.show_details;
        self.mouse = before.mouse;
        self.animations = before.animations;
        self.new_version = before.new_version;
        self.herdr_version = before.herdr_version.clone();
    }

    /// Every open overlay, topmost first. This one order decides which
    /// overlay receives keys (`App::handle_key`), whether the board is
    /// covered (`App::has_modal`) and the drawing order (`ui::draw` paints
    /// it bottom-up), so what is on top is always what the keys go to.
    pub fn open_modals(&self) -> Vec<Modal> {
        let open = [
            // Both are about what is in the overlay below them.
            (self.more.is_some(), Modal::More),
            (self.click_question.is_some(), Modal::ClickQuestion),
            // Over the form that its text belongs to.
            (self.text_box.is_some(), Modal::TextBox),
            (
                self.planner_open && self.planner_preview.is_some(),
                Modal::PlannerPreview,
            ),
            (self.planner_open, Modal::Planner),
            (self.help_open, Modal::Help),
            (self.burndown.is_some(), Modal::Burndown),
            (self.cfd.is_some(), Modal::Cfd),
            (self.flow.is_some(), Modal::Flow),
            (self.swimlane.is_some(), Modal::Swimlane),
            (self.sprint_review.is_some(), Modal::SprintReview),
            (self.retro.is_some(), Modal::Retro),
            (self.follow_up_list.is_some(), Modal::FollowUps),
            (self.standup.is_some(), Modal::Standup),
            (self.item_detail.is_some(), Modal::ItemDetail),
            (self.pending_done.is_some(), Modal::PendingDone),
            (self.round_dialog.is_some(), Modal::Round),
            (self.pending_archive.is_some(), Modal::PendingArchive),
            (self.pending_unplan.is_some(), Modal::PendingUnplan),
            (self.prompt_preview.is_some(), Modal::PromptPreview),
            (self.pending_unlink.is_some(), Modal::PendingUnlink),
            (self.conflict.is_some(), Modal::EditConflict),
            (self.batch_move.is_some(), Modal::BatchMove),
            (self.move_picker.is_some(), Modal::MovePicker),
            (self.dependency_picker.is_some(), Modal::Dependencies),
            // The dropdown sits above every form so its keys are captured
            // while a form (new item, start or machine) is open behind it.
            (self.dropdown.is_some(), Modal::Dropdown),
            // Both are opened from the next two.
            (self.machine_form.is_some(), Modal::MachineForm),
            (self.away.is_some(), Modal::Away),
            (self.machine_picker.is_some(), Modal::Machines),
            (self.take_back.is_some(), Modal::TakeBack),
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
            (self.board_list.is_some(), Modal::Boards),
            (self.push_dialog.is_some(), Modal::Push),
            // A sprint can also close by itself, so this waits below whatever
            // the human is doing.
            (self.event_prompt.is_some(), Modal::EventPrompt),
            (self.is_deleted, Modal::Deleted),
        ];
        open.into_iter()
            .filter_map(|(is_open, modal)| is_open.then_some(modal))
            .collect()
    }

    /// The overlay that currently owns the keyboard.
    pub fn active_modal(&self) -> Option<Modal> {
        self.open_modals().into_iter().next()
    }

    /// What to say about the form of `modal` while the Main Machine of a Joined Board has not
    /// answered what was sent from it. Until then, nobody can change what is in there.
    pub fn form_waits(&self, modal: Modal) -> Option<&StatusText> {
        let key = match modal {
            // An edit is sent off when its form has closed.
            Modal::NewItem if self.is_editing() => return None,
            Modal::NewItem => NEW_ITEM,
            Modal::ReworkForm => &self.rework_form.as_ref()?.item_key,
            _ => return None,
        };
        let sent = self.pending.get(key)?.sent.as_ref()?;
        Some(&sent.what)
    }

    /// Whether the form for a new item is open, but for an item that is there already.
    pub(super) fn is_editing(&self) -> bool {
        let form = self.new_item.as_ref();
        form.is_some_and(|form| form.edits.is_some())
    }

    /// The form for a new item, if it is open and really for one.
    pub(super) fn form_of_new_item(&mut self) -> Option<&mut NewItemForm> {
        self.new_item.as_mut().filter(|form| form.edits.is_none())
    }

    /// Whether closing the input on top would lose something that the human has
    /// entered there: it differs from what the form was opened with.
    pub fn has_unsaved_input(&self) -> bool {
        match self.active_modal() {
            // It is kept until there is an answer.
            Some(modal) if self.form_waits(modal).is_some() => false,
            Some(Modal::TextBox) => self.text_box.as_ref().is_some_and(TextBox::is_changed),
            Some(Modal::Planner) => !self.planner.input.is_empty(),
            Some(Modal::SprintReview) => {
                let review = self.sprint_review.as_ref();
                let feedback = review.and_then(|review| review.feedback_input.as_ref());
                feedback.is_some_and(|feedback| !feedback.is_empty())
            }
            Some(Modal::LinkForm) => self.link_form.as_ref().is_some_and(LinkForm::is_changed),
            Some(Modal::ReworkForm) => self
                .rework_form
                .as_ref()
                .is_some_and(ReworkForm::is_changed),
            Some(Modal::PromptForm) => self
                .prompt_form
                .as_ref()
                .is_some_and(PromptForm::is_changed),
            Some(Modal::NoteForm) => self.note_form.as_ref().is_some_and(NoteForm::is_changed),
            Some(Modal::Machines) => {
                let picker = self.machine_picker.as_ref();
                picker.is_some_and(|picker| !picker.input.is_empty())
            }
            Some(Modal::MachineForm) => self
                .machine_form
                .as_ref()
                .is_some_and(MachineForm::is_changed),
            Some(Modal::RenameForm) => self
                .rename_form
                .as_ref()
                .is_some_and(RenameForm::is_changed),
            Some(Modal::NewItem) => self.new_item.as_ref().is_some_and(NewItemForm::is_changed),
            Some(Modal::SprintForm) => self
                .sprint_form
                .as_ref()
                .is_some_and(SprintForm::is_changed),
            Some(Modal::SprintEditForm) => self
                .sprint_edit_form
                .as_ref()
                .is_some_and(SprintEditForm::is_changed),
            // The rest has no input, or only a filter. A test goes through all overlays
            // that take text.
            _ => false,
        }
    }

    /// Lines of output that the details panel shows for a failed check; the
    /// overlay has all.
    pub const FAILURE_LINES: usize = 10;

    /// Show an informational status line (default colour).
    pub fn info(&mut self, text: StatusText) {
        self.set_status(text, false);
    }

    /// Show an error status line (rendered in a warning colour).
    pub fn error(&mut self, text: StatusText) {
        self.set_status(text, true);
    }

    pub(super) fn set_status(&mut self, text: StatusText, is_error: bool) {
        self.status = text;
        self.status_is_error = is_error;
    }

    pub(super) fn clear_status(&mut self) {
        self.set_status(StatusText::default(), false);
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

    /// Whether the key of `action` does anything on this board. If it is that of another Machine,
    /// most things can only be done there.
    pub fn offers(&self, action: KeyAction) -> bool {
        self.joined.as_ref().is_none_or(|joined| {
            action.only_shows() || joined.may_change == MayChange::Yes && action.can_be_asked_for()
        })
    }

    /// The board of another Machine can only be looked at, unless that one lets this computer
    /// change it. So can a closed sprint, whose history cannot be rewritten.
    pub fn read_only(&self) -> bool {
        let joined = self.joined.as_ref();
        if joined.is_some_and(|joined| joined.may_change != MayChange::Yes) {
            return true;
        }
        match self.sprint_view {
            SprintView::Sprint(_) => self
                .viewed_sprint()
                .is_none_or(|sprint| sprint.state.is_finished()),
            SprintView::CurrentWork | SprintView::All => false,
        }
    }

    /// Whether the board shows a sprint that is over, chosen from the sprint history.
    /// Going back one layer from it returns to the Current work.
    pub fn viewing_closed_sprint(&self) -> bool {
        matches!(self.sprint_view, SprintView::Sprint(_))
            && self
                .viewed_sprint()
                .is_none_or(|sprint| sprint.state.is_finished())
    }

    /// Whether an item depends on the other one directly.
    pub fn depends_on(&self, item_id: i64, blocker_id: i64) -> bool {
        let blockers = self.dependencies.get(&item_id);
        blockers.is_some_and(|blockers| blockers.contains(&blocker_id))
    }

    /// The review round of an item, unless Automatic Review has given up on it:
    /// that needs the human then, and says so itself.
    pub fn review(&self, item_id: i64) -> Option<&ItemReview> {
        let given_up = |round: &ItemReview| {
            let review = self.auto_reviews.get(&item_id);
            review.is_some_and(|review| review.gave_up_on(round))
        };
        self.reviews.get(&item_id).filter(|round| !given_up(round))
    }

    /// The finalize round of an item, unless its Finalizer has stopped: see
    /// [`Self::stopped_finalize`].
    pub fn finalize(&self, item_id: i64) -> Option<&ItemFinalize> {
        let finalize = self.finalizes.get(&item_id);
        finalize.filter(|round| !round.has_stopped())
    }

    /// The finalize round of an item that needs the human, because its Finalizer has
    /// stopped without a result. It does not need one who is at it.
    pub fn stopped_finalize(&self, item: &Item) -> Option<&ItemFinalize> {
        let finalize = self.finalizes.get(&item.id);
        finalize.filter(|round| round.has_stopped() && !self.pending.contains_key(&item.key))
    }

    /// The Dispatch of a Ready item, for as long as nobody knows whether its agent has started.
    pub fn starting_elsewhere(&self, item: &Item) -> Option<&Dispatch> {
        let dispatch = self.dispatches.get(&item.id);
        dispatch.filter(|dispatch| dispatch.is_starting())
    }

    /// How much an item in Review changes. They are counted in the background, so the item may
    /// have left the column since.
    pub fn changes_of(&self, item: &Item) -> Option<&Changes> {
        self.changes.get(&item.id).filter(|_| item.is_in_review())
    }

    /// The bar on the card of an item, in the columns that have one.
    pub fn progress_bar(&self, item: &Item) -> Option<ProgressBar> {
        let steps = self.steps.get(&item.id).copied();
        ProgressBar::of(item, steps, self.stages.get(&item.id), self.commit(item.id))
    }

    /// See [`Self::commits`].
    pub fn commit(&self, item_id: i64) -> Option<&str> {
        self.commits.get(&item_id).map(String::as_str)
    }

    /// The Automatic Review of an item, while it says more than the checks and
    /// the review that belong to it, or the place of an accepted item in the Merge Queue.
    /// It does not need a human who is at it.
    pub fn auto_review(&self, item: &Item) -> Option<&AutoReview> {
        let is_queued = self.finalize(item.id).is_some_and(ItemFinalize::is_queued);
        self.auto_reviews.get(&item.id).filter(|review| {
            review.needs_process() && !is_queued
                || review.step == AutoReviewStep::Stopped && !self.pending.contains_key(&item.key)
        })
    }

    /// When the review of an item was requested that is under way.
    fn review_requested_at(&self, item_id: i64) -> Option<&String> {
        let review = self.review(item_id);
        let review = review.filter(|round| round.state == ReviewState::Pending);
        review.map(|round| &round.requested_at)
    }

    /// When the checks of an item were requested that are under way.
    fn checks_requested_at(&self, item_id: i64) -> Option<&String> {
        let checks = self.checks.get(&item_id);
        let checks =
            checks.filter(|round| matches!(round.state, CheckState::Pending | CheckState::Running));
        checks.map(|round| &round.requested_at)
    }

    /// How many runs of checks come before that of an item, if that waits for its turn, here or at
    /// the Machine that the item is at.
    pub fn checks_ahead(&self, item_id: i64) -> Option<u32> {
        let round = self.checks.get(&item_id).and_then(|round| round.ahead);
        round
            .or_else(|| self.acceptances_ahead.get(&item_id).copied())
            .or_else(|| self.checks_elsewhere(item_id)?.ahead())
    }

    /// The checks of an item that are under way at another Machine.
    pub fn checks_elsewhere(&self, item_id: i64) -> Option<OpenCheck> {
        self.dispatches.get(&item_id)?.check
    }

    /// What the human has to know about the checks of an item before they accept it, if these
    /// run or wait for their turn.
    pub fn open_checks(&self, item_id: i64) -> Option<&'static str> {
        let round = self.checks.get(&item_id)?;
        if round.ahead.is_some() {
            Some("the checks are waiting for their turn; accept once they are done")
        } else if round.state == CheckState::Running {
            Some("the checks are running; accept once they are done")
        } else {
            None
        }
    }

    /// Since when one of the agents of an item is Waiting for Approval in Review.
    fn waiting_since(&self, item: &Item) -> Option<Timestamp> {
        item.agent_wait()?.since.parse().ok()
    }

    /// Since when the current step of an item goes on: the wait for an answer to one of its
    /// agents, the merge or the wait for it, the review or the checks that are under way, or
    /// else its status.
    fn step_since(&self, item: &Item) -> Option<Timestamp> {
        let item_id = item.id;
        let status_since = *self.status_since.get(&item_id)?;
        if let Some(since) = self.waiting_since(item) {
            return Some(since);
        }
        let finalize = self.finalize(item_id).filter(|round| round.is_open());
        let requested_at = finalize
            .map(|round| &round.requested_at)
            .or_else(|| self.review_requested_at(item_id))
            .or_else(|| self.checks_requested_at(item_id));
        let step_since = requested_at.and_then(|at| at.parse().ok());
        Some(step_since.unwrap_or(status_since))
    }

    /// Since when an item has been checked and reviewed, if it is now. The checks before the
    /// review count, so that an item does not change places when its Reviewer begins.
    fn reviewed_since(&self, item: &Item) -> Option<Timestamp> {
        let automatic = self.auto_reviews.get(&item.id);
        let automatic = automatic.filter(|review| review.is_under_way());
        let since = [
            automatic.map(|review| &review.requested_at),
            self.review_requested_at(item.id),
            self.checks_requested_at(item.id),
        ];
        let since = since.into_iter().flatten().filter_map(|at| at.parse().ok());
        // It has only just been asked for, and is the last to have begun.
        let asked = self.pending.get(&item.key);
        let asked = asked.filter(|operation| operation.kind == SpawnKind::Review);
        since.min().or(asked.map(|_| Timestamp::MAX))
    }

    /// Where an item in Review belongs now.
    fn review_place(&self, item: &Item) -> ReviewPlace {
        // One whose agent is Waiting for Approval is not in this column.
        let needs_human = self.your_turns.contains(&item.key);
        let merge = self.finalize(item.id).filter(|round| round.is_open());
        if let Some(round) = merge.filter(|_| !needs_human) {
            return match round.ahead.filter(|_| !round.is_starting()) {
                Some(ahead) => ReviewPlace::Queued(ahead),
                None => ReviewPlace::Merging,
            };
        }
        match self.pending.get(&item.key).map(|operation| operation.kind) {
            Some(SpawnKind::Finalize) => return ReviewPlace::AboutToMerge,
            Some(SpawnKind::Review) => {}
            // Also while the human returns it or writes to its agent, although it is not
            // among `turns` then. It would take the selection to the end of the column and
            // back, and leave the top out of sight.
            _ if needs_human => return ReviewPlace::YourTurn,
            _ => {}
        }
        let since = self.reviewed_since(item);
        since.map_or(ReviewPlace::Rest, ReviewPlace::Reviewing)
    }

    /// Where an item in Ready belongs now.
    fn ready_place(&self, item: &Item) -> ReadyPlace {
        let pending = self.pending.get(&item.key).map(|operation| operation.kind);
        let queued = self.queued_starts.get(&item.id);
        if matches!(pending, Some(SpawnKind::Start | SpawnKind::Dispatch))
            || self.starting_elsewhere(item).is_some()
            || queued.is_some_and(QueuedStart::is_starting)
        {
            return ReadyPlace::Starting;
        }
        // Not `turns`, for the same reason as in Review.
        if self.your_turns.contains(&item.key) {
            return ReadyPlace::YourTurn;
        }
        let Some(queued) = queued else {
            return ReadyPlace::NotQueued;
        };
        let number = self.start_order.iter().position(|id| *id == item.id);
        let number = number.unwrap_or(usize::MAX);
        // One that a Machine has room for is about to go there.
        if queued.waits_for_room() || queued.next_machine().is_some() {
            let ahead = queued.ahead;
            return ReadyPlace::WaitsForRoom { ahead, number };
        }
        ReadyPlace::WaitsForMore(number)
    }

    /// Where an item that is In Progress or Blocked belongs now.
    fn lasting_place(&self, item: &Item) -> LastingPlace {
        // Without a time it has only just come, and that has not been read yet.
        let since = self.status_since.get(&item.id).copied();
        let since = self.waiting_since(item).or(since);
        let since = since.unwrap_or(Timestamp::MAX);
        // Not `turns`, for the same reason as in Review.
        if self.your_turns.contains(&item.key) {
            LastingPlace::YourTurn(since)
        } else {
            LastingPlace::Since(since)
        }
    }

    /// Where an item belongs now, if its column has places.
    fn place(&self, item: &Item) -> Option<Place> {
        Some(match item.column() {
            Status::Ready => Place::Ready(self.ready_place(item)),
            Status::InProgress | Status::Blocked => Place::Lasting(self.lasting_place(item)),
            Status::Review => Place::Review(self.review_place(item)),
            Status::Backlog | Status::Done | Status::Cancelled => return None,
        })
    }

    fn find_places(&self) -> HashMap<i64, Place> {
        let items = self.items.iter().filter(|item| item.archived_at.is_none());
        let places = items.filter_map(|item| Some((item.id, self.place(item)?)));
        places.collect()
    }

    /// Bring the columns into the order that follows from what happens to their items now.
    ///
    /// Everything that depends on the order takes it from [`Self::items_of`], and it stays
    /// the same until this or [`Self::refresh_items`] is called. If it followed at once what
    /// a worker or a key changes, the selected row would be that of another item.
    pub fn arrange(&mut self) {
        if self.places != self.find_places() {
            self.keep_places(|_| {});
        }
    }

    /// For how long the current step of an item has gone on. `None` if it is not In
    /// Progress, Blocked or in Review.
    pub fn lasted(&self, item: &Item) -> Option<Lasted> {
        let since = self.step_since(item)?;
        Some(Lasted::between(since, self.now))
    }

    /// How long a Done item took, from its first In Progress to completion. `None` if it
    /// was never In Progress or has no completion, and for Cancelled and Archived items.
    pub fn cycle_time(&self, item: &Item) -> Option<CycleTime> {
        if item.archived_at.is_some() || item.column() != Status::Done {
            return None;
        }
        self.cycle_times.get(&item.id).copied()
    }

    /// Let the time on the board go on to `now`. Returns whether that changes what is
    /// on the screen. Dates only change there with the next reload.
    pub fn advance_to(&mut self, now: Timestamp) -> bool {
        let before = std::mem::replace(&mut self.now, now);
        self.motion.get_mut().goes_on(before, now)
            // A step of the Preparation shows its seconds.
            || self.pending.values().any(|pending| pending.step.is_some())
            || self.joined.as_ref().is_some_and(|joined| {
                joined_label(self, joined, before) != joined_label(self, joined, now)
            })
            || self.hub.as_ref().is_some_and(|hub| {
                let shown = |at| {
                    let machines = hub.machines.iter();
                    let presence = |machine: &Machine| match hub.presence(&machine.name, at) {
                        Presence::Offline(lasted) => {
                            (Presence::Unknown, Some(Lasted::since_contact(lasted)))
                        }
                        presence => (presence, None),
                    };
                    let is_late = |machine: &Machine| hub.late_since(&machine.name, at).is_some();
                    machines
                        .map(|machine| (presence(machine), is_late(machine)))
                        .collect::<Vec<_>>()
                };
                shown(before) != shown(now)
            })
            || self.items.iter().any(|item| {
                let since = self.step_since(item);
                since.is_some_and(|since| {
                    Lasted::between(since, before) != Lasted::between(since, now)
                })
            })
    }

    /// Keys of the items that are the human's turn. One that they are at does not
    /// need them, as in [`Self::auto_review`].
    pub fn turns(&self) -> impl Iterator<Item = &String> {
        let turns = self.your_turns.iter();
        turns.filter(|key| !self.pending.contains_key(*key))
    }

    /// How many items wait for the human on the other boards.
    pub fn turns_elsewhere(&self) -> usize {
        // The copies of joined boards are only kept up to date while they are open, so
        // what waited there may be long done.
        let others = self.boards.iter().filter(|board| !board.is_open);
        let others = others.filter(|board| board.overview.joined.is_none());
        others.map(ListedBoard::turns).sum()
    }

    /// The selected one in the list of boards. If it has just been archived, that is
    /// the first one.
    pub fn selected_board(&self) -> Option<&ListedBoard> {
        let selected = self.board_list.as_ref()?.selected;
        let mut boards = self.boards.iter();
        let board = boards.find(|board| board.id() == selected);
        board.or(self.boards.first())
    }

    /// The next item after the selected one that is the human's turn: down the
    /// column, then through those to its right, then from the start. That is the
    /// selected one again if there is no other. The filter does not matter; an item
    /// without a column on screen is left out.
    pub fn next_turn(&self) -> Option<&Item> {
        let columns = self.columns();
        let before = columns.iter().take(self.selected_col);
        let mut passed: usize = before.map(|column| self.items_of(*column).len()).sum();
        let items: Vec<&Item> = columns
            .iter()
            .flat_map(|column| self.items_of(*column))
            .collect();
        if let Some(selected) = self.selected_item() {
            let at = items.iter().position(|item| item.id == selected.id);
            passed = at.map_or(passed, |at| at + 1);
        }
        let turns: HashSet<&String> = self.turns().collect();
        let (passed, ahead) = items.split_at(passed);
        let mut in_turn = ahead.iter().chain(passed);
        in_turn.find(|item| turns.contains(&item.key)).copied()
    }

    /// Build what the cards of an expanded column show from the items, their reports, their
    /// reviews, their steps and the reasons of Blocked items. Called when the board is read.
    pub fn refresh_card_more(&mut self) {
        let mut more = HashMap::new();
        for item in &self.items {
            let description = item.description.as_deref().and_then(markdown_excerpt);
            let labels = (!item.labels.is_empty()).then(|| item.labels.join(", "));
            let waits_for = self.open_blockers(item);
            let step = self
                .steps
                .get(&item.id)
                .filter(|steps| steps.done < steps.total)
                .map(|steps| (steps.done + 1, steps.total));
            let acceptance = self.acceptance(item);
            let acceptance = (acceptance.criteria().count() > 0).then(|| acceptance.summary());
            let blocked = self.blocked_reasons.get(&item.id).and_then(|event| {
                let note = markdown_plain(event.note.as_deref()?)?;
                Some(BlockedReason {
                    kind: event.event_kind(),
                    note,
                })
            });
            let report = match self.completions.get(&item.id) {
                Some(Completion::Reported { summary, .. }) => markdown_excerpt(summary),
                _ => None,
            };
            let review = self
                .review(item.id)
                .filter(|review| review.state != ReviewState::Cancelled)
                .and_then(|review| review.note.as_deref())
                .and_then(markdown_excerpt);
            let rework = self.reworks.get(&item.id).and_then(|current| {
                let line = current.latest.reason.trim().lines().next()?.trim();
                (!line.is_empty()).then(|| line.to_string())
            });
            more.insert(
                item.id,
                CardMore {
                    description,
                    labels,
                    waits_for,
                    step,
                    acceptance,
                    blocked,
                    report,
                    review,
                    rework,
                },
            );
        }
        self.card_more = more;
    }

    /// The keys of the unfinished items that `item` waits for, joined for one row.
    fn open_blockers(&self, item: &Item) -> Option<String> {
        let blockers = self.dependencies.get(&item.id)?;
        let mut keys: Vec<&str> = blockers
            .iter()
            .filter_map(|id| {
                let blocker = self.items.iter().find(|candidate| candidate.id == *id)?;
                let is_open = blocker.archived_at.is_none()
                    && !matches!(blocker.status, Status::Done | Status::Cancelled);
                is_open.then_some(blocker.key.as_str())
            })
            .collect();
        keys.sort_unstable();
        keys.dedup();
        (!keys.is_empty()).then(|| keys.join(", "))
    }

    /// The acceptance criteria of an item with the verdicts of its last review.
    pub fn acceptance(&self, item: &Item) -> Acceptance {
        let review = self.reviews.get(&item.id);
        let verdicts = review.map(|review| review.criteria.as_slice());
        Acceptance::read(item.acceptance.as_deref(), verdicts.unwrap_or_default())
    }

    /// The note to show under an event in the history. The current Completion
    /// Report, the last verdict and the last failed merge have sections of their
    /// own, so they are not repeated.
    pub fn history_note<'a>(&self, event: &'a ItemEvent) -> Option<&'a str> {
        let reported = matches!(
            self.completions.get(&event.item_id),
            Some(Completion::Reported { event_id, .. }) if *event_id == event.id
        );
        let judged = self.review(event.item_id);
        let merged = self.finalize(event.item_id);
        if reported
            || judged.is_some_and(|review| review.is_recorded_in(event))
            || merged.is_some_and(|finalize| finalize.is_recorded_in(event))
        {
            return None;
        }
        visible_event_note(event)
    }

    /// Go back to the top of the details once another item is selected.
    pub fn clamp_details_scroll(&mut self) {
        let key = self.selected_item().map(|item| item.key.clone());
        if self.details_key != key {
            self.details_key = key;
            self.details_scroll.set(0);
        }
    }

    pub fn scroll_details(&mut self, delta: i16) {
        self.clamp_details_scroll();
        scroll_by(&self.details_scroll, delta);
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

    /// Expand the current column, or restore all columns if it is expanded already. A
    /// board with one column has nothing to expand.
    pub fn toggle_expand(&mut self) {
        self.toggle_expand_column(self.selected_col);
    }

    /// Expand `column`, or restore all columns if it is expanded already.
    pub fn toggle_expand_column(&mut self, column: usize) {
        let columns = self.columns();
        if columns.len() <= 1 {
            return;
        }
        let Some(expanded) = columns.get(column).copied() else {
            return;
        };
        if self.expanded == Some(expanded) {
            self.expanded = None;
        } else {
            self.expand_column(column);
        }
    }

    /// Expand the column at `index`. Nothing happens on a board with one column, or for
    /// a column that the board does not have.
    pub fn expand_column(&mut self, index: usize) {
        let columns = self.columns();
        if columns.len() <= 1 {
            return;
        }
        let Some(column) = columns.get(index).copied() else {
            return;
        };
        self.expanded = Some(column);
        self.follow_expanded(column);
    }

    /// Show all columns again.
    pub fn collapse_columns(&mut self) {
        self.expanded = None;
    }

    /// If expanding `column` hides the selected one, the selection goes to it.
    fn follow_expanded(&mut self, column: BoardColumn) {
        let columns = self.columns();
        let Some(at) = columns.iter().position(|other| *other == column) else {
            return;
        };
        if !self.is_shown_beside(self.selected_col, at) {
            self.select_column(at);
        }
    }

    /// Go to the next column on the left or right. While a column is expanded, the one
    /// the selection goes to becomes the expanded one, also when it was hidden until now.
    pub fn move_column(&mut self, step: isize) {
        let len = self.columns().len();
        if len == 0 {
            return;
        }
        let next = self.selected_col.saturating_add_signed(step).min(len - 1);
        if next == self.selected_col {
            return;
        }
        self.select_column(next);
        if self.expanded.is_some() {
            self.expand_column(self.selected_col);
        }
    }

    /// While a column is expanded, the selection is never in a hidden one: if it has got
    /// there, that column becomes the expanded one. If the expanded column is gone, as
    /// when the Cancelled column is hidden, all columns show again.
    fn reveal_selection(&mut self) {
        self.expanded = self.expanded_column();
    }

    /// Toggle the Cancelled column and keep the selection inside the board.
    pub fn toggle_cancelled(&mut self) {
        self.change_columns(|view| view.show_cancelled = !view.show_cancelled);
    }

    /// Toggle the Archived column and keep the selection inside the board.
    pub fn toggle_archived(&mut self) {
        self.change_columns(|view| view.show_archived = !view.show_archived);
    }

    /// Show or hide the Details panel. It always appears scrolled to the top.
    pub fn toggle_details(&mut self) {
        self.show_details = !self.show_details;
        self.details_scroll.set(0);
    }

    /// The selection stays in its column, which may be in another place then. If it
    /// is hidden, the last column gets the selection. A hidden column is forgotten:
    /// it starts at its top when it is shown again.
    fn change_columns(&mut self, change: impl FnOnce(&mut Self)) {
        self.remember_selected();
        let selected = self.columns().get(self.selected_col).copied();
        change(self);
        let columns = self.columns();
        self.last_selected
            .retain(|column, _| columns.contains(column));
        self.column_scroll
            .get_mut()
            .retain(|column, _| columns.contains(column));
        let column = columns.iter().position(|column| Some(*column) == selected);
        self.selected_col = column.unwrap_or(columns.len().saturating_sub(1));
        self.selected_row = self.last_selected_row(self.selected_col);
        self.reveal_selection();
        self.clamp_selection();
        self.clamp_details_scroll();
    }

    /// Show other sprints' items, from the top of the first column. They have to be
    /// loaded next; until then there are none, so that no place on the board before
    /// is carried over.
    pub fn show_sprint_view(&mut self, sprint_view: SprintView) {
        self.sprint_view = sprint_view;
        self.items.clear();
        self.last_selected.clear();
        self.column_scroll.get_mut().clear();
        self.selected_col = 0;
        self.selected_row = 0;
        self.reveal_selection();
        self.details_scroll.set(0);
    }

    /// Replace the items with a newer state of them.
    pub fn refresh_items(&mut self, items: Vec<Item>) {
        self.keep_places(|view| view.items = items);
    }

    /// Change the items or what their order depends on. Each column keeps its place: the
    /// same item stays selected, also when it is in another column now, and the same card
    /// stays the first on the screen.
    fn keep_places(&mut self, change: impl FnOnce(&mut Self)) {
        let ids = |items: Vec<&Item>| -> Vec<i64> { items.iter().map(|item| item.id).collect() };
        let before = self.columns().into_iter().enumerate();
        let before: Vec<_> = before
            .map(|(index, column)| {
                let shown = ids(self.items_in_column(index));
                (column, shown, ids(self.items_of(column)))
            })
            .collect();
        let selected = self.selected_item().map(|item| item.id);
        change(self);
        self.places = self.find_places();

        let shown_now: Vec<Vec<i64>> = (0..before.len())
            .map(|index| ids(self.items_in_column(index)))
            .collect();
        // While a column is expanded, the selection stays on the same item also when it
        // moves to another column; `reveal_selection` then brings its column into sight.
        // Without one, a column keeps its place.
        let followed = selected
            .filter(|_| self.expanded.is_some())
            .and_then(|selected| {
                shown_now.iter().enumerate().find_map(|(index, shown)| {
                    let row = shown.iter().position(|id| *id == selected)?;
                    Some((index, row))
                })
            });
        if let Some((column, row)) = followed {
            self.selected_col = column;
            self.selected_row = row;
        }
        for ((index, (column, shown, all)), shown_now) in
            before.into_iter().enumerate().zip(shown_now)
        {
            if index == self.selected_col && followed.is_none() {
                let row = shown_now.iter().position(|id| Some(*id) == selected);
                self.selected_row =
                    row.unwrap_or_else(|| moved_row(&shown, self.selected_row, &shown_now));
            }
            if let Some(scroll) = self.column_scroll.get_mut().get_mut(&column) {
                scroll.top = moved_row(&shown, scroll.top, &shown_now);
            }
            // An item that only the filter hides is still remembered.
            let all_now = ids(self.items_of(column));
            if let Some(id) = self.last_selected.get(&column).copied()
                && !all_now.contains(&id)
            {
                let row = all.iter().position(|other| *other == id).unwrap_or(0);
                match all_now.get(moved_row(&all, row, &all_now)) {
                    Some(near) => self.last_selected.insert(column, *near),
                    None => self.last_selected.remove(&column),
                };
            }
        }
        self.clamp_selection();
        self.reveal_selection();
        self.clamp_details_scroll();
    }

    pub fn items_in_column(&self, column: usize) -> Vec<&Item> {
        let Some(column) = self.columns().get(column).copied() else {
            return Vec::new();
        };
        let mut items = self.items_of(column);
        items.retain(|item| self.matches_filter(item));
        items
    }

    /// Everything in a column, whatever the filter, in the order that the board shows. That
    /// is the order of the store, by priority and rank, unless the column has one of its
    /// own. Where that makes no difference, the order of the store remains.
    pub(super) fn items_of(&self, column: BoardColumn) -> Vec<&Item> {
        let items = self.items.iter();
        let mut items: Vec<&Item> = items
            .filter(|item| BoardColumn::of(item) == column)
            .collect();
        match column {
            // These are for looking back, so they have the latest on top.
            BoardColumn::Status(Status::Done) => {
                items.sort_by(|left, right| right.completed_at.cmp(&left.completed_at));
            }
            BoardColumn::Archived => {
                items.sort_by(|left, right| right.archived_at.cmp(&left.archived_at));
            }
            BoardColumn::Status(_) => items.sort_by_key(|item| self.places.get(&item.id)),
        }
        items
    }

    /// `None` if there are cards, or if the columns of this view have nothing to show.
    pub fn no_cards(&self) -> Option<NoCards> {
        if self.joined.as_ref().is_some_and(|it| it.made_at.is_none()) {
            return Some(NoCards::NoCopy);
        }
        if self.no_items {
            return Some(NoCards::NoItems);
        }
        let columns = self.columns().into_iter();
        let items: Vec<&Item> = columns.flat_map(|column| self.items_of(column)).collect();
        let is_filtered = !items.is_empty() && !items.iter().any(|item| self.matches_filter(item));
        is_filtered.then_some(NoCards::Filtered)
    }

    /// What the filter looks for.
    fn filter_query(&self) -> String {
        // A pasted line often ends in a line break, which became a blank.
        self.filter.trim().to_ascii_lowercase()
    }

    pub fn matches_filter(&self, item: &Item) -> bool {
        let query = self.filter_query();
        if query.is_empty() {
            return true;
        }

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
            || matches(item.machine.as_deref())
            || item.machine.as_deref().is_some_and(|name| {
                self.machine_alias(name)
                    .is_some_and(|alias| alias.to_ascii_lowercase().contains(&query))
            })
            || item
                .labels
                .iter()
                .any(|label| label.to_ascii_lowercase().contains(&query))
    }

    /// Show all items again. The selected one stays selected, although it is
    /// usually in another row then.
    pub fn clear_filter(&mut self) {
        self.edit_filter(String::clear);
    }

    /// Begin to type a new filter.
    pub fn start_filter(&mut self) {
        self.edit_filter(String::clear);
        self.filter_mode = true;
        self.set_filter_home();
    }

    /// What is selected now is the human's choice, and not only what the filter found
    /// so far. The selection returns to it from a filter that finds nothing.
    fn set_filter_home(&mut self) {
        self.remember_selected();
        self.filter_home = self.selected_col;
        self.filter_from = None;
    }

    /// Change the text of the filter. If it is the key of an item in the view, that item
    /// is selected. Otherwise see [`Self::first_found`]. The columns show what is found
    /// from the top.
    ///
    /// On the way to `S-12` the text is `S-1`, and what is selected in the end must not
    /// depend on that, or else typing and pasting come to different items. So a longer
    /// text goes on from [`Self::filter_from`]. A shorter one keeps what is selected.
    pub fn edit_filter(&mut self, edit: impl FnOnce(&mut String)) {
        let before = self.filter_query();
        let mut selected = self.selected_item().map(|item| item.id);
        edit(&mut self.filter);
        let query = self.filter_query();
        if query == before {
            return;
        }

        if selected.is_none() {
            // The filter before found nothing, so it is what was selected before that.
            let columns = self.columns();
            let column = columns.get(self.selected_col);
            selected = column.and_then(|column| self.last_selected.get(column).copied());
        }
        let typed = self.first_found(self.filter_from.or(selected));
        let is_shorter = before.contains(&query);
        let found = match self.place_of_key(&query) {
            None if is_shorter => self.first_found(selected),
            None => typed,
            place => place,
        };
        // Without a text the human sees every item, and the selected one is the choice.
        self.filter_from = typed
            .filter(|_| found != typed && !query.is_empty())
            .and_then(|(column, row)| Some(self.items_in_column(column).get(row)?.id));

        let nothing = if self.filter_mode {
            (self.filter_home, 0)
        } else {
            (self.selected_col, 0)
        };
        (self.selected_col, self.selected_row) = found.unwrap_or(nothing);
        self.column_scroll.get_mut().clear();
        self.reveal_selection();
        self.clamp_details_scroll();
    }

    /// The column and row of the item with this id if it matches the filter. Otherwise
    /// those of the first match in its column, or else in the first column that has one.
    fn first_found(&self, id: Option<i64>) -> Option<(usize, usize)> {
        let columns = self.columns();
        let is_in = |column: &BoardColumn| {
            let items = self.items_of(*column);
            items.iter().any(|item| Some(item.id) == id)
        };
        let home = columns.iter().position(is_in).unwrap_or(self.selected_col);
        std::iter::once(home)
            .chain(0..columns.len())
            .map(|column| (column, self.items_in_column(column)))
            .find(|(_, items)| !items.is_empty())
            .map(|(column, items)| {
                let row = items.iter().position(|item| Some(item.id) == id);
                (column, row.unwrap_or(0))
            })
    }

    /// The column and row of the item in the view that has this key, in any case. An
    /// item always matches its own key.
    fn place_of_key(&self, key: &str) -> Option<(usize, usize)> {
        (0..self.columns().len()).find_map(|column| {
            let items = self.items_in_column(column);
            let mut keys = items.iter().map(|item| &item.key);
            let row = keys.position(|other| other.eq_ignore_ascii_case(key))?;
            Some((column, row))
        })
    }

    /// Select the card in this row. The column that the selection leaves remembers
    /// its item; see [`Self::select_column`].
    pub fn select(&mut self, column: usize, row: usize) {
        if column != self.selected_col {
            self.remember_selected();
        }
        self.selected_col = column;
        self.selected_row = row;
        self.clamp_selection();
        self.reveal_selection();
        if self.filter_mode {
            self.set_filter_home();
        }
        self.clamp_details_scroll();
    }

    /// Go to a column, to the item that was selected there last.
    pub fn select_column(&mut self, column: usize) {
        if column != self.selected_col && column < self.columns().len() {
            self.select(column, self.last_selected_row(column));
        }
    }

    /// The human points at a column: go to the item that was selected there last. In the
    /// column that is selected already, that is the selected one.
    pub fn choose_column(&mut self, column: usize) {
        let row = if column == self.selected_col {
            self.selected_row
        } else {
            self.last_selected_row(column)
        };
        self.select(column, row);
    }

    /// Go `step` cards down in a column, from the one that is or was selected there, and
    /// not past its ends. Returns whether that selects another card. An empty column has
    /// none, so the selection stays where it is.
    pub fn step_in_column(&mut self, column: usize, step: isize) -> bool {
        let cards = self.items_in_column(column).len();
        if cards == 0 {
            return false;
        }
        let before = (self.selected_col, self.selected_row);
        self.select_column(column);
        let row = self.selected_row.saturating_add_signed(step);
        self.select(column, row.min(cards - 1));
        before != (self.selected_col, self.selected_row)
    }

    /// Without a selected item, the filter hides the whole column, and what was
    /// selected before is still remembered.
    fn remember_selected(&mut self) {
        let column = self.columns().get(self.selected_col).copied();
        let selected = self.selected_item().map(|item| item.id);
        if let (Some(column), Some(id)) = (column, selected) {
            self.last_selected.insert(column, id);
        }
    }

    /// The row of the item selected last in a column, or where it would be while the
    /// filter hides it.
    fn last_selected_row(&self, column: usize) -> usize {
        let Some(column) = self.columns().get(column).copied() else {
            return 0;
        };
        let Some(id) = self.last_selected.get(&column) else {
            return 0;
        };
        let items = self.items_of(column).into_iter();
        let above = items.take_while(|item| item.id != *id);
        above.filter(|item| self.matches_filter(item)).count()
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

/// Where the part of a column that began at `row` begins now. Between the item ids
/// `before` and `after`, items may have come, gone and changed places: the row is
/// that of the item from this part with the fewest items on the wrong side of it.
fn moved_row(before: &[i64], row: usize, after: &[i64]) -> usize {
    // At the top a column stays at the top, where new items are seen.
    if row == 0 {
        return 0;
    }
    let rows: HashMap<i64, usize> = before.iter().copied().zip(0..).collect();
    let was_above = |id: &i64| rows.get(id).map(|old| *old < row);

    let above = after.iter().filter(|id| was_above(id) == Some(true));
    let mut misplaced = above.count();
    let mut best: Option<(usize, usize)> = None;
    let mut end = 0;
    for (index, id) in after.iter().enumerate() {
        match was_above(id) {
            Some(true) => {
                misplaced -= 1;
                end = index + 1;
            }
            Some(false) => {
                if best.is_none_or(|(fewest, _)| misplaced < fewest) {
                    best = Some((misplaced, index));
                }
                misplaced += 1;
            }
            None => {}
        }
    }
    // Without any item of this part, it is what follows the part above.
    let row = best.map_or(end, |(_, index)| index);
    row.min(after.len().saturating_sub(1))
}

/// Notes worth showing under an event in the Details panel.
///
/// Only events where the note carries information are shown: `created` stores
/// the title (duplicates the title line), and an edit that has changed nothing or is from
/// an older version only has a generic marker.
fn visible_event_note(event: &ItemEvent) -> Option<&str> {
    if !matches!(
        event.kind.as_str(),
        "blocked"
            | "unblocked"
            | "agent_sync"
            | "machine_changed"
            | "queued_start_failed"
            | "dispatched"
            | "dispatch_failed"
            | "own_work_kept"
            | "taken_back"
            | "progress_saved"
            | "completion_reported"
            | "sprint_closed"
            | "review_approved"
            | "review_rejected"
            | "review_cancelled"
            | "review_aborted"
            | "auto_accepted"
            | "auto_done_failed"
            | "finalize_failed"
            | "finalize_stopped"
            | "extra_changes"
            | "rework_requested"
            | "auto_rework_requested"
            | "dod_checked"
            | "dod_check_interrupted"
            | "auto_review_stopped"
            | "tab_left_open"
            | "leftovers_ended"
            | "leftovers_kept"
            | "report_not_used"
            | "prompt_not_delivered"
            | "escalated"
            | "edited"
    ) {
        return None;
    }
    event
        .note
        .as_deref()
        .map(str::trim)
        .filter(|note| !note.is_empty() && *note != event_note::FIELDS_UPDATED)
}

/// Move an offset that drawing will bring back into range if it went too far. The
/// board is drawn after every key, so the next one starts from there.
pub(super) fn scroll_by(offset: &Cell<u16>, lines: i16) {
    offset.set(offset.get().saturating_add_signed(lines));
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::Status;
    use crate::tui::app::test_support::*;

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

    /// Items 1 to 9 in Ready and 11 to 13 in Review.
    fn two_columns() -> BoardView {
        let mut view = blocked_view();
        let template = view.items.remove(0);
        let item = |id: i64, status| Item {
            id,
            key: format!("S-{id}"),
            title: format!("item {id}"),
            status,
            ..template.clone()
        };
        view.items = (1..=9).map(|id| item(id, Status::Ready)).collect();
        view.items
            .extend((11..=13).map(|id| item(id, Status::Review)));
        view.selected_col = READY;
        view
    }

    const READY: usize = 1;
    const REVIEW: usize = 4;
    const DONE: usize = 5;

    fn selected_id(view: &BoardView) -> Option<i64> {
        view.selected_item().map(|item| item.id)
    }

    /// Refresh with the same items, except for these, which are done now.
    fn finish(view: &mut BoardView, ids: &[i64]) {
        let mut items = view.items.clone();
        for item in &mut items {
            if ids.contains(&item.id) {
                item.status = Status::Done;
            }
        }
        view.refresh_items(items);
    }

    /// Refresh with the same items, except for these, which are cancelled and no longer
    /// in the view.
    fn leave(view: &mut BoardView, ids: &[i64]) {
        let mut items = view.items.clone();
        for item in &mut items {
            if ids.contains(&item.id) {
                item.status = Status::Cancelled;
            }
        }
        view.refresh_items(items);
    }

    #[test]
    fn a_column_remembers_its_selected_item() {
        let mut view = two_columns();
        view.selected_row = 5;
        view.select_column(REVIEW);
        assert_eq!(selected_id(&view), Some(11), "never been there");
        view.selected_row = 2;
        view.select_column(READY);
        assert_eq!(selected_id(&view), Some(6));

        // It is in another row by the time the selection returns.
        view.select_column(REVIEW);
        assert_eq!(selected_id(&view), Some(13));
        finish(&mut view, &[1, 3]);
        view.select_column(READY);
        assert_eq!((selected_id(&view), view.selected_row), (Some(6), 3));
    }

    #[test]
    fn a_column_whose_selected_item_left_selects_one_near_it() {
        for (left, near) in [
            (vec![6], 7),
            // The rows above have changed, too.
            (vec![1, 2, 3, 6], 7),
            (vec![6, 7, 8], 9),
            (vec![6, 7, 8, 9], 5),
        ] {
            let mut view = two_columns();
            view.selected_row = 5;
            view.select_column(REVIEW);
            finish(&mut view, &left);
            view.select_column(READY);
            assert_eq!(selected_id(&view), Some(near), "{left:?}");

            // The same without going to another column, when the item leaves the view.
            let mut view = two_columns();
            view.selected_row = 5;
            leave(&mut view, &left);
            assert_eq!(selected_id(&view), Some(near), "{left:?}");
        }

        let mut view = two_columns();
        view.select_column(REVIEW);
        finish(&mut view, &[1, 2, 3, 4, 5, 6, 7, 8, 9]);
        view.select_column(READY);
        assert_eq!((selected_id(&view), view.selected_row), (None, 0));
    }

    #[test]
    fn the_selection_follows_its_item_into_another_column_and_expands_it() {
        let mut view = two_columns();
        view.select(READY, 5);
        assert_eq!(selected_id(&view), Some(6));
        // In Progress is expanded; Review is hidden.
        view.toggle_expand_column(2);
        assert_eq!(
            view.expanded_column(),
            Some(BoardColumn::Status(Status::InProgress))
        );
        assert_eq!(view.selected_col, READY);

        // Another process changes the status of the selected item, which stays selected.
        let mut items = view.items.clone();
        for item in &mut items {
            if item.id == 6 {
                item.status = Status::InProgress;
            }
        }
        view.refresh_items(items);
        assert_eq!(selected_id(&view), Some(6));
        assert_eq!(view.selected_col, 2);
        assert_eq!(
            view.expanded_column(),
            Some(BoardColumn::Status(Status::InProgress))
        );

        // Now into Review, which is hidden while In Progress is expanded.
        let mut items = view.items.clone();
        for item in &mut items {
            if item.id == 6 {
                item.status = Status::Review;
            }
        }
        view.refresh_items(items);
        assert_eq!(selected_id(&view), Some(6));
        assert_eq!(view.selected_col, REVIEW);
        let review = view.items_in_column(REVIEW);
        assert_eq!(review.get(view.selected_row).map(|item| item.id), Some(6));
        assert_eq!(
            view.expanded_column(),
            Some(BoardColumn::Status(Status::Review))
        );
        assert!(
            view.visible_columns()
                .iter()
                .any(|(index, _)| *index == REVIEW)
        );
    }

    #[test]
    fn a_column_remembers_an_item_that_the_filter_hides() {
        let mut view = two_columns();
        for item in &mut view.items {
            if [2, 4, 8, 11].contains(&item.id) {
                item.title = "found".to_string();
            }
        }
        view.selected_row = 5;
        view.select_column(REVIEW);
        view.edit_filter(|filter| filter.push_str("found"));
        let items = view.items.clone();
        view.refresh_items(items);
        view.select_column(READY);
        assert_eq!(selected_id(&view), Some(8), "the next one after S-6");

        view.select_column(REVIEW);
        view.clear_filter();
        view.select_column(READY);
        assert_eq!(selected_id(&view), Some(8), "what was selected last");
    }

    #[test]
    fn the_selection_stays_on_its_item_when_a_refresh_moves_it() {
        let mut view = two_columns();
        view.selected_row = 5;
        let mut items = view.items.clone();
        items.swap(5, 1);
        view.refresh_items(items);
        assert_eq!((selected_id(&view), view.selected_row), (Some(6), 1));
    }

    /// The same items, with these done at the given minute.
    fn done_at(view: &BoardView, minutes: &[(i64, u32)]) -> Vec<Item> {
        let mut items = view.items.clone();
        for item in &mut items {
            if let Some((_, minute)) = minutes.iter().find(|(id, _)| *id == item.id) {
                item.status = Status::Done;
                item.completed_at = Some(format!("2026-12-27T10:{minute:02}:00Z"));
            }
        }
        items
    }

    fn ids(view: &BoardView, column: usize) -> Vec<i64> {
        let items = view.items_in_column(column).into_iter();
        items.map(|item| item.id).collect()
    }

    #[test]
    fn only_done_has_what_was_completed_last_on_top() {
        let mut view = two_columns();
        // The store has them in this order, by priority and rank.
        view.items.swap(0, 8);
        view.items = done_at(&view, &[(2, 5), (4, 30), (6, 5), (7, 59), (12, 30)]);
        // As in a board from elsewhere: nobody knows when.
        view.items[2].status = Status::Done;

        assert_eq!(ids(&view, DONE), [7, 4, 12, 2, 6, 3]);
        assert_eq!(ids(&view, READY), [9, 5, 8, 1]);
        assert_eq!(ids(&view, REVIEW), [11, 13]);

        // In any other column the time does not matter.
        for item in &mut view.items {
            if item.status == Status::Done {
                item.status = Status::Cancelled;
            }
        }
        view.toggle_cancelled();
        assert_eq!(ids(&view, 6), [2, 3, 4, 6, 7, 12]);
    }

    #[test]
    fn the_selection_stays_on_its_item_when_others_are_completed() {
        let mut view = two_columns();
        view.items = done_at(&view, &[(2, 10), (4, 20), (6, 30)]);
        view.select(DONE, 1);
        assert_eq!(selected_id(&view), Some(4));

        let items = done_at(&view, &[(8, 40)]);
        view.refresh_items(items);
        assert_eq!(ids(&view, DONE), [8, 6, 4, 2]);
        assert_eq!((selected_id(&view), view.selected_row), (Some(4), 2));

        // Also from the top, and while the selection is in another column.
        view.select(DONE, 0);
        let items = done_at(&view, &[(9, 50)]);
        view.refresh_items(items);
        assert_eq!((selected_id(&view), view.selected_row), (Some(8), 1));
        view.select_column(READY);
        let items = done_at(&view, &[(11, 55)]);
        view.refresh_items(items);
        view.select_column(DONE);
        assert_eq!((selected_id(&view), view.selected_row), (Some(8), 2));
    }

    #[test]
    fn toggling_a_column_keeps_the_selected_item() {
        let mut view = two_columns();
        for item in &mut view.items[9..] {
            item.archived_at = Some(format!("2026-12-{}T00:00:00Z", item.id));
        }
        view.toggle_archived();
        view.select_column(6);
        view.selected_row = 1;
        assert_eq!(selected_id(&view), Some(12));

        // The Cancelled column comes and goes before the Archived one.
        view.toggle_cancelled();
        assert_eq!((selected_id(&view), view.selected_col), (Some(12), 7));
        view.toggle_cancelled();
        assert_eq!((selected_id(&view), view.selected_col), (Some(12), 6));

        view.toggle_archived();
        assert_eq!(view.selected_col, 5);
        view.toggle_archived();
        view.select_column(6);
        assert_eq!(view.selected_row, 0, "a hidden column is forgotten");
    }

    #[test]
    fn a_row_moves_with_the_items_around_it() {
        let before = [1, 2, 3, 4, 5, 6];
        for (name, row, after, moved) in [
            ("the same", 3, vec![1, 2, 3, 4, 5, 6], 3),
            ("the top stays the top", 0, vec![9, 1, 2, 3], 0),
            ("new above", 3, vec![9, 1, 2, 3, 4, 5, 6], 4),
            ("new right above", 3, vec![1, 2, 3, 9, 4, 5, 6], 4),
            ("new below", 3, vec![1, 2, 3, 4, 9, 5, 6], 3),
            ("gone above", 3, vec![2, 4, 5, 6], 1),
            ("itself gone", 3, vec![1, 2, 3, 5, 6], 3),
            ("itself one down", 3, vec![1, 2, 3, 5, 4, 6], 3),
            ("itself to the top", 3, vec![4, 1, 2, 3, 5, 6], 4),
            ("itself to the end", 3, vec![1, 2, 3, 5, 6, 4], 3),
            ("from above to the end", 3, vec![1, 3, 4, 5, 6, 2], 2),
            ("nothing left below", 3, vec![1, 2, 3], 2),
            ("only new ones below", 3, vec![1, 2, 3, 8, 9], 3),
            ("only new ones", 3, vec![7, 8, 9], 0),
            ("empty", 3, vec![], 0),
        ] {
            assert_eq!(moved_row(&before, row, &after), moved, "{name}");
        }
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
        assert_eq!(view.details_scroll.get(), 2);

        view.selected_col = 0;
        view.clamp_details_scroll();
        assert_eq!(view.details_scroll.get(), 0);
        assert_eq!(view.details_key.as_deref(), None);
    }

    #[test]
    fn the_details_always_appear_from_the_top() {
        let mut view = blocked_view();
        view.toggle_details();
        view.scroll_details(2);
        view.toggle_details();
        assert!(!view.show_details);

        view.toggle_details();
        assert!(view.show_details);
        assert_eq!(view.details_scroll.get(), 0);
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
    fn the_expanded_column_is_remembered_by_itself() {
        let mut view = two_columns();
        view.select_column(READY);
        view.toggle_expand();
        assert_eq!(
            view.expanded_column(),
            Some(BoardColumn::Status(Status::Ready))
        );
        assert!(view.is_expanded(READY));
        let visible = |view: &BoardView| -> Vec<usize> {
            view.visible_columns()
                .into_iter()
                .map(|(index, _)| index)
                .collect()
        };
        assert_eq!(visible(&view), [0, 1, 2]);
        assert_eq!(view.hidden_columns().len(), 3);

        // Cancelled and Archived are columns like the others, and the same one stays
        // expanded when they come and go.
        view.toggle_cancelled();
        assert_eq!(
            view.expanded_column(),
            Some(BoardColumn::Status(Status::Ready))
        );
        assert!(view.is_expanded(READY));
        assert_eq!(visible(&view), [0, 1, 2]);
        assert_eq!(view.hidden_columns().len(), 4);
        view.toggle_archived();
        assert_eq!(
            view.expanded_column(),
            Some(BoardColumn::Status(Status::Ready))
        );
        assert!(view.is_expanded(READY));

        // Hiding the expanded column lets go of it.
        view.collapse_columns();
        view.toggle_expand_column(6);
        assert_eq!(
            view.expanded_column(),
            Some(BoardColumn::Status(Status::Cancelled))
        );
        view.toggle_cancelled();
        assert_eq!(view.expanded_column(), None);
        assert!(view.hidden_columns().is_empty());

        // Archived moves one place to the right when Cancelled comes before it, and
        // stays the expanded column.
        view.toggle_expand_column(6);
        assert_eq!(view.expanded_column(), Some(BoardColumn::Archived));
        view.toggle_cancelled();
        assert_eq!(view.columns()[7], BoardColumn::Archived);
        assert!(view.is_expanded(7));
        assert_eq!(view.expanded_column(), Some(BoardColumn::Archived));
        assert_eq!(visible(&view), [5, 6, 7]);
    }

    #[test]
    fn moving_columns_with_the_keyboard_expands_them() {
        let mut view = two_columns();
        view.select_column(READY);
        view.toggle_expand();
        // Within a column, the expanded one stays.
        assert!(view.step_in_column(READY, 1));
        assert_eq!(
            view.expanded_column(),
            Some(BoardColumn::Status(Status::Ready))
        );

        let visible = |view: &BoardView| -> Vec<usize> {
            view.visible_columns()
                .into_iter()
                .map(|(index, _)| index)
                .collect()
        };
        for (step, column, shown) in [
            (1, 2, vec![1, 2, 3]),
            (1, 3, vec![2, 3, 4]),
            (-1, 2, vec![1, 2, 3]),
            (-1, 1, vec![0, 1, 2]),
            (-1, 0, vec![0, 1, 2]),
            // There is no column further left.
            (-1, 0, vec![0, 1, 2]),
            (1, 1, vec![0, 1, 2]),
        ] {
            view.move_column(step);
            assert_eq!(view.selected_col, column, "step {step}");
            assert_eq!(
                view.expanded_column(),
                Some(BoardColumn::Status(Status::BOARD[column])),
                "step {step}"
            );
            assert_eq!(visible(&view), shown, "step {step}");
        }

        // From a neighbour that is on the screen into one that is hidden.
        view.collapse_columns();
        view.select_column(READY);
        view.toggle_expand();
        view.select_column(2);
        assert_eq!(
            view.expanded_column(),
            Some(BoardColumn::Status(Status::Ready))
        );
        view.move_column(1);
        assert_eq!(view.selected_col, 3);
        assert_eq!(
            view.expanded_column(),
            Some(BoardColumn::Status(Status::Blocked))
        );
        assert_eq!(visible(&view), [2, 3, 4]);

        // At the right end there is no column further right.
        view.collapse_columns();
        view.select_column(5);
        view.toggle_expand();
        view.move_column(1);
        assert_eq!(view.selected_col, 5);
        assert_eq!(
            view.expanded_column(),
            Some(BoardColumn::Status(Status::Done))
        );

        // Without an expanded column the keys only move.
        view.collapse_columns();
        view.select_column(READY);
        view.move_column(-1);
        assert_eq!(view.selected_col, 0);
        assert_eq!(view.expanded_column(), None);
        view.move_column(1);
        assert_eq!(view.selected_col, 1);
        assert_eq!(view.expanded_column(), None);
    }

    #[test]
    fn expanding_a_column_that_hides_the_selection_takes_the_selection_along() {
        let mut view = two_columns();
        view.select_column(REVIEW);
        view.toggle_expand_column(READY);
        assert_eq!(
            view.expanded_column(),
            Some(BoardColumn::Status(Status::Ready))
        );
        assert_eq!(view.selected_col, READY);
        assert!(view.selected_item().is_some());
        assert!(
            view.visible_columns()
                .iter()
                .any(|(index, _)| *index == READY)
        );
    }

    #[test]
    fn a_filter_that_finds_an_item_in_a_hidden_column_expands_it() {
        let mut view = two_columns();
        view.select_column(READY);
        view.toggle_expand();
        view.edit_filter(|filter| filter.push_str("S-12"));
        assert_eq!(view.selected_col, REVIEW);
        assert_eq!(selected_id(&view), Some(12));
        assert_eq!(
            view.expanded_column(),
            Some(BoardColumn::Status(Status::Review))
        );
        assert!(
            view.hidden_columns()
                .iter()
                .all(|(index, _)| *index != REVIEW)
        );

        // Clearing it keeps the item and the column on the screen.
        view.clear_filter();
        assert_eq!(
            view.expanded_column(),
            Some(BoardColumn::Status(Status::Review))
        );
        assert_eq!(selected_id(&view), Some(12));
    }

    #[test]
    fn selecting_an_item_in_a_hidden_column_expands_it() {
        let mut view = two_columns();
        view.select_column(READY);
        view.toggle_expand();
        // The Review column is hidden while Ready is expanded.
        assert!(
            view.hidden_columns()
                .iter()
                .any(|(index, _)| *index == REVIEW)
        );
        view.select(REVIEW, 0);
        assert_eq!(
            view.expanded_column(),
            Some(BoardColumn::Status(Status::Review))
        );
        assert!(
            view.visible_columns()
                .iter()
                .any(|(index, _)| *index == REVIEW)
        );
    }
}
