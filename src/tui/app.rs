use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyModifiers};

use crate::domain::{Board, Item, ItemEvent, Sprint, Status};
use crate::herdr::Herdr;
use crate::store::{ItemFilter, SprintFilter, Store};

pub const COLUMN_COUNT: usize = 6;

#[derive(Debug, Default)]
pub struct BoardView {
    pub board_name: String,
    pub sprint: Option<Sprint>,
    pub items: Vec<Item>,
    pub events: HashMap<i64, Vec<ItemEvent>>,
    pub selected_col: usize,
    pub selected_row: usize,
    pub status: String,
    pub herdr_version: String,
}

impl BoardView {
    pub fn items_in_column(&self, column: usize) -> Vec<&Item> {
        let status = Status::BOARD[column];
        self.items
            .iter()
            .filter(|item| item.status == status)
            .collect()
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
        };
        app.reload();
        app
    }

    pub fn reload(&mut self) {
        let herdr = Herdr::new();
        self.view.herdr_version = herdr
            .version()
            .unwrap_or_else(|error| format!("error: {error}"));

        let mut problems = Vec::new();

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
    }

    pub fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        match code {
            KeyCode::Char('q') | KeyCode::Esc => self.should_quit = true,
            KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                self.should_quit = true
            }
            KeyCode::Char('r') => self.reload_requested = true,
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
}
