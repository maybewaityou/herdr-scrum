//! TUI application state and behaviour.
//!
//! [`App`] owns the store, the board view and the background workers. Its
//! behaviour is grouped by concern in the child modules, each adding an
//! `impl App` block; the view and form state types live in [`view`] and
//! [`forms`].

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use jiff::ZonedDateTime;

use crate::config::{Config, ConfigError, UiConfig, WorkspaceMode, unsaved_dir};
use crate::domain::{Board, Item, Message, QueuedStart, Status, valid_machine_colors};
use crate::herdr::{Agent, Herdr};
use crate::service::auto_review::{self, Progress};
use crate::service::change_elsewhere as asked_change;
use crate::service::check_queue::CheckQueue;
use crate::service::focus_elsewhere::{Asking, ShownElsewhere};
use crate::service::moves;
use crate::service::queue;
use crate::service::retro::RetroDraft;
use crate::service::worktree::mode_of_the_work_in;
use crate::service::{
    DispatchOutcome, ExceededLimit, PassedOn, PreparationStep, PromptOutcome, ReworkOutcome,
    RunningBuild, StartOutcome, Undelivered, agent_kinds, agent_statuses, aliases_in_copy,
    announce, arrived_reports, chosen_queue, cleanup_finished_rounds, colors_in_copy,
    exceeded_limits, refresh_changed_badges, refresh_workspace_summary, release_items,
    review_stages, sync_agents, unsaved_items, your_turns,
};
use crate::store::{ItemFilter, SprintFilter, Store, StoreError};
use crate::tui::ui::{self, StatusText, status_text};

#[cfg(test)]
mod agent_kind_tests;
mod agents;
#[cfg(test)]
mod another_session_tests;
mod away;
mod boards;
mod change_elsewhere;
#[cfg(test)]
mod change_elsewhere_tests;
mod changes;
mod click_question;
mod column_window;
mod dependencies;
#[cfg(test)]
mod dispatch_tests;
mod drafts;
mod edit_elsewhere;
mod edit_in_form;
#[cfg(test)]
mod elsewhere_tests;
mod focus_elsewhere;
mod follow_ups;
mod form_keys;
mod forms;
mod forms_elsewhere;
#[cfg(test)]
mod hint_tests;
mod input;
mod item_moves;
mod items;
mod joined;
#[cfg(test)]
mod joined_tests;
mod keymap;
mod keys;
mod machine_form;
mod machines;
mod more;
#[cfg(test)]
mod more_tests;
mod motion;
#[cfg(test)]
mod motion_tests;
mod mouse;
#[cfg(test)]
mod order_tests;
mod planner;
mod push;
#[cfg(test)]
mod refusal_tests;
mod reports;
mod retro;
#[cfg(test)]
mod review_order_tests;
mod rework;
mod rounds;
#[cfg(test)]
mod rounds_tests;
mod saved_elsewhere;
mod select_elsewhere;
mod sprints;
#[cfg(test)]
mod status_tests;
mod take_back;
mod targets;
mod text_box;
#[cfg(test)]
mod texts_elsewhere_tests;
mod view;

#[cfg(test)]
pub(super) mod test_support;

pub use self::click_question::{ClickQuestion, EDIT_ON_BOARD};
pub use self::edit_elsewhere::ConflictDialog;
pub use self::follow_ups::FollowUpsView;
pub use self::forms::{
    BatchMovePicker, CloseSprintPreview, DependencyPicker, Dropdown, DropdownTarget, LinkField,
    LinkForm, MovePicker, NewItemField, NewItemForm, NoteAction, NoteForm, PendingArchive,
    PendingUnplan, PromptForm, RenameForm, ReworkField, ReworkForm, RoundDialog, SprintEditField,
    SprintEditForm, SprintField, SprintForm, SprintMode, StartField, StartForm, StartMode,
};
// Only the UI tests name these directly.
pub use self::away::AwayDialog;
pub use self::column_window::ColumnNeeds;
pub use self::forms::TextTarget;
#[cfg(test)]
pub use self::forms::{PlannedOutcome, PlannedStart, SprintChoice};
pub use self::keymap::{KeyAction, Keymap};
pub use self::machine_form::{MachineField, MachineForm};
#[cfg(test)]
pub use self::machines::MachineBranch;
pub use self::machines::{MachineChoice, MachinePicker};
pub use self::motion::{CardPlace, Gliding, ShownCards, light_phase};
pub use self::push::{PushDialog, PushField, PushShows};
pub use self::take_back::TakeBackDialog;
pub use self::targets::{FormField, FormView, Target};
pub use self::text_box::TextBox;
#[cfg(test)]
pub use self::view::BoardList;
pub use self::view::{
    BoardColumn, BoardView, BurndownView, CfdView, ChatRole, ColumnScroll, FlowView,
    ItemDetailView, JoinedView, Lasted, ListedBoard, Modal, NoCards, PlannerPreview, PromptPreview,
    RetroView, SprintEventPrompt, SprintHistory, SprintReviewView, SprintView, StandupView,
    SwimlaneGroup, SwimlaneView,
};

use self::agents::StartReport;
use self::change_elsewhere::AskedChanges;
use self::changes::Counting;
use self::forms::TextEditRequest;
use self::item_moves::UndoMove;
use self::joined::{Joined, ListedCopies};
use self::mouse::{Click, Scroll};
use self::push::Pushing;
use self::rework::ReworkDraft;
use self::view::RetroWork;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnKind {
    Start,
    Dispatch,
    Review,
    Finalize,
    Rework,
    Prompt,
    /// A request to the Main Machine of a Joined Board.
    Change,
}

impl SpawnKind {
    /// Label used on cards, the detail overlay and the status line. The UI
    /// translates it.
    pub fn label(self) -> &'static str {
        match self {
            SpawnKind::Start => "starting",
            SpawnKind::Dispatch => "dispatching",
            SpawnKind::Review => "reviewing",
            SpawnKind::Finalize => "finalizing",
            SpawnKind::Rework => "returning",
            SpawnKind::Prompt => "messaging",
            SpawnKind::Change => "changing",
        }
    }
}

/// A worker operation in flight, as cards and details show it.
#[derive(Debug, Clone)]
pub struct PendingOperation {
    pub kind: SpawnKind,
    /// How far the Preparation of a start is, and since when. `None` before
    /// and after it.
    pub step: Option<(PreparationStep, Instant)>,
    /// Who was asked to change the item, and for what.
    pub sent: Option<SentTo>,
}

/// A request that has no answer yet.
#[derive(Debug, Clone)]
pub struct SentTo {
    /// What the Main Machine is called here.
    pub machine: String,
    /// The whole sentence, such as `accept S-12: sent to mac…`.
    pub what: StatusText,
}

impl From<SpawnKind> for PendingOperation {
    fn from(kind: SpawnKind) -> Self {
        Self {
            kind,
            step: None,
            sent: None,
        }
    }
}

/// What the workers tell the board.
enum WorkerUpdate {
    Preparing {
        key: String,
        step: PreparationStep,
    },
    Finished(Box<StartResult>),
    /// Items were given to other Machines, or were not, each with the reason.
    Dispatched {
        results: Vec<(String, Result<DispatchOutcome, String>)>,
        /// Those that have to wait in the Start Queue after all.
        waiting: Vec<String>,
        warnings: Vec<Message>,
    },
    /// An item was accepted while another one is being merged, and waits for its turn.
    Queued {
        key: String,
        /// Its place in the Merge Queue.
        standing: Message,
        warnings: Vec<String>,
    },
    Reworked {
        key: String,
        result: Result<Box<ReworkOutcome>, String>,
    },
    Prompted {
        key: String,
        result: anyhow::Result<PromptOutcome>,
    },
    /// The same for an agent on another Machine.
    PassedOn(PassedOn),
    /// Another Machine shows the agent of an item, or not.
    FocusedElsewhere {
        key: String,
        result: anyhow::Result<ShownElsewhere>,
    },
    /// The Main Machine of this Joined Board has answered a request, or has not in time.
    ChangedElsewhere {
        asking: asked_change::Asking,
        result: anyhow::Result<asked_change::Done>,
    },
    /// It has answered after all.
    AnsweredLate {
        asking: asked_change::Asking,
        result: anyhow::Result<asked_change::Done>,
    },
}

/// What the planner has drafted for the Retrospective of the sprint with this id, or why not.
type RetroDrafted = (i64, Result<RetroDraft, String>);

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
    /// Plugin config for every action in this session, re-read on reload.
    pub config: Config,
    /// File `reload` re-reads the config from; `None` keeps `config` fixed
    /// (tests).
    config_path: Option<std::path::PathBuf>,
    /// The settings that this window has opened with. Some of them count until it closes.
    opened_with: UiConfig,
    pub should_quit: bool,
    pub reload_requested: bool,
    edit_requested: Option<String>,
    config_requested: bool,
    long_text_request: Option<TextEditRequest>,
    /// When what is in the Text Box was last saved.
    text_kept_at: Option<Instant>,
    /// The saved texts are not as those on the board are now: since then the Text Box has closed,
    /// the notes of a Retrospective have become others, or the planner has sent a draft of them.
    has_texts_to_keep: bool,
    pending_select: Option<String>,
    /// Last successful single-item move, for Ctrl-Z.
    last_move: Option<UndoMove>,
    /// Item key -> worker operation in flight (also mirrored into
    /// `view.pending` for immediate card feedback).
    starting: HashMap<String, SpawnKind>,
    start_tx: Sender<WorkerUpdate>,
    start_rx: Receiver<WorkerUpdate>,
    planner_tx: Sender<PlannerResult>,
    planner_rx: Receiver<PlannerResult>,
    /// Results that came in while an overlay was open, and whether each is a
    /// failure; see `report`.
    waiting_reports: Vec<(StatusText, bool)>,
    /// Starts that finished while others are still under way.
    start_report: StartReport,
    /// Item key -> the reason of a Rework that is under way or failed.
    rework_drafts: HashMap<String, ReworkDraft>,
    /// Item key -> a message to its agent that is being sent or did not arrive.
    prompt_drafts: HashMap<String, String>,
    /// The agents that other Machines have been asked to show, by the keys of their items. The
    /// items are not busy: whoever works on them does not notice.
    asking: HashMap<String, Asking>,
    /// The requests to the Main Machine of this Joined Board.
    asked_changes: AskedChanges,
    /// The last event about a message that an agent on another Machine did not get, or 0.
    /// `None` before the board was loaded: what is in the history by then is no news.
    last_undelivered: Option<i64>,
    /// The last event that says what the agents of the board have left running.
    last_leftovers: Option<i64>,
    /// Sprint id -> work on its Retrospective that is not in the document yet,
    /// while the overlay is closed.
    retro_work: HashMap<i64, RetroWork>,
    /// Apart from the other results, because these are also taken in while an editor has the
    /// terminal.
    retro_tx: Sender<RetroDrafted>,
    retro_rx: Receiver<RetroDrafted>,
    /// What the planner has sent for a Retrospective while its notes are in the Text Box, or while
    /// the human writes in the editor. It is saved with the notes, but joins them only once that has
    /// closed.
    late_retro_drafts: Vec<RetroDrafted>,
    /// Review/finalize state captured when the detail overlay was opened.
    /// A reload that changes it refreshes the overlay once, so an async
    /// `finalized` / `finalize failed` verdict appears without pressing `r`.
    detail_stamp: Option<String>,
    last_refresh: Instant,
    /// `Store::data_version` from before the last reload read anything, `None`
    /// if it could not be read.
    data_version: Option<i64>,
    /// `None` for a development build, which no update replaces.
    running_build: Option<RunningBuild>,
    /// Set if this is the board of another Machine. `store` and `board` are its copy then,
    /// and must not be mistaken for those of this computer: see [`Self::local`] and
    /// [`Self::own_board`].
    joined: Option<Box<Joined>>,
    listed_copies: ListedCopies,
    counting: Counting,
    pushing: Pushing,
    /// Board id -> a board that was open here before, as the human left it. Only the
    /// one that is open has any. See [`boards`].
    left: HashMap<i64, App>,
    /// This is one of them.
    is_left: bool,
    /// The human has just come here from another board; see `take_arrival`.
    has_arrived: bool,
    /// The open board is deleted, which has only just come out; see `take_loss`.
    has_lost_board: bool,
    /// The last scroll with the wheel, which may still go on.
    scroll: Option<Scroll>,
    /// The last click, while a second one can still make it a double click.
    last_click: Option<Click>,
}

fn clean_option(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

impl App {
    /// `config` is the config the command loaded; `reload` keeps it current
    /// by re-reading the plugin config file.
    pub fn new(store: Store, board: Board, config: Config) -> Self {
        let mut app = Self::for_board(store, board, config);
        app.config_path = Some(crate::config::plugin_config_dir().join("config.toml"));
        app.running_build = RunningBuild::find();
        app.reload();
        app
    }

    /// Nothing is loaded yet, and the config stays as it is.
    fn for_board(store: Store, board: Board, config: Config) -> Self {
        let (start_tx, start_rx) = mpsc::channel();
        let (planner_tx, planner_rx) = mpsc::channel();
        let (retro_tx, retro_rx) = mpsc::channel();
        Self {
            view: BoardView {
                board_name: board.name.clone(),
                keymap: Keymap::from_config(&config.keys),
                animations: config.ui.animations_enabled(),
                machine_aliases: config.machine_aliases(),
                machine_colors: valid_machine_colors(&config.machine_colors()),
                ..BoardView::default()
            },
            store,
            board,
            opened_with: config.ui.clone(),
            config,
            config_path: None,
            should_quit: false,
            reload_requested: false,
            edit_requested: None,
            config_requested: false,
            long_text_request: None,
            text_kept_at: None,
            has_texts_to_keep: false,
            pending_select: None,
            last_move: None,
            starting: HashMap::new(),
            start_tx,
            start_rx,
            planner_tx,
            planner_rx,
            waiting_reports: Vec::new(),
            start_report: StartReport::default(),
            rework_drafts: HashMap::new(),
            prompt_drafts: HashMap::new(),
            asking: HashMap::new(),
            asked_changes: AskedChanges::default(),
            last_undelivered: None,
            last_leftovers: None,
            retro_work: HashMap::new(),
            retro_tx,
            retro_rx,
            late_retro_drafts: Vec::new(),
            detail_stamp: None,
            last_refresh: Instant::now(),
            data_version: None,
            running_build: None,
            joined: None,
            listed_copies: ListedCopies::default(),
            counting: Counting::default(),
            pushing: Pushing::default(),
            left: HashMap::new(),
            is_left: false,
            has_arrived: false,
            has_lost_board: false,
            scroll: None,
            last_click: None,
        }
    }

    pub fn refresh_due(&self, interval: Duration) -> bool {
        self.last_refresh.elapsed() >= interval
    }

    /// Reload once if the database changed or an action asked for it; a finished
    /// start does both. Returns whether there may be anything new to show. Called
    /// before each draw.
    pub fn reload_if_changed(&mut self) -> bool {
        let changed = self.db_changed() || self.has_new_copy();
        let reloads = std::mem::take(&mut self.reload_requested) || changed;
        if reloads {
            self.reload();
        }
        let has_moved = !reloads && self.follow_check_queue();
        let waited = self.waiting_reports.len();
        self.show_waiting_reports();
        reloads || has_moved || self.waiting_reports.len() != waited
    }

    /// Take over where the runs of this board are in the Check Queue now, and return whether
    /// that has changed. The database does not tell when a run before them was killed.
    fn follow_check_queue(&mut self) -> bool {
        // A copy of another Machine's board has what that has written down, and here nobody runs its
        // checks.
        if self.store.is_copy() {
            let Ok(ahead) = self.store.shown_acceptances(self.board.id) else {
                return false;
            };
            let has_moved = self.view.acceptances_ahead != ahead;
            self.view.acceptances_ahead = ahead;
            return has_moved;
        }
        let Ok(queue) = CheckQueue::read(&self.store, &self.config) else {
            return false;
        };
        let ahead = self.view.items.iter().filter_map(|item| {
            let ahead = queue.before_acceptance(&self.config, item.id)?;
            Some((item.id, ahead))
        });
        let ahead = ahead.collect();
        let has_moved = self.view.acceptances_ahead != ahead;
        self.view.acceptances_ahead = ahead;
        queue.note_in(self.view.checks.values_mut()) || has_moved
    }

    /// True when another connection has written since the last reload began.
    fn db_changed(&self) -> bool {
        // An error says nothing about changes; the next regular reload shows it.
        self.local()
            .data_version()
            .is_ok_and(|version| self.data_version != Some(version))
    }

    /// Load the items of the current `SprintView`, and the progress of its sprint.
    fn load_items(&mut self) -> Result<(), StoreError> {
        let list = |sprint| {
            let filter = ItemFilter {
                status: None,
                sprint,
                include_archived: self.view.show_archived,
            };
            self.store.list_items(self.board.id, filter)
        };
        let items = match self.view.sprint_view {
            SprintView::CurrentWork => list(SprintFilter::CurrentWork)?,
            SprintView::All => list(SprintFilter::All)?,
            SprintView::Sprint(id) => {
                self.store
                    .list_items_for_sprint(self.board.id, id, self.view.show_archived)?
            }
        };
        // The view may lack items that the board has.
        self.view.no_items = items.is_empty() && !self.store.has_items(self.board.id)?;
        self.view.refresh_items(items);
        self.keep_marks_in_view();
        self.view.machines = self.store.assigned_machines(self.board.id)?;
        self.view.hub = self.store.hub()?;
        self.view.work_by_machine = self.store.work_by_machine(self.board.id)?;
        self.view.queued_by_machine = self.store.queued_by_machine(self.board.id)?;
        self.view.shared = self.store.shared_board(self.board.id)?;
        if self.is_joined() {
            self.read_unsaved_elsewhere();
        } else {
            self.view.unsaved = unsaved_items(&unsaved_dir(), &self.board, &self.view.items);
        }
        let sprint = self.view.viewed_sprint();
        let progress = sprint.map(|sprint| self.store.sprint_progress(sprint));
        self.view.progress = progress.transpose()?;
        self.count_changes();
        self.refresh_push();
        Ok(())
    }

    /// Drop marks of items that the view that is loaded now does not have.
    pub(super) fn keep_marks_in_view(&mut self) {
        self.view
            .marked
            .retain(|key| self.view.items.iter().any(|item| &item.key == key));
    }

    /// Re-read the plugin config so every action until the next reload sees
    /// one consistent config. A file that stops parsing keeps the previous
    /// config rather than silently switching to defaults (which would change
    /// workspace_mode and drop the finalize/DoD gates); the error is returned
    /// for the status line. Theme, locale, mouse and refresh interval are
    /// terminal setup and stay as the TUI started; so do the columns, and
    /// whether the Details panel is shown is up to its key from then on.
    fn reload_config(&mut self) -> Option<StatusText> {
        let path = self.config_path.as_deref()?;
        match Config::load_from(path) {
            Ok(config) => {
                self.view.keymap = Keymap::from_config(&config.keys);
                self.view.ignored_keys = self.ignored_keys(&config);
                self.view.animations = config.ui.animations_enabled();
                self.config = config;
                self.read_aliases_and_colors();
                None
            }
            Err(error) => {
                // That was about what the file said before.
                self.config.settings_unreadable = true;
                self.view.ignored_keys = StatusText::default();
                Some(self.config_problem(&error))
            }
        }
    }

    /// What the Machines are called on this board, and which colours the human has chosen for them.
    /// On that of another Machine, its copy says it and not the settings here, so that the board
    /// looks the same on every computer.
    fn read_aliases_and_colors(&mut self) {
        (self.view.machine_aliases, self.view.machine_colors) = if self.is_joined() {
            // At worst the cards have the real names, and the colours that the board gives them.
            (
                aliases_in_copy(&self.store).unwrap_or_default(),
                colors_in_copy(&self.store).unwrap_or_default(),
            )
        } else {
            (
                self.config.machine_aliases(),
                valid_machine_colors(&self.config.machine_colors()),
            )
        };
    }

    /// What in `[keys]` of `config` has no effect, and the key to correct it.
    fn ignored_keys(&self, config: &Config) -> StatusText {
        let ignored = Keymap::ignored(config);
        if ignored.is_empty() {
            return StatusText::default();
        }
        let ignored: Vec<StatusText> = ignored.iter().map(StatusText::from).collect();
        let mut text = status_text!("check config.toml: {}", StatusText::joined(&ignored, " | "));
        self.push_key_to_correct(&mut text);
        text
    }

    fn push_key_to_correct(&self, text: &mut StatusText) {
        if let Some(key) = self.view.keymap.key(KeyAction::EditConfig) {
            text.push(status_text!("press {} to correct it", key));
        }
    }

    /// What is wrong with the config file, and the key to correct it. The line comes first:
    /// a narrow window cuts the end.
    fn config_problem(&self, error: &ConfigError) -> StatusText {
        let mut text = match error {
            ConfigError::Parse {
                line: Some(line),
                unknown,
                source,
                ..
            } => {
                let mistake = unknown
                    .as_ref()
                    .map_or_else(|| StatusText::verbatim(source.message()), StatusText::from);
                status_text!(
                    "config.toml, line {}: {}; keeping the previous config; dispatch paused",
                    line,
                    mistake
                )
            }
            _ => status_text!(
                "config: {}; keeping the previous config; dispatch paused",
                error
            ),
        };
        self.push_key_to_correct(&mut text);
        text
    }

    /// The file to edit, if the human has asked for the config.
    pub fn take_config_request(&mut self) -> Option<std::path::PathBuf> {
        let requested = std::mem::take(&mut self.config_requested);
        self.config_path.clone().filter(|_| requested)
    }

    /// The human is back from the config file, and `edited` says whether they have changed
    /// it. What it sets counts from now on.
    pub fn config_edited(&mut self, edited: anyhow::Result<bool>) {
        let problem = self.reload_config();
        // It says what is wrong with the file, for as long as that is so.
        self.reload_requested = true;
        let (mut text, is_error) = match (edited, &problem) {
            (Err(error), _) => (
                status_text!("edit the config: {}", format_args!("{error:#}")),
                true,
            ),
            (Ok(_), Some(_)) => return,
            (Ok(true), None) => (status_text!("config read again"), false),
            (Ok(false), None) => (status_text!("config unchanged"), false),
        };
        let waiting = self.config.ui.waiting_since(&self.opened_with);
        if problem.is_none() && !waiting.is_empty() {
            text.push(status_text!(
                "reopen the board to apply: {}",
                waiting.join(", ")
            ));
        }
        self.view.set_status(text, is_error);
    }

    /// The workspace mode configured for this board.
    pub(super) fn workspace_mode(&self) -> WorkspaceMode {
        self.config.workspace_mode_for(&self.board.slug)
    }

    /// The workspace mode of the work on an item of this board.
    pub(super) fn workspace_mode_of(&self, item: &Item) -> WorkspaceMode {
        mode_of_the_work_in(&self.store, &self.board, &self.config, item)
    }

    /// Bring up to date what follows from what has changed since the last frame. Called
    /// before each draw, so that the keys and the mouse find what is on the screen.
    pub fn prepare_frame(&mut self) {
        self.view.arrange();
        self.close_outdated_more();
        // Best effort: the details panel shows no events rather than failing.
        let _ = self.ensure_selected_events();
    }

    /// Load the selected item's events into the per-item cache when they are
    /// not there yet. Called before each draw, so moving the selection costs
    /// one indexed query and staying on an item costs nothing.
    fn ensure_selected_events(&mut self) -> Result<(), StoreError> {
        let Some(item_id) = self.view.selected_item().map(|item| item.id) else {
            return Ok(());
        };
        if !self.view.events.contains_key(&item_id) {
            let events = self.store.events_for_item(item_id)?;
            self.view.events.insert(item_id, events);
        }
        Ok(())
    }

    /// The columns with more items than their WIP limit, if any, and the other Machines on
    /// which that is so.
    fn wip_notice(&self) -> StatusText {
        let exceeded = exceeded_limits(&self.store, &self.board, &self.config);
        let exceeded = exceeded.unwrap_or_default();
        if exceeded.is_empty() {
            return StatusText::default();
        }
        let describe = |over: &ExceededLimit| {
            let column = ui::status_label(over.status);
            let place = match &over.machine {
                Some(machine) => format!("{column} {}", self.view.display_name(machine)),
                None => column.to_string(),
            };
            format!("{place} {}/{}", over.count, over.limit)
        };
        let exceeded: Vec<String> = exceeded.iter().map(describe).collect();
        status_text!("WIP over: {}", exceeded.join(", "))
    }

    pub fn reload(&mut self) {
        // Before anything is read: the calls to Herdr below take time, and what
        // others write meanwhile has to cause another reload.
        let data_version = self.local().data_version().ok();
        self.data_version = data_version;
        self.let_go_of_deleted_boards();
        if self.view.is_deleted {
            // Only the list of the others goes on.
            if let Err(error) = self.refresh_boards() {
                self.view.error(status_text!("boards: {}", error));
            }
            self.last_refresh = Instant::now();
            return;
        }
        let selected = self.selected_key();
        let mut problems = Vec::new();
        problems.extend(self.follow_joined());
        // It may be another board now.
        self.data_version = data_version;
        let herdr = Herdr::new();
        if self.view.herdr_version.is_empty() || self.view.herdr_version.starts_with("error:") {
            self.view.herdr_version = herdr
                .version()
                .unwrap_or_else(|error| format!("error: {error}"));
        }

        if let Some(problem) = self.reload_config() {
            problems.push(problem);
        }
        self.read_aliases_and_colors();

        let agents = if self.is_joined() {
            // All that belongs to its agents happens on the Main Machine. The panes here can
            // have the same ids as theirs.
            let build = self.running_build.as_ref();
            if let Some(Ok(replaced)) = build.map(|build| build.is_replaced(&herdr)) {
                self.view.new_version = replaced;
            }
            Vec::new()
        } else {
            self.go_on_with_work(&herdr, &mut problems)
        };
        self.load_board(&agents, &mut problems);
        self.report_leftovers();
        if !self.is_joined() {
            self.report_undelivered_prompts();
            // Review, finalize and check tabs outlive their round unless somebody closes
            // them; do it here (outside those tabs) instead of inside the round's
            // own command, which would terminate itself.
            if let Err(error) = cleanup_finished_rounds(&mut self.store, &herdr, &self.board) {
                problems.push(status_text!("round cleanup: {}", format_args!("{error:#}")));
            }
            // Best effort: the board stays usable if a snapshot cannot be written.
            let _ = self.store.snapshot_sprint(self.board.id);
            refresh_workspace_summary(&herdr, &self.store, &self.board, self.workspace_mode());
        }

        self.view.notice_is_error = !problems.is_empty();
        self.view.notice = if problems.is_empty() {
            self.wip_notice()
        } else {
            StatusText::joined(&problems, " | ")
        };
        self.view.clamp_selection();
        if let Some(key) = self.pending_select.take() {
            self.select_item(&key);
        }
        self.select_if_there(selected);
        self.refresh_conflict();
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
    }

    /// Carry over what the agents did, and do what follows from that and from the date. This
    /// is what changes a board without the human. Returns the agents that Herdr has now.
    fn go_on_with_work(&mut self, herdr: &Herdr, problems: &mut Vec<StatusText>) -> Vec<Agent> {
        // Side by side: neither depends on the other, and if Herdr hangs, the board
        // waits for both of them only once.
        let (synced, replaced) = std::thread::scope(|scope| {
            let build = self.running_build.as_ref();
            let replaced = build.map(|build| scope.spawn(move || build.is_replaced(herdr)));
            let synced = sync_agents(
                &mut self.store,
                herdr,
                &self.config,
                std::slice::from_ref(&self.board),
            );
            (synced, replaced.and_then(|thread| thread.join().ok()))
        });
        // If Herdr cannot say, what was known before still holds.
        if let Some(Ok(replaced)) = replaced {
            self.view.new_version = replaced;
        }
        let agents = match synced {
            Ok(sync) => {
                for changes in sync.boards {
                    match changes {
                        Ok(changes) => {
                            problems.extend(changes.stopped_finalizers().map(StatusText::verbatim));
                            refresh_changed_badges(
                                herdr,
                                &self.store,
                                &self.board,
                                &changes.items,
                                &self.config,
                            );
                        }
                        Err(error) => {
                            problems.push(status_text!("agent sync: {}", format_args!("{error:#}")))
                        }
                    }
                }
                let (store, board, config) = (&mut self.store, &self.board, &self.config);
                let mut progress = Progress::default();
                match auto_review::advance(store, herdr, board, config, &sync.updates) {
                    Ok(reviews) => progress = reviews,
                    Err(error) => problems.push(status_text!(
                        "Automatic Review: {}",
                        format_args!("{error:#}")
                    )),
                }
                progress.append(queue::advance(store, herdr, board, config));
                // The cards show what goes well.
                problems.extend(self.problem_notices(&progress.notices));
                let warnings = progress
                    .warnings
                    .iter()
                    .map(|it| StatusText::in_board(&self.view, it));
                problems.extend(warnings);
                sync.agents
            }
            Err(error) => {
                problems.push(status_text!("agents: {}", format_args!("{error:#}")));
                Vec::new()
            }
        };
        let undelivered = announce(&self.store, &self.board, &self.config, Undelivered::Drop);
        let undelivered = undelivered
            .iter()
            .map(|it| StatusText::in_board(&self.view, it));
        problems.extend(undelivered);

        match crate::service::flow::enforce_timebox(
            &mut self.store,
            &self.board,
            &self.config,
            ZonedDateTime::now().date(),
        ) {
            Ok(Some(outcome @ crate::service::flow::TimeboxOutcome::Closed(_))) => {
                let mut message = StatusText::verbatim(outcome.message());
                if let crate::service::flow::TimeboxOutcome::Closed(summary) = &outcome {
                    let left_open = release_items(
                        herdr,
                        &self.store,
                        &self.board,
                        &summary.carryover,
                        &self.config,
                    );
                    message.push_left_open(&left_open);
                    self.ask_about_events(&summary.sprint);
                }
                self.report(message, false);
            }
            // The header shows the overdue state on every frame.
            Ok(_) => {}
            Err(error) => problems.push(status_text!("timebox: {}", format_args!("{error:#}"))),
        }
        agents
    }

    /// The notices of a sync that ask for the human, as the status line shows them.
    fn problem_notices(&self, notices: &[crate::service::auto_review::Notice]) -> Vec<StatusText> {
        let notices = notices.iter().filter(|it| it.is_problem());
        notices.map(|it| self.notice(it)).collect()
    }

    /// Read everything that is on the screen. `agents` are those that Herdr has.
    fn load_board(&mut self, agents: &[Agent], problems: &mut Vec<StatusText>) {
        match self.store.current_sprint(self.board.id) {
            Ok(sprint) => {
                let before = std::mem::replace(&mut self.view.sprint, sprint);
                let active = self.view.sprint.as_ref().map(|sprint| sprint.id);
                let before = before.filter(|_| !self.is_joined());
                if let Some(before) = before.filter(|before| Some(before.id) != active) {
                    self.ask_if_closed(before.id);
                }
            }
            Err(error) => problems.push(status_text!("sprint: {}", error)),
        }

        match self.store.active_product_goal(self.board.id) {
            Ok(goal) => self.view.product_goal = goal.map(|goal| goal.text),
            Err(error) => problems.push(status_text!("product goal: {}", error)),
        }

        match self.store.list_sprints(self.board.id) {
            Ok(sprints) => self.view.sprints = sprints,
            Err(error) => problems.push(status_text!("sprints: {}", error)),
        }

        // Not before: what is done above can bring an item another agent.
        match agent_statuses(&self.store, &self.board, agents, &self.config) {
            Ok(statuses) => self.view.agent_status = statuses,
            Err(error) => problems.push(status_text!("agents: {}", error)),
        }
        match agent_kinds(&self.store, &self.board, agents) {
            Ok(kinds) => self.view.agent_kinds = kinds,
            Err(error) => problems.push(status_text!("agents: {}", error)),
        }
        match self.store.status_since(self.board.id) {
            Ok(since) => self.view.status_since = since,
            Err(error) => problems.push(status_text!("items: {}", error)),
        }
        match self.store.cycle_times(self.board.id) {
            Ok(times) => self.view.cycle_times = times,
            Err(error) => problems.push(status_text!("cycle times: {}", error)),
        }
        match self.store.current_reviews(self.board.id) {
            Ok(reviews) => self.view.reviews = reviews,
            Err(error) => problems.push(status_text!("reviews: {}", error)),
        }
        match self.store.current_finalizes(self.board.id) {
            Ok(finalizes) => self.view.finalizes = finalizes,
            Err(error) => problems.push(status_text!("finalizes: {}", error)),
        }
        match chosen_queue(&self.store, &self.board, &self.config) {
            Ok(queue) => {
                let queue = queue.into_iter().map(|(_, queued)| queued);
                let queue: Vec<QueuedStart> = queue.collect();
                self.view.start_order = queue.iter().map(|queued| queued.item_id).collect();
                let queue = queue.into_iter().map(|queued| (queued.item_id, queued));
                self.view.queued_starts = queue.collect();
            }
            Err(error) => problems.push(status_text!("start queue: {}", error)),
        }
        match arrived_reports(&self.store, &self.board) {
            Ok(reports) => self.view.arrived_reports = reports,
            Err(error) => problems.push(status_text!(
                "completion reports: {}",
                format_args!("{error:#}")
            )),
        }
        match self.store.open_dispatches(self.board.id) {
            Ok(dispatches) => self.view.dispatches = dispatches,
            Err(error) => problems.push(status_text!("dispatches: {}", error)),
        }
        match self.store.progress_elsewhere(self.board.id) {
            Ok(elsewhere) => self.view.elsewhere = elsewhere,
            Err(error) => problems.push(status_text!("saved progress: {}", error)),
        }
        match self.store.steps(self.board.id) {
            Ok(steps) => self.view.steps = steps,
            Err(error) => problems.push(status_text!("steps: {}", error)),
        }
        problems.extend(self.refresh_round_dialog());
        problems.extend(self.refresh_take_back());
        problems.extend(self.refresh_away());
        self.refresh_start_form();
        match self.store.current_checks(self.board.id) {
            Ok(checks) => self.view.checks = checks,
            Err(error) => problems.push(status_text!("check rounds: {}", error)),
        }
        match auto_review::current(&self.store, &self.config, &self.board) {
            Ok(reviews) => self.view.auto_reviews = reviews,
            Err(error) => problems.push(status_text!(
                "Automatic Review: {}",
                format_args!("{error:#}")
            )),
        }
        match your_turns(&self.store, &self.board, &self.config) {
            Ok(keys) => self.view.your_turns = keys,
            Err(error) => problems.push(status_text!("your turn: {}", error)),
        }
        // The order of the columns depends on what is read above. If the items came first, the
        // selection would go to one in the old order and follow it from there.
        if let Err(error) = self.load_items() {
            problems.push(status_text!("items: {}", error));
        }
        self.follow_check_queue();
        if let Err(error) = self.refresh_boards() {
            problems.push(status_text!("boards: {}", error));
        }
        match self.store.follow_ups(self.board.id) {
            Ok(follow_ups) => self.view.follow_ups = follow_ups,
            Err(error) => problems.push(status_text!("follow-ups: {}", error)),
        }
        self.view.completions.clear();
        for item in &self.view.items {
            match self.store.completion(item) {
                Ok(Some(completion)) => {
                    self.view.completions.insert(item.id, completion);
                }
                Ok(None) => {}
                Err(error) => {
                    problems.push(status_text!("completion reports: {}", error));
                    break;
                }
            }
        }
        // Another Machine does not say which settings its board has.
        let settings = (!self.is_joined()).then_some(&self.config);
        let mut stages = HashMap::new();
        for item in self.view.items.iter().filter(|item| item.is_in_review()) {
            match review_stages(&self.store, settings, &self.board, item) {
                Ok(of_item) => {
                    stages.insert(item.id, of_item);
                }
                Err(error) => {
                    problems.push(status_text!(
                        "progress in Review: {}",
                        format_args!("{error:#}")
                    ));
                    break;
                }
            }
        }
        self.view.stages = stages;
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
        self.keep_marks_in_view();
        match self.store.dependencies_for_board(self.board.id) {
            Ok(dependencies) => self.view.dependencies = dependencies,
            Err(error) => problems.push(status_text!("dependencies: {}", error)),
        }
        match self.store.blocked_reasons(self.board.id) {
            Ok(reasons) => self.view.blocked_reasons = reasons,
            Err(error) => problems.push(status_text!("blocked reasons: {}", error)),
        }
        match self.store.current_reworks(self.board.id) {
            Ok(reworks) => self.view.reworks = reworks,
            Err(error) => problems.push(status_text!("reworks: {}", error)),
        }
        // What the cards of an expanded column show comes from all that is read above, so
        // that drawing reads nothing more.
        self.view.refresh_card_more();

        // Events are cached per item and loaded on demand for the selection
        // (see `ensure_selected_events`); the full board history, including
        // large captured agent output, is never read on a reload.
        self.view.events.clear();
        if let Err(error) = self.ensure_selected_events() {
            problems.push(status_text!("events: {}", error));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use crossterm::event::{KeyCode, KeyModifiers};

    use crate::domain::{Completion, NewItem, Status, Steps};
    use crate::herdr::client::TEST_READ_TIMEOUT;
    use crate::process::with_enough_time;
    use crate::service::{MoveOptions, install_plugin, move_one};
    use crate::store::Store;
    use crate::test_fake::write_fake;
    use crate::test_script::{for_at_most, while_test_runs};
    use crate::tui::app::keymap::KeyAction;
    use crate::tui::app::test_support::*;
    use crate::tui::app::view::SprintView;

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
            app.config.workspace_mode_for("demo"),
            crate::config::WorkspaceMode::PerItem
        );
        assert_eq!(app.view.keymap.action_for('z'), Some(KeyAction::Reload));

        std::fs::write(&path, "workspace_mode = [").expect("write broken config");
        let problem = app.reload_config().expect("parse error is reported");
        assert!(problem.contains("keeping the previous config"), "{problem}");
        assert!(app.config.settings_unreadable);
        assert_eq!(
            app.config.workspace_mode_for("demo"),
            crate::config::WorkspaceMode::PerItem
        );
        std::fs::write(&path, "workspace_mode = \"per-item\"\n").expect("write valid config");
        assert_eq!(app.reload_config(), None);
        assert!(!app.config.settings_unreadable);
    }

    #[test]
    fn an_alias_counts_with_the_next_reload_without_reopening() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let mut app = test_app();
        app.config_path = Some(path.clone());
        assert_eq!(app.view.display_name("mini"), "mini");
        std::fs::write(&path, "[machines.mini]\nalias = \"M6 主机\"\n").expect("write config");
        app.reload();
        assert_eq!(app.view.display_name("mini"), "M6 主机");
        assert_eq!(app.view.machine_alias("mini"), Some("M6 主机"));
    }

    #[test]
    fn a_color_counts_with_the_next_reload_without_reopening() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let mut app = test_app();
        app.config_path = Some(path.clone());
        let mut shown_with = |config: &str| {
            std::fs::write(&path, config).expect("write config");
            app.reload();
            app.view.machine_colors.get("mini").copied()
        };
        assert_eq!(shown_with(""), None);
        let violet = shown_with("[machines.mini]\ncolor = \"violet\"\n");
        assert_eq!(violet, "violet".parse().ok());
        // As with any mistake in the file, what it said before goes on.
        assert_eq!(shown_with("[machines.mini]\ncolor = \"red\"\n"), violet);
        let number = shown_with("[machines.mini]\ncolor = \"#A98BFB\"\n");
        assert_eq!(number, "#a98bfb".parse().ok());
        assert_eq!(shown_with("[machines.mini]\n"), None);
    }

    /// Press the key for the config file, and have `text` in it when the human is back.
    fn edit_config(app: &mut App, text: &str) {
        let key = app.view.keymap.get(KeyAction::EditConfig);
        app.handle_key(KeyCode::Char(key), KeyModifiers::NONE);
        let path = app.take_config_request().expect("the file to edit");
        assert_eq!(app.take_config_request(), None, "it is asked for once");
        let before = std::fs::read_to_string(&path).unwrap_or_default();
        std::fs::write(&path, text).expect("write config");
        app.config_edited(Ok(before != text));
        assert!(app.reload_requested);
        app.reload_if_changed();
    }

    /// What the line above the columns says, in English and in Chinese, once the human is back
    /// from a config file with `text` in it.
    fn said_after(app: &mut App, text: &str) -> [[String; 2]; 2] {
        let say = |app: &mut App| {
            edit_config(app, text);
            [app.view.status.to_string(), app.view.notice.to_string()]
        };
        let english = say(app);
        // Changed again, so that it is not the same text as before.
        std::fs::write(app.config_path.as_ref().expect("path"), "").expect("write config");
        [english, ui::in_chinese(|| say(app))]
    }

    fn app_with_config(dir: &Path) -> App {
        let mut app = test_app();
        app.config_path = Some(dir.join("config.toml"));
        herdr_listing(dir, "w1:p1", "working");
        app
    }

    #[test]
    fn the_config_counts_as_soon_as_the_human_is_back_from_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = app_with_config(dir.path());
        let text = "workspace_mode = \"per-item\"\n[keys]\nedit_config = \"K\"\n";
        assert_eq!(
            said_after(&mut app, text),
            [["config read again", ""], ["已重新读取配置", ""]]
        );
        assert_eq!(app.workspace_mode(), WorkspaceMode::PerItem);
        assert!(!app.view.status_is_error);

        app.handle_key(KeyCode::Char(','), KeyModifiers::NONE);
        assert_eq!(app.take_config_request(), None, "the key has moved");
        edit_config(&mut app, text);
        assert_eq!(app.view.status, "config unchanged");
    }

    #[test]
    fn a_mistake_in_the_config_is_named_until_it_is_corrected() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = app_with_config(dir.path());
        edit_config(&mut app, "workspace_mode = \"per-item\"\n");
        for (text, english, chinese) in [
            (
                "theem = \"dark\"\n",
                "config.toml, line 1: there is no setting `theem`; keeping the previous config; \
                 dispatch paused · press , to correct it",
                "config.toml 第 1 行：没有 `theem` 这个设置；沿用之前的配置；派发已暂停 · 按 , 修改",
            ),
            (
                "# mine\n[ui]\ntheem = \"dark\"\n",
                "config.toml, line 3: `[ui]` has no setting `theem`; keeping the previous config; \
                 dispatch paused · press , to correct it",
                "config.toml 第 3 行：`[ui]` 里没有 `theem` 这个设置；沿用之前的配置；\
                 派发已暂停 · 按 , 修改",
            ),
            (
                "[machines.vps]\npriority = 1\nagent_language = \"zh\"\n",
                "config.toml, line 3: `[machines.vps]` has no setting `agent_language`; move it \
                 above the first `[...]`; keeping the previous config; dispatch paused · press \
                 , to correct it",
                "config.toml 第 3 行：`[machines.vps]` 里没有 `agent_language` 这个设置，\
                 请把它移到第一个 `[...]` 之前；沿用之前的配置；派发已暂停 · 按 , 修改",
            ),
            (
                "[ui]\nmouse = 3\n",
                "config.toml, line 2: invalid type: integer `3`, expected a boolean; keeping the \
                 previous config; dispatch paused · press , to correct it",
                "config.toml 第 2 行：invalid type: integer `3`, expected a boolean；\
                 沿用之前的配置；派发已暂停 · 按 , 修改",
            ),
            (
                "[extra_agent_args]\nclaude = [\"--effort\", \"high\"]\n",
                "config.toml, line 2: `[extra_agent_args]` has no setting `claude`; write a \
                 section `[extra_agent_args.claude]` with `easy`, `medium`, `hard`, `review` or \
                 `finalize`; keeping the previous config; dispatch paused · press , to correct \
                 it",
                "config.toml 第 2 行：`[extra_agent_args]` 里没有 `claude` 这个设置；请写成 \
                 `[extra_agent_args.claude]` 小节，里面可以写 `easy`、`medium`、`hard`、\
                 `review` 或 `finalize`；沿用之前的配置；派发已暂停 · 按 , 修改",
            ),
        ] {
            assert_eq!(said_after(&mut app, text), [["", english], ["", chinese]]);
            assert!(app.view.notice_is_error);
            // It is said until the file is right, whatever the human does meanwhile.
            app.handle_key(KeyCode::Char('j'), KeyModifiers::NONE);
            app.reload();
            assert_eq!(app.view.notice, english);
            // The key works on, and opens the file with the mistake.
            assert_eq!(app.workspace_mode(), WorkspaceMode::PerItem);
        }
        edit_config(&mut app, "workspace_mode = \"worktree\"\n");
        assert_eq!(app.view.status, "config read again");
        assert_eq!(app.view.notice, "");
        assert_eq!(app.workspace_mode(), WorkspaceMode::Worktree);

        // An action of the user has the key, so there is none to name.
        edit_config(&mut app, "[keys]\nstart = \",\"\n");
        std::fs::write(app.config_path.as_ref().expect("path"), "x").expect("write config");
        app.reload();
        assert!(!app.view.notice.contains("press"), "{}", app.view.notice);
    }

    #[test]
    fn what_has_no_effect_in_keys_is_named_and_the_rest_counts() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = app_with_config(dir.path());
        let text = "[wip_limits]\nreview = 2\n[keys]\nreload = \"z\"\nstart = \"e\"\n\
                    done = \"F5\"\nworkspace_mode = \"worktree\"\n";
        let mut say = || {
            edit_config(&mut app, text);
            assert_eq!(app.view.notice, "", "nothing is wrong with the file");
            assert_eq!(app.config.wip_limits.review, Some(2));
            assert_eq!(app.view.keymap.action_for('z'), Some(KeyAction::Reload));
            assert_eq!(app.view.keymap.action_for('s'), Some(KeyAction::Start));
            app.view.ignored_keys.to_string()
        };
        assert_eq!(
            say(),
            "check config.toml: `[keys] done = \"F5\"` has no effect: a key is a single character \
             | `[keys] start = \"e\"` has no effect: this is the key of `edit` \
             | `[keys]` has no setting `workspace_mode`; move it above the first `[...]` \
             · press , to correct it"
        );
        assert_eq!(
            ui::in_chinese(say),
            "请检查 config.toml：`[keys] done = \"F5\"` 不生效：按键只能是一个字符 \
             | `[keys] start = \"e\"` 不生效：这是 `edit` 的按键 \
             | `[keys]` 里没有 `workspace_mode` 这个设置，请把它移到第一个 `[...]` 之前 \
             · 按 , 修改"
        );
        app.handle_key(KeyCode::Char('j'), KeyModifiers::NONE);
        app.reload();
        assert_ne!(app.view.ignored_keys, "", "until it is corrected");

        // A value that is not a string only means that this one entry has no effect.
        edit_config(&mut app, "[keys]\nstart = 3\n");
        assert_eq!(app.view.notice, "", "nothing is wrong with the file");
        assert_eq!(
            app.view.ignored_keys.to_string(),
            "check config.toml: `[keys] start = 3` has no effect: a key is a single character \
             · press , to correct it"
        );
        assert_eq!(app.view.keymap.action_for('s'), Some(KeyAction::Start));
        // The key of an action that came later is there for the user.
        edit_config(&mut app, "[keys]\nstart = \"w\"\n");
        assert_eq!(app.view.ignored_keys, "");
        assert_eq!(app.view.keymap.action_for('w'), Some(KeyAction::Start));
    }

    #[test]
    fn a_misplaced_limit_is_told_where_it_belongs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = app_with_config(dir.path());
        assert_eq!(
            said_after(
                &mut app,
                "[wip_limits.machines]\nmini = 2\ndefault_sprint_days = 7\n"
            ),
            [
                [
                    "",
                    "config.toml, line 3: `[wip_limits.machines]` has no setting \
                     `default_sprint_days`; move it above the first `[...]`; keeping the \
                     previous config; dispatch paused · press , to correct it"
                ],
                [
                    "",
                    "config.toml 第 3 行：`[wip_limits.machines]` 里没有 `default_sprint_days` \
                     这个设置，请把它移到第一个 `[...]` 之前；沿用之前的配置；派发已暂停 · 按 , 修改"
                ],
            ]
        );
    }

    #[test]
    fn what_only_counts_when_the_board_opens_is_named() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = app_with_config(dir.path());
        let ui = "[ui]\ntheme = \"light\"\nrefresh_secs = 5\n";
        assert_eq!(
            said_after(&mut app, ui),
            [
                [
                    "config read again · reopen the board to apply: theme, refresh_secs",
                    ""
                ],
                [
                    "已重新读取配置 · 重新打开看板后才生效：theme, refresh_secs",
                    ""
                ],
            ]
        );
        // As long as that is so, and in the whole window.
        let mut store = Store::open_in_memory().expect("store");
        let web = store.get_or_create_board("web", "Web", None);
        let next = App::for_board(store, web.expect("board"), app.config.clone());
        app.replace_board(next);
        edit_config(&mut app, ui);
        let waiting = "config unchanged · reopen the board to apply: theme, refresh_secs";
        assert_eq!(app.view.status, waiting);
        edit_config(&mut app, "");
        assert_eq!(app.view.status, "config read again");
    }

    #[test]
    fn an_editor_that_fails_is_reported_and_what_it_wrote_counts() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = app_with_config(dir.path());
        let path = app.config_path.clone().expect("path");
        std::fs::write(path, "workspace_mode = \"per-item\"\n").expect("write config");
        let mut fail = || {
            app.config_edited(Err(anyhow::anyhow!("editor exited with 1")));
            assert!(app.view.status_is_error);
            app.view.status.to_string()
        };
        assert_eq!(fail(), "edit the config: editor exited with 1");
        assert_eq!(ui::in_chinese(fail), "修改配置：editor exited with 1");
        assert_eq!(app.workspace_mode(), WorkspaceMode::PerItem);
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
    fn a_reload_reads_the_steps_of_all_items() {
        let mut app = test_app();
        let board = app.board.id;
        for key in ["S-1", "S-2"] {
            let item = app.store.create_item(board, &sample_new_item("work"), None);
            item.expect("item");
            for status in [Status::Ready, Status::InProgress] {
                app.store.move_item(board, key, status).expect("move");
            }
        }
        app.reload();
        assert!(app.view.steps.is_empty());

        let steps = Steps { done: 2, total: 5 };
        let item = app
            .store
            .report_steps(board, "S-1", steps, None)
            .expect("report");
        app.reload();
        assert_eq!(app.view.steps, [(item.id, steps)].into());
        app.store
            .move_item(board, "S-1", Status::Ready)
            .expect("move");
        app.reload();
        assert!(app.view.steps.is_empty());
    }

    #[test]
    fn drawing_an_expanded_card_reads_the_view_and_not_the_database() {
        let mut app = test_app();
        let item = detail_test_item(&mut app);
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            app.store
                .move_item(app.board.id, &item.key, status)
                .unwrap();
        }
        app.store
            .report_completion(app.board.id, &item.key, "first report", None)
            .unwrap();
        app.reload();
        assert_eq!(
            app.view
                .card_more
                .get(&item.id)
                .and_then(|more| more.report.as_deref()),
            Some("first report")
        );
        app.select_item(&item.key);
        app.view.expand_column(4);
        let first = shown(&app);
        assert!(first.contains("first report"), "{first}");

        // Another process reports again; drawing before the reload still shows what the
        // board read, and queries nothing.
        app.store
            .report_completion(app.board.id, &item.key, "second report", None)
            .unwrap();
        let stale = shown(&app);
        assert!(
            stale.contains("first report") && !stale.contains("second report"),
            "{stale}"
        );
        app.reload();
        let fresh = shown(&app);
        assert!(
            fresh.contains("second report") && !fresh.contains("first report"),
            "{fresh}"
        );
    }

    #[test]
    fn a_reload_reads_the_reason_of_a_blocked_item_and_what_cards_show() {
        let mut app = test_app();
        let board = app.board.id;
        let item = app
            .store
            .create_item(
                board,
                &NewItem {
                    description: Some("## Why\n\nwaiting **here**".to_string()),
                    labels: vec!["ui".to_string()],
                    ..sample_new_item("blocked one")
                },
                None,
            )
            .expect("item");
        for status in [Status::Ready, Status::InProgress] {
            app.store.move_item(board, &item.key, status).unwrap();
        }
        app.store
            .block_item(board, &item.key, Some("waiting for the API key"), None)
            .unwrap();
        app.reload();
        assert_eq!(
            app.view
                .blocked_reasons
                .get(&item.id)
                .and_then(|event| event.note.as_deref()),
            Some("waiting for the API key")
        );
        let more = &app.view.card_more[&item.id];
        assert_eq!(more.description.as_deref(), Some("Why"));
        assert_eq!(more.labels.as_deref(), Some("ui"));
        assert_eq!(
            more.blocked.as_ref().map(|reason| reason.note.as_str()),
            Some("waiting for the API key")
        );

        // Unblocked, there is no reason any more.
        app.store
            .unblock_item(board, &item.key, None, None)
            .unwrap();
        app.reload();
        assert!(!app.view.blocked_reasons.contains_key(&item.id));
        assert!(app.view.card_more[&item.id].blocked.is_none());
    }

    #[test]
    fn reload_shows_a_new_report_in_an_open_detail_overlay() {
        let mut app = test_app();
        let item = detail_test_item(&mut app);
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            app.store
                .move_item(app.board.id, &item.key, status)
                .unwrap();
        }
        app.reload();
        assert!(app.view.completions.is_empty());
        app.select_item(&item.key);
        app.open_item_detail();
        let events = app.view.item_detail.as_ref().unwrap().events.len();

        app.store
            .report_completion(app.board.id, &item.key, "added a retry", None)
            .unwrap();
        app.reload();

        assert!(matches!(
            app.view.completions.get(&item.id),
            Some(Completion::Reported { summary, .. }) if summary == "added a retry"
        ));
        let detail = app.view.item_detail.as_ref().unwrap();
        assert_eq!(detail.events.len(), events + 1, "the overlay is refreshed");
    }

    /// A TUI is often the first to see what an agent did, and the event hook then
    /// finds nothing new.
    #[test]
    fn a_reload_announces_what_it_finds_unless_another_process_did() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("scrum.db");
        let sent = dir.path().join("sent");
        let notifier = dir.path().join("notify.sh");
        let script = format!("#!/bin/sh\necho \"$2\" >> '{}'\n", sent.display());
        write_fake(&notifier, script);
        let open = || {
            let mut app = test_app();
            app.store = Store::open(&path).expect("store");
            app.board = app
                .store
                .get_or_create_board("demo", "Demo", None)
                .expect("board");
            app.config.notifications.enabled = true;
            app.config.notifications.command = Some(notifier.to_string_lossy().into_owned());
            app
        };
        let (mut first, mut second) = (open(), open());
        let board_id = first.board.id;
        let item = first
            .store
            .create_item(board_id, &sample_new_item("work"), None)
            .expect("item");
        first
            .store
            .move_item(board_id, &item.key, Status::Ready)
            .unwrap();
        first
            .store
            .start_item_link(board_id, &item.key, "w1", "w1:p1", None, "dev")
            .unwrap();
        herdr_listing(dir.path(), "w1:p1", "blocked");

        first.reload();
        let news = "S-1 needs you: its agent is Waiting for Approval\n";
        assert_eq!(std::fs::read_to_string(&sent).expect("sent"), news);
        second.reload();
        first.reload();
        assert_eq!(std::fs::read_to_string(&sent).expect("sent"), news);
        // It waits for the human all the same.
        for app in [&first, &second] {
            assert_eq!(app.view.turns().collect::<Vec<_>>(), ["S-1"]);
        }

        // Every write makes the others reload. If looking for news were one, they
        // would never come to rest.
        let version = second.store.data_version().unwrap();
        first.reload();
        assert_eq!(second.store.data_version().unwrap(), version);

        // What the human does in the TUI is no news to them.
        herdr_listing(dir.path(), "w1:p1", "working");
        first.reload();
        first
            .store
            .block_item(board_id, &item.key, Some("which key?"), None)
            .unwrap();
        second.reload();
        assert_eq!(std::fs::read_to_string(&sent).expect("sent"), news);
    }

    /// Finish the item through every status.
    fn finish(store: &mut Store, board_id: i64, key: &str) {
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            store.move_item(board_id, key, status).expect("move");
        }
    }

    #[test]
    fn current_work_follows_sprints_that_others_close_and_start() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("scrum.db");
        let mut app = test_app();
        app.store = Store::open(&path).expect("store");
        app.board = app
            .store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        let board_id = app.board.id;
        let keys = |app: &mut App| {
            app.reload();
            let items = app.view.items.iter().map(|item| item.key.clone());
            items.collect::<Vec<_>>()
        };

        // The CLI, for example, which has its own connection.
        let mut other = Store::open(&path).expect("second store");
        let first = other.start_sprint(board_id, "s1", 7, None).unwrap();
        for (title, sprint) in [
            ("done", Some(first.id)),
            ("open", Some(first.id)),
            ("backlog", None),
        ] {
            other
                .create_item(board_id, &sample_new_item(title), sprint)
                .expect("item");
        }
        finish(&mut other, board_id, "S-1");
        assert_eq!(keys(&mut app), ["S-1", "S-2", "S-3"]);

        other.close_sprint(board_id).unwrap();
        assert_eq!(keys(&mut app), ["S-2", "S-3"]);
        assert!(app.view.viewed_sprint().is_none());

        let second = other.start_sprint(board_id, "s2", 7, None).unwrap();
        other
            .set_item_sprint(board_id, "S-2", Some(second.id))
            .unwrap();
        finish(&mut other, board_id, "S-2");
        assert_eq!(keys(&mut app), ["S-2", "S-3"]);
        assert_eq!(app.view.viewed_sprint().unwrap().id, second.id);

        // The time box ends: this reload closes the sprint itself.
        app.config.sprint.auto_close = true;
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute("UPDATE sprint SET ends_on = '2020-01-01'", [])
            .unwrap();
        assert_eq!(keys(&mut app), ["S-3"]);
        assert_eq!(app.view.sprint_view, SprintView::CurrentWork);

        // What the human chose stays.
        app.view.sprint_view = SprintView::Sprint(first.id);
        other.start_sprint(board_id, "s3", 7, None).unwrap();
        assert_eq!(keys(&mut app), ["S-1"]);
        app.view.sprint_view = SprintView::All;
        other.close_sprint(board_id).unwrap();
        assert_eq!(keys(&mut app), ["S-1", "S-2", "S-3"]);
        assert_eq!(app.view.sprint_view, SprintView::All);
    }

    #[test]
    fn a_completed_item_is_on_top_of_done_and_stays_selected() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("scrum.db");
        let mut app = test_app();
        app.store = Store::open(&path).expect("store");
        app.board = app
            .store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        let board_id = app.board.id;
        for key in ["S-1", "S-2", "S-3", "S-4"] {
            app.store
                .create_item(board_id, &sample_new_item(key), None)
                .expect("item");
        }
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            app.store.move_item(board_id, "S-3", status).expect("move");
        }
        for key in ["S-1", "S-2", "S-4"] {
            finish(&mut app.store, board_id, key);
        }
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute(
                "UPDATE item SET completed_at = '2020-01-0' || id || 'T08:00:00Z'
                 WHERE status = 'done'",
                [],
            )
            .unwrap();
        let done = |app: &App| {
            let items = app.view.items_in_column(5).into_iter();
            items.map(|item| item.key.clone()).collect::<Vec<_>>()
        };
        app.reload();
        assert_eq!(done(&app), ["S-4", "S-2", "S-1"]);

        app.select_item("S-3");
        // As the worker behind `d` does, which has a connection of its own.
        let moved = move_one(
            &mut Store::open(&path).expect("second store"),
            &app.board,
            &app.config,
            "S-3",
            Status::Done,
            MoveOptions {
                skip_herdr: true,
                ..MoveOptions::default()
            },
        );
        let update = agents::accepted(
            "S-3".to_string(),
            moved,
            &app.view.machine_aliases,
            &app.view.keymap,
        );
        app.start_tx.send(update).expect("send");
        app.poll_start_results();
        app.reload();

        assert_eq!(
            done(&app),
            ["S-3", "S-4", "S-2", "S-1"],
            "{}",
            app.view.status
        );
        assert_eq!((app.view.selected_col, app.view.selected_row), (5, 0));
    }

    #[test]
    fn the_backlog_column_also_has_items_of_the_active_sprint() {
        let mut app = test_app();
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        for (title, sprint) in [("planned", Some(sprint.id)), ("later", None)] {
            app.store
                .create_item(app.board.id, &sample_new_item(title), sprint)
                .expect("item");
        }
        let marks = |app: &App| {
            let backlog = app.view.items_in_column(0);
            let marks = backlog
                .iter()
                .map(|item| (item.key.clone(), app.view.marks_sprint(item)));
            marks.collect::<Vec<_>>()
        };

        app.reload();
        let mixed = [("S-1".to_string(), true), ("S-2".to_string(), false)];
        assert_eq!(marks(&app), mixed);
        app.view.sprint_view = SprintView::Sprint(sprint.id);
        app.reload();
        assert_eq!(marks(&app), [("S-1".to_string(), false)], "all are in it");

        // In the other columns, being in the sprint is nothing special.
        app.view.sprint_view = SprintView::CurrentWork;
        app.store
            .move_item(app.board.id, "S-1", Status::Ready)
            .unwrap();
        app.reload();
        assert!(!app.view.marks_sprint(app.view.items_in_column(1)[0]));
    }

    #[test]
    fn only_a_board_without_any_item_is_new() {
        let mut app = test_app();
        app.reload();
        assert_eq!(app.view.no_cards(), Some(NoCards::NoItems));
        app.view.filter = "work".to_string();
        assert_eq!(app.view.no_cards(), Some(NoCards::NoItems));
        app.view.filter.clear();

        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        app.reload();
        assert_eq!(app.view.no_cards(), Some(NoCards::NoItems));
        for title in ["work", "more"] {
            app.store
                .create_item(app.board.id, &sample_new_item(title), Some(sprint.id))
                .expect("item");
        }
        app.reload();
        assert_eq!(app.view.no_cards(), None);

        // The view has none of them any more, but the board does.
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            app.store.move_item(app.board.id, "S-1", status).unwrap();
        }
        app.store.archive_item(app.board.id, "S-2").unwrap();
        app.store
            .close_sprint_with_goal(app.board.id, None, None)
            .unwrap();
        app.reload();
        assert!(app.view.items.is_empty());
        assert_eq!(app.view.no_cards(), None);
        app.view.filter = "nomatch".to_string();
        assert_eq!(app.view.no_cards(), None, "there is nothing to hide");
    }

    #[test]
    fn a_filter_without_a_match_is_told_from_a_new_board() {
        let mut app = test_app();
        for title in ["first", "second"] {
            app.store
                .create_item(app.board.id, &sample_new_item(title), None)
                .expect("item");
        }
        app.reload();
        for (filter, expected) in [
            ("first", None),
            ("nomatch", Some(NoCards::Filtered)),
            (" ", None),
        ] {
            app.view.filter = filter.to_string();
            assert_eq!(app.view.no_cards(), expected, "{filter:?}");
            app.reload();
            assert_eq!(app.view.no_cards(), expected, "{filter:?}");
        }

        // The filter hides nothing that these columns would show.
        app.view.filter = "nomatch".to_string();
        app.view.columns = vec![Status::Review, Status::Done];
        assert_eq!(app.view.no_cards(), None);
    }

    #[test]
    fn the_result_of_a_start_survives_the_reload_it_causes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("scrum.db");
        let mut app = test_app();
        app.store = Store::open(&path).expect("store");
        app.board = app
            .store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        app.reload();
        app.starting.insert("S-1".to_string(), SpawnKind::Start);

        // The worker writes through its own connection, then reports.
        Store::open(&path)
            .expect("second store")
            .create_item(app.board.id, &sample_new_item("started"), None)
            .expect("item");
        app.start_tx
            .send(WorkerUpdate::Finished(Box::new(StartResult {
                key: "S-1".to_string(),
                kind: SpawnKind::Start,
                outcome: Ok(Some(outcome("S-1"))),
                warnings: Vec::new(),
            })))
            .unwrap();
        app.poll_start_results();
        app.reload_if_changed();
        app.reload_if_changed();

        assert!(
            app.view.status.starts_with("started S-1 as scrum-s-1"),
            "{}",
            app.view.status
        );
    }

    /// Two items are In Progress where one may be, and Herdr does not answer.
    fn app_with_a_warning() -> App {
        let mut app = test_app();
        app.config = toml::from_str("[wip_limits]\nin_progress = 1").expect("config");
        for title in ["first", "second"] {
            app.store
                .create_item(app.board.id, &sample_new_item(title), None)
                .expect("item");
        }
        for (key, status) in [
            ("S-1", Status::Ready),
            ("S-1", Status::InProgress),
            ("S-2", Status::Ready),
        ] {
            app.store.move_item(app.board.id, key, status).unwrap();
        }
        app.reload();
        app.select_item("S-2");
        press(&mut app, 'm');
        let options = &app.view.move_picker.as_ref().expect("picker").options;
        let target = options.iter().position(|to| *to == Status::InProgress);
        app.view.move_picker.as_mut().unwrap().selected = target.expect("a legal move");
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        app
    }

    fn press(app: &mut App, key: char) {
        app.handle_key(KeyCode::Char(key), KeyModifiers::NONE);
    }

    #[test]
    fn a_warning_after_a_move_is_in_chinese() {
        let status = crate::tui::ui::in_chinese(|| {
            let app = app_with_a_warning();
            app.view.status.to_string()
        });
        assert_eq!(
            status,
            "S-2 已移到“进行中” · “进行中”有 2 个工作项；WIP 上限是 1"
        );
    }

    #[test]
    fn a_warning_stays_until_the_next_key() {
        let mut app = app_with_a_warning();
        let warning = "S-2 -> In Progress · In Progress has 2 item(s); the WIP limit is 1";
        assert!(app.reload_requested);
        app.reload_if_changed();
        app.reload();
        assert_eq!(app.view.status, warning);
        assert!(app.view.notice.contains("agents: "), "{}", app.view.notice);

        press(&mut app, 'k');
        assert_eq!(app.view.status, "");

        // The next message replaces it.
        press(&mut app, 'w');
        app.reload();
        assert_eq!(
            app.view.status,
            "S-1 is In Progress; only an item in Review can be returned for Rework"
        );
        assert!(app.view.status_is_error);
        app.report(StatusText::verbatim("started S-3 as claude"), false);
        assert_eq!(app.view.status, "started S-3 as claude");
        assert!(!app.view.status_is_error);
    }

    /// The next key typed into the form would clear them before anybody could
    /// read them.
    #[test]
    fn what_workers_report_waits_until_the_overlay_is_closed() {
        let mut app = app_with_a_warning();
        press(&mut app, 'n');
        app.report(StatusText::verbatim("start S-3: herdr timed out"), true);
        app.report(StatusText::verbatim("started S-4 as claude"), false);
        for key in ['a', 'b'] {
            app.reload_if_changed();
            press(&mut app, key);
        }
        assert_eq!(app.view.status, "");

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        app.reload_if_changed();
        assert_eq!(app.view.status, "", "it still asks about the title");
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        app.reload_if_changed();
        assert_eq!(
            app.view.status,
            "new item cancelled · start S-3: herdr timed out · started S-4 as claude"
        );
        assert!(app.view.status_is_error);
        press(&mut app, 'k');
        app.reload_if_changed();
        assert_eq!(app.view.status, "", "only once");
    }

    /// An app on a database that other connections can open too, and a Herdr
    /// that runs `script` whenever the app calls it.
    fn app_on_disk(dir: &Path, script: &str) -> (App, PathBuf) {
        herdr_running(dir, script);
        let path = dir.join("scrum.db");
        let mut app = test_app();
        app.store = Store::open(&path).expect("store");
        app.board = app
            .store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        app.reload();
        (app, path)
    }

    fn titles(app: &App) -> Vec<&str> {
        let items = app.view.items.iter();
        items.map(|item| item.title.as_str()).collect()
    }

    #[test]
    fn only_writes_of_other_connections_cause_a_reload() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut app, path) = app_on_disk(dir.path(), "exit 0");
        let board_id = app.board.id;
        let mut other = Store::open(&path).expect("second store");
        assert!(!app.db_changed(), "opening the database changes nothing");

        // The first reload after this writes too: the snapshot of the sprint.
        let sprint = app.store.start_sprint(board_id, "s1", 7, None).unwrap();
        let create = |store: &mut Store, title| {
            store
                .create_item(board_id, &sample_new_item(title), Some(sprint.id))
                .expect("item");
        };
        create(&mut app.store, "own");
        assert!(!app.db_changed());
        app.reload();
        assert_eq!(app.store.list_snapshots(sprint.id).unwrap().len(), 1);
        assert!(!app.db_changed());

        create(&mut app.store, "own 2");
        create(&mut other, "external");
        create(&mut app.store, "own 3");
        assert!(app.db_changed(), "own writes do not hide it");
        app.reload_if_changed();
        assert_eq!(titles(&app), ["own", "own 2", "external", "own 3"]);
        assert!(!app.db_changed());
    }

    #[test]
    fn a_write_during_a_reload_is_shown_right_after_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        // Herdr answers the call that follows the last read of the items only
        // once the other connection has written.
        let script = format!(
            r#"cd "$(dirname "$0")"
            case "$*" in *report-metadata*) [ -e hold ] || exit 0;; *) exit 0;; esac
            touch waiting
            while [ -e hold ] && {test_runs}; do sleep 0.01; done"#,
            test_runs = while_test_runs(dir.path()),
        );
        let (mut app, path) = app_on_disk(dir.path(), &script);
        app.store
            .create_item(app.board.id, &sample_new_item("own"), None)
            .expect("item");
        app.store
            .claim_board_workspace(app.board.id, "w1")
            .expect("workspace");
        let hold = dir.path().join("hold");
        std::fs::write(&hold, "").expect("hold");
        let waiting = dir.path().join("waiting");
        let board_id = app.board.id;
        let other = std::thread::spawn(move || {
            // Only keeps a test that fails before Herdr is called from hanging this thread; a
            // busy machine can take a while to answer.
            let deadline = Instant::now() + Duration::from_secs(120);
            while !waiting.exists() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            let created = Store::open(&path).and_then(|mut store| {
                store.create_item(board_id, &sample_new_item("external"), None)
            });
            // Let the reload go on whatever happened.
            std::fs::remove_file(hold).expect("release");
            created.expect("item");
            waiting.exists()
        });

        app.reload();
        assert!(other.join().expect("writer"), "Herdr was not called");
        assert_eq!(titles(&app), ["own"], "written after the read");

        app.reload_if_changed();
        assert_eq!(titles(&app), ["own", "external"]);
        assert!(!app.db_changed(), "one more reload is enough");
    }

    /// An app that runs an installed plugin, and a Herdr without agents that lists
    /// the plugin as [`install`] left it. Files in `dir` change how Herdr answers.
    fn app_with_a_plugin(dir: &Path) -> App {
        let slow = for_at_most(30, dir);
        let script = format!(
            r#"cd "$(dirname "$0")"
            case "$*" in
                "agent list")
                    touch agents-asked
                    [ -e agents-hang ] && {{ {slow}; exit 0; }}
                    [ -e agents-fail ] && exit 1
                    while [ -e together ] && [ ! -e plugin-asked ] && {test_runs}; do sleep 0.01; done
                    echo '{{"result":{{"agents":[]}}}}';;
                "plugin list"*)
                    touch plugin-asked
                    [ -e plugin-hangs ] && {{ {slow}; exit 0; }}
                    while [ -e together ] && [ ! -e agents-asked ] && {test_runs}; do sleep 0.01; done
                    cat plugins.json;;
            esac"#,
            test_runs = while_test_runs(dir),
            slow = slow,
        );
        let (mut app, _) = app_on_disk(dir, &script);
        app.running_build = Some(install(dir, "7-0", "one"));
        std::fs::remove_file(dir.join("agents-asked")).expect("asked before");
        app
    }

    /// Have Herdr install a version of the plugin into a new directory.
    fn install(dir: &Path, installation: &str, version: &str) -> RunningBuild {
        let plugin = dir.join("plugins/maybewaityou.scrum-19b3");
        let checkout = plugin.join(installation).join("checkout");
        let (build, plugin) = install_plugin(&checkout, version);
        let source = serde_json::json!({
            "managed_path": plugin.source.managed_path,
            "resolved_commit": plugin.source.resolved_commit,
        });
        let list = serde_json::json!({ "result": { "plugins": [{ "source": source }] } });
        std::fs::write(dir.join("plugins.json"), list.to_string()).expect("list");
        build
    }

    fn mark(dir: &Path, file: &str) {
        std::fs::write(dir.join(file), "").expect("mark");
    }

    #[test]
    fn a_reload_notices_that_the_plugin_was_updated() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = app_with_a_plugin(dir.path());
        app.reload();
        assert!(!app.view.new_version);

        install(dir.path(), "8-0", "two");
        app.report(StatusText::verbatim("started S-3 as claude"), false);
        app.reload();
        assert!(app.view.new_version);
        assert_eq!(app.view.status, "started S-3 as claude");
        assert_eq!(app.view.notice, "");
        assert!(!app.should_quit);

        // Herdr cannot say it now, which changes nothing about the update.
        mark(dir.path(), "plugins.json");
        app.reload();
        assert!(app.view.new_version);
        assert_eq!(app.view.notice, "");
    }

    #[test]
    fn the_same_version_again_is_no_update_even_if_herdr_did_not_answer_before() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = app_with_a_plugin(dir.path());
        mark(dir.path(), "plugins.json");
        app.reload();
        assert!(!app.view.new_version);

        install(dir.path(), "8-0", "one");
        for _ in 0..3 {
            app.reload();
            assert!(!app.view.new_version);
        }
        install(dir.path(), "9-0", "two");
        app.reload();
        assert!(app.view.new_version);
    }

    #[test]
    fn an_update_is_noticed_while_the_agents_cannot_be_read() {
        let usual = TEST_READ_TIMEOUT.get();
        for (how, problem) in [
            ("agents-fail", "agent list` failed"),
            ("agents-hang", "agent list` timed out"),
        ] {
            // The call next to the one that hangs has to be answered before the time is up.
            with_enough_time(|limit| {
                let dir = tempfile::tempdir().expect("tempdir");
                let mut app = app_with_a_plugin(dir.path());
                mark(dir.path(), how);
                install(dir.path(), "8-0", "two");
                TEST_READ_TIMEOUT.set(if how == "agents-hang" { limit } else { usual });
                app.reload();
                TEST_READ_TIMEOUT.set(usual);
                assert!(app.view.notice.contains(problem), "{}", app.view.notice);
                assert!(app.view.notice_is_error);
                let is_noticed = app.view.new_version;
                assert!(is_noticed || how == "agents-hang", "on the first reload");
                is_noticed.then_some(())
            });
        }
    }

    /// Each call is answered only once Herdr has got the other one too, so that one
    /// after the other would time out.
    #[test]
    fn the_board_waits_for_herdr_only_once() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = app_with_a_plugin(dir.path());
        mark(dir.path(), "together");
        install(dir.path(), "8-0", "two");
        app.reload();
        assert!(app.view.new_version);
        assert_eq!(app.view.notice, "");

        // What is known stays if both of them hang. That the two calls run at the same time,
        // not one after the other, is what the `together` case above already decides; here
        // the program has to say that the wait timed out.
        for file in ["agents-hang", "plugin-hangs"] {
            mark(dir.path(), file);
        }
        // Neither of them is answered, however long it waits.
        TEST_READ_TIMEOUT.set(Duration::from_millis(100));
        app.reload();
        assert!(app.view.new_version);
        assert!(app.view.notice.contains("timed out"), "{}", app.view.notice);
    }
}
