use std::collections::HashMap;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers};

use crate::config::Config;
use crate::domain::{Board, Item, ItemEvent, ItemKind, NewItem, Sprint, Status};
use crate::herdr::Herdr;
use crate::service::{StartOptions, refresh_item_badges, start_item};
use crate::store::{AgentStateUpdate, ItemFilter, SprintFilter, Store};

pub const COLUMN_COUNT: usize = 6;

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
            Self::Kind => Some(vec!["story", "task", "bug", "spike"]),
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

#[derive(Debug, Clone)]
pub struct Dropdown {
    pub field: NewItemField,
    pub selected: usize,
}

#[derive(Debug, Clone)]
pub struct TextEditRequest {
    pub field: NewItemField,
    pub initial: String,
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

        Some(Dropdown {
            field: self.field,
            selected,
        })
    }

    pub fn apply_choice(&mut self, field: NewItemField, selected: usize) {
        match field {
            NewItemField::Kind => {
                let kinds = [
                    ItemKind::Story,
                    ItemKind::Task,
                    ItemKind::Bug,
                    ItemKind::Spike,
                ];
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
        let kinds = [
            ItemKind::Story,
            ItemKind::Task,
            ItemKind::Bug,
            ItemKind::Spike,
        ];
        kinds
            .iter()
            .position(|kind| *kind == self.kind)
            .unwrap_or(1)
    }

    fn cycle_kind(&mut self, delta: i32) {
        let kinds = [
            ItemKind::Story,
            ItemKind::Task,
            ItemKind::Bug,
            ItemKind::Spike,
        ];
        let next = (self.kind_index() as i32 + delta).rem_euclid(kinds.len() as i32) as usize;
        self.kind = kinds[next];
    }

    fn cycle_sprint(&mut self, delta: i32) {
        let index = (self.sprint.index() as i32 + delta).rem_euclid(3) as usize;
        self.sprint = SprintChoice::from_index(index);
    }
}

#[derive(Debug, Default)]
pub struct BoardView {
    pub board_name: String,
    pub sprint: Option<Sprint>,
    pub items: Vec<Item>,
    pub events: HashMap<i64, Vec<ItemEvent>>,
    pub agent_status: HashMap<String, String>,
    pub filter: String,
    pub filter_mode: bool,
    pub selected_col: usize,
    pub selected_row: usize,
    pub pending_done: Option<String>,
    pub new_item: Option<NewItemForm>,
    pub dropdown: Option<Dropdown>,
    pub status: String,
    pub herdr_version: String,
}

impl BoardView {
    pub fn items_in_column(&self, column: usize) -> Vec<&Item> {
        let status = Status::BOARD[column];
        self.items
            .iter()
            .filter(|item| item.status == status && self.matches_filter(item))
            .collect()
    }

    pub fn matches_filter(&self, item: &Item) -> bool {
        if self.filter.is_empty() {
            return true;
        }

        let query = self.filter.to_ascii_lowercase();
        item.key.to_ascii_lowercase().contains(&query)
            || item.title.to_ascii_lowercase().contains(&query)
            || item
                .agent_name
                .as_deref()
                .unwrap_or_default()
                .to_ascii_lowercase()
                .contains(&query)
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

pub struct App {
    pub view: BoardView,
    pub store: Store,
    pub board: Board,
    pub should_quit: bool,
    pub reload_requested: bool,
    edit_requested: Option<String>,
    long_text_request: Option<TextEditRequest>,
    pending_select: Option<String>,
    last_refresh: Instant,
}

impl App {
    pub fn new(store: Store, board: Board) -> Self {
        let mut app = Self {
            view: BoardView {
                board_name: board.name.clone(),
                ..BoardView::default()
            },
            store,
            board,
            should_quit: false,
            reload_requested: false,
            edit_requested: None,
            long_text_request: None,
            pending_select: None,
            last_refresh: Instant::now(),
        };
        app.reload();
        app
    }

    pub fn refresh_due(&self, interval: Duration) -> bool {
        self.last_refresh.elapsed() >= interval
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

    pub fn reload(&mut self) {
        let herdr = Herdr::new();
        self.view.herdr_version = herdr
            .version()
            .unwrap_or_else(|error| format!("error: {error}"));

        let mut problems = Vec::new();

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
                            status: agent
                                .agent_status
                                .clone()
                                .unwrap_or_else(|| "unknown".to_string()),
                        }
                    })
                    .collect::<Vec<_>>();
                self.view.agent_status = statuses;
                match self.store.apply_agent_states(self.board.id, &updates) {
                    Ok(changes) => {
                        for change in changes {
                            if let Ok(Some(item)) = self.store.get_item(self.board.id, &change.key)
                            {
                                refresh_item_badges(&herdr, &item);
                            }
                        }
                    }
                    Err(error) => problems.push(format!("agent sync: {error}")),
                }
            }
            Err(error) => {
                self.view.agent_status.clear();
                problems.push(format!("agents: {error}"));
            }
        }

        match self.store.current_sprint(self.board.id) {
            Ok(sprint) => self.view.sprint = sprint,
            Err(error) => problems.push(format!("sprint: {error}")),
        }

        match self.store.list_items(
            self.board.id,
            ItemFilter {
                status: None,
                sprint: SprintFilter::All,
            },
        ) {
            Ok(items) => self.view.items = items,
            Err(error) => problems.push(format!("items: {error}")),
        }

        match self.store.events_for_board(self.board.id) {
            Ok(events) => self.view.events = events,
            Err(error) => problems.push(format!("events: {error}")),
        }

        self.view.status = if problems.is_empty() {
            format!("{} items", self.view.items.len())
        } else {
            problems.join(" | ")
        };
        self.view.clamp_selection();
        if let Some(key) = self.pending_select.take() {
            self.select_item(&key);
        }
        self.last_refresh = Instant::now();
    }

    pub fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        if let Some(key) = self.view.pending_done.clone() {
            match code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    match self.store.move_item(self.board.id, &key, Status::Done) {
                        Ok(item) => {
                            refresh_item_badges(&Herdr::new(), &item);
                            self.view.status = format!("{} accepted as Done", item.key);
                            self.view.pending_done = None;
                            self.reload_requested = true;
                        }
                        Err(error) => {
                            self.view.pending_done = None;
                            self.view.status = format!("done: {error}");
                        }
                    }
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    self.view.pending_done = None;
                    self.view.status = "done cancelled".to_string();
                }
                _ => {}
            }
            return;
        }

        if self.view.dropdown.is_some() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc => self.view.dropdown = None,
                KeyCode::Up | KeyCode::Char('k') => {
                    if let Some(dropdown) = &mut self.view.dropdown {
                        let len = dropdown
                            .field
                            .options()
                            .map(|options| options.len())
                            .unwrap_or(1);
                        dropdown.selected = (dropdown.selected + len - 1) % len;
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if let Some(dropdown) = &mut self.view.dropdown {
                        let len = dropdown
                            .field
                            .options()
                            .map(|options| options.len())
                            .unwrap_or(1);
                        dropdown.selected = (dropdown.selected + 1) % len;
                    }
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    let Some(dropdown) = self.view.dropdown.clone() else {
                        return;
                    };
                    self.view.dropdown = None;
                    if let Some(form) = &mut self.view.new_item {
                        form.apply_choice(dropdown.field, dropdown.selected);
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
                    self.view.status = "new item cancelled".to_string();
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

        if self.view.filter_mode {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Enter | KeyCode::Esc => self.view.filter_mode = false,
                KeyCode::Backspace => {
                    self.view.filter.pop();
                    self.view.clamp_selection();
                }
                KeyCode::Char('u') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.view.filter.clear();
                    self.view.clamp_selection();
                }
                KeyCode::Char(character) => {
                    self.view.filter.push(character);
                    self.view.clamp_selection();
                }
                _ => {}
            }
            return;
        }

        match code {
            KeyCode::Char('q') | KeyCode::Esc => self.should_quit = true,
            KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                self.should_quit = true
            }
            KeyCode::Char('r') => self.reload_requested = true,
            KeyCode::Char('s') => self.start_selected(),
            KeyCode::Char('d') => self.request_done(),
            KeyCode::Char('b') => self.block_selected(),
            KeyCode::Char('u') => self.unblock_selected(),
            KeyCode::Char('f') => self.focus_selected_agent(),
            KeyCode::Char('e') => self.request_edit(),
            KeyCode::Char('n') => self.request_new_item(),
            KeyCode::Char('/') => {
                self.view.filter.clear();
                self.view.filter_mode = true;
                self.view.selected_row = 0;
            }
            KeyCode::Char('c') => {
                self.view.filter.clear();
                self.view.clamp_selection();
            }
            KeyCode::Left | KeyCode::Char('h') => {
                self.view.selected_col = self.view.selected_col.saturating_sub(1);
                self.view.selected_row = 0;
            }
            KeyCode::Right | KeyCode::Char('l') => {
                self.view.selected_col = (self.view.selected_col + 1).min(COLUMN_COUNT - 1);
                self.view.selected_row = 0;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.view.selected_row = self.view.selected_row.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let len = self.view.items_in_column(self.view.selected_col).len();
                if len > 0 {
                    self.view.selected_row = (self.view.selected_row + 1).min(len - 1);
                }
            }
            _ => {}
        }
    }

    fn request_new_item(&mut self) {
        self.view.new_item = Some(NewItemForm::default());
        self.view.dropdown = None;
        self.long_text_request = None;
        self.view.status = "new item: type a title".to_string();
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
            self.view.status = "new item: title is required".to_string();
            return;
        }

        let points = match form.points.trim() {
            "" => None,
            value => match value.parse::<u32>() {
                Ok(points) if points <= 100 => Some(points),
                _ => {
                    self.view.status = "new item: points must be 0..=100".to_string();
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
                    self.view.status = "new item: no active sprint".to_string();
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
            workspace_id: None,
            pane_id: None,
            agent_name: None,
        };

        match self.store.create_item(self.board.id, &new, sprint_id) {
            Ok(item) => {
                self.view.new_item = None;
                self.view.filter.clear();
                self.view.status = format!("created {} {}", item.key, item.title);
                self.pending_select = Some(item.key);
                self.reload_requested = true;
            }
            Err(error) => self.view.status = format!("create: {error}"),
        }
    }

    fn select_item(&mut self, key: &str) {
        for column in 0..COLUMN_COUNT {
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
        let Some(key) = self.view.selected_item().map(|item| item.key.clone()) else {
            self.view.status = "no item selected".to_string();
            return;
        };
        self.edit_requested = Some(key);
    }

    fn start_selected(&mut self) {
        let Some(item) = self.view.selected_item().cloned() else {
            self.view.status = "no item selected".to_string();
            return;
        };

        let config = Config::load();
        let agent_kind = config
            .default_agent_kind
            .unwrap_or_else(|| "claude".to_string());

        match start_item(
            &mut self.store,
            &self.board,
            &item,
            &StartOptions {
                agent_kind,
                dry_run: false,
            },
        ) {
            Ok(outcome) => {
                self.view.status = format!("started {} as {}", outcome.key, outcome.agent_name);
                self.reload_requested = true;
            }
            Err(error) => self.view.status = format!("start: {error}"),
        }
    }

    fn request_done(&mut self) {
        let Some((key, status)) = self
            .view
            .selected_item()
            .map(|item| (item.key.clone(), item.status))
        else {
            self.view.status = "no item selected".to_string();
            return;
        };

        if status == Status::Review {
            self.view.pending_done = Some(key);
        } else {
            self.view.status = format!(
                "{} is {}; Done can only be accepted from Review",
                key,
                status.label()
            );
        }
    }

    fn block_selected(&mut self) {
        let Some(key) = self.view.selected_item().map(|item| item.key.clone()) else {
            self.view.status = "no item selected".to_string();
            return;
        };

        match self.store.block_item(self.board.id, &key, None) {
            Ok(item) => {
                refresh_item_badges(&Herdr::new(), &item);
                self.view.status = format!("{} blocked", item.key);
                self.reload_requested = true;
            }
            Err(error) => self.view.status = format!("block: {error}"),
        }
    }

    fn unblock_selected(&mut self) {
        let Some(key) = self.view.selected_item().map(|item| item.key.clone()) else {
            self.view.status = "no item selected".to_string();
            return;
        };

        match self.store.unblock_item(self.board.id, &key, None) {
            Ok(item) => {
                refresh_item_badges(&Herdr::new(), &item);
                self.view.status = format!("{} unblocked", item.key);
                self.reload_requested = true;
            }
            Err(error) => self.view.status = format!("unblock: {error}"),
        }
    }

    fn focus_selected_agent(&mut self) {
        let Some(name) = self
            .view
            .selected_item()
            .and_then(|item| item.agent_name.clone())
        else {
            self.view.status = "selected item has no linked agent".to_string();
            return;
        };

        match Herdr::new().agent_focus(&name) {
            Ok(()) => self.view.status = format!("focused agent {name}"),
            Err(error) => self.view.status = format!("focus: {error}"),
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
