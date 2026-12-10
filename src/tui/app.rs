use std::collections::HashMap;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers};

use crate::config::Config;
use crate::domain::{Board, Item, ItemEvent, ItemKind, NewItem, Sprint, Status};
use crate::herdr::Herdr;
use crate::service::{StartOptions, refresh_item_badges, start_item};
use crate::store::{AgentStateUpdate, ItemFilter, SprintFilter, Store};

pub const COLUMN_COUNT: usize = 6;

#[derive(Debug, Default, Clone)]
pub struct NewItemForm {
    pub title: String,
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

        if self.view.new_item.is_some() {
            match code {
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    self.should_quit = true;
                }
                KeyCode::Esc => {
                    self.view.new_item = None;
                    self.view.status = "new item cancelled".to_string();
                }
                KeyCode::Enter => self.create_item_from_form(),
                KeyCode::Backspace => {
                    if let Some(form) = &mut self.view.new_item {
                        form.title.pop();
                    }
                }
                KeyCode::Char(character) => {
                    if let Some(form) = &mut self.view.new_item {
                        form.title.push(character);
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
        self.view.status = "new item: type a title".to_string();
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

        let sprint_id = self
            .store
            .current_sprint(self.board.id)
            .ok()
            .flatten()
            .map(|sprint| sprint.id);
        let new = NewItem {
            kind: ItemKind::Task,
            title: title.clone(),
            description: None,
            acceptance: None,
            priority: 3,
            points: None,
            labels: Vec::new(),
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
