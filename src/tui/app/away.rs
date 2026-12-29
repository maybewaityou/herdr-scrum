//! Sending a Machine away, after the board has said what becomes of its items, and calling it back.

use std::cell::Cell;

use crossterm::event::{KeyCode, KeyModifiers};

use super::App;
use super::view::scroll_by;
use crate::service::away::{SendAway, call_back, send_away};
use crate::tui::ui::{StatusText, status_text};

/// The question whether a Machine is to be sent away.
#[derive(Debug, Clone)]
pub struct AwayDialog {
    pub plan: SendAway,
    /// How far the text is scrolled down.
    pub scroll: Cell<u16>,
}

/// The key for it. It is no letter alone, because those go into the filter of the list.
pub(super) fn is_away_key(code: KeyCode, modifiers: KeyModifiers) -> bool {
    matches!(code, KeyCode::Char('o' | 'O')) && modifiers.contains(KeyModifiers::CONTROL)
}

impl App {
    /// Ask whether the Machine called `name` is to be sent away. If it is away, it is back.
    pub(super) fn send_away_or_call_back(&mut self, name: &str) {
        match SendAway::of(&self.store, name) {
            Ok(plan) if plan.away.is_some() => self.call_back(name),
            Ok(plan) => {
                let scroll = Cell::default();
                self.view.away = Some(AwayDialog { plan, scroll });
            }
            Err(error) => {
                let why = format!("{error:#}");
                self.close_machines();
                self.view.error(status_text!("{}: {}", name, why));
            }
        }
    }

    /// Nothing is left to say about a Machine but how it is now, which the board shows.
    fn close_machines(&mut self) {
        self.view.away = None;
        self.view.machine_picker = None;
        self.view.take_back = None;
        self.reload_requested = true;
    }

    fn call_back(&mut self, name: &str) {
        let called = call_back(&mut self.store, name);
        self.close_machines();
        match called {
            Ok(_) => self
                .view
                .info(status_text!("{} is back and gets items again", name)),
            Err(error) => {
                let why = format!("{error:#}");
                self.view.error(status_text!("{}: {}", name, why));
            }
        }
    }

    /// The items may have gone on since.
    pub(super) fn refresh_away(&mut self) -> Option<StatusText> {
        let dialog = self.view.away.as_mut()?;
        match SendAway::of(&self.store, &dialog.plan.machine) {
            Ok(plan) => {
                dialog.plan = plan;
                None
            }
            Err(error) => {
                let name = self.view.away.take()?.plan.machine;
                Some(status_text!("{}: {}", name, format_args!("{error:#}")))
            }
        }
    }

    pub(super) fn key_away(&mut self, code: KeyCode) {
        let Some(dialog) = &self.view.away else {
            return;
        };
        let name = dialog.plan.machine.clone();
        match code {
            KeyCode::Char('y' | 'Y') => self.send_away(&name, false),
            KeyCode::Char('k' | 'K') if !dialog.plan.unfinished.is_empty() => {
                self.send_away(&name, true);
            }
            // What the question was asked from is still open.
            KeyCode::Char('n' | 'N') | KeyCode::Esc => self.view.away = None,
            KeyCode::Up => scroll_by(&dialog.scroll, -1),
            KeyCode::Down => scroll_by(&dialog.scroll, 1),
            KeyCode::PageUp => scroll_by(&dialog.scroll, -10),
            KeyCode::PageDown => scroll_by(&dialog.scroll, 10),
            _ => {}
        }
    }

    fn send_away(&mut self, name: &str, keep: bool) {
        let sent = send_away(&mut self.store, &self.config, name, keep);
        self.close_machines();
        let sent = match sent {
            Ok(sent) => sent,
            Err(error) => {
                let why = format!("{error:#}");
                self.view.error(status_text!("{}: {}", name, why));
                return;
            }
        };
        let mut status = if keep {
            status_text!("{} gets no new items; it finishes what it has", name)
        } else if sent.handed_over.is_empty() {
            status_text!("{} is away and gets no items", name)
        } else {
            let items = sent.handed_over.join(", ");
            status_text!(
                "{} is away; on their way to another machine: {}",
                name,
                items
            )
        };
        for warning in &sent.progress.warnings {
            status.push(StatusText::from(warning));
        }
        if !sent.is_seen_to {
            status.push(status_text!(
                "the background timer does not run; `herdr-scrum watch install` starts it"
            ));
        }
        self.view.info(status);
    }
}
