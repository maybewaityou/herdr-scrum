use crossterm::event::{KeyCode, KeyModifiers};

use crate::herdr::Herdr;
use crate::herdr::dto::{Agent, Workspace};

pub const COLUMN_COUNT: usize = 6;

#[derive(Debug)]
pub struct App {
    pub workspaces: Vec<Workspace>,
    pub agents: Vec<Agent>,
    pub herdr_version: String,
    pub status: String,
    pub selected_col: usize,
    pub selected_row: usize,
    pub should_quit: bool,
    pub reload_requested: bool,
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    pub fn new() -> Self {
        Self {
            workspaces: Vec::new(),
            agents: Vec::new(),
            herdr_version: "unknown".to_string(),
            status: "not loaded".to_string(),
            selected_col: 0,
            selected_row: 0,
            should_quit: false,
            reload_requested: false,
        }
    }

    pub fn reload(&mut self, herdr: &Herdr) {
        match herdr.version() {
            Ok(version) => self.herdr_version = version,
            Err(error) => self.herdr_version = format!("error: {error}"),
        }

        let mut problems = Vec::new();

        match herdr.workspaces() {
            Ok(list) => self.workspaces = list.workspaces,
            Err(error) => problems.push(format!("workspaces: {error}")),
        }

        match herdr.agents() {
            Ok(list) => self.agents = list.agents,
            Err(error) => problems.push(format!("agents: {error}")),
        }

        if problems.is_empty() {
            self.status = format!(
                "{} workspaces · {} agents",
                self.workspaces.len(),
                self.agents.len()
            );
        } else {
            self.status = problems.join(" | ");
        }
    }

    pub fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        match code {
            KeyCode::Char('q') | KeyCode::Esc => self.should_quit = true,
            KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                self.should_quit = true
            }
            KeyCode::Char('r') => self.reload_requested = true,
            KeyCode::Left | KeyCode::Char('h') => {
                self.selected_col = self.selected_col.saturating_sub(1)
            }
            KeyCode::Right | KeyCode::Char('l') => {
                self.selected_col = (self.selected_col + 1).min(COLUMN_COUNT - 1)
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.selected_row = self.selected_row.saturating_sub(1)
            }
            KeyCode::Down | KeyCode::Char('j') => self.selected_row += 1,
            _ => {}
        }
    }
}
