//! The list behind `⋯ More` in the last line: all that can be done now, for whoever has no keyboard
//! and a window too narrow for every hint.
//!
//! Its lines are the hints themselves, taken anew for each frame, so they follow what becomes of the
//! item. What is kept is what the human has opened the list for: if that is something else by now,
//! the list closes and says so, and nothing is done to another item.

use std::collections::BTreeSet;

use crossterm::event::{KeyCode, KeyModifiers};

use super::App;
use super::mouse::Selection;
use super::targets::Target;
use super::view::{BoardView, Modal};
use crate::tui::ui::{self, StatusText, status_text};

/// The open list.
#[derive(Debug)]
pub struct More {
    about: About,
    /// The key of the line that is selected. Until one is chosen, or if that line is gone, it is
    /// the first one.
    selected: Option<(KeyCode, KeyModifiers)>,
}

/// What the lines are about.
#[derive(Debug, PartialEq)]
enum About {
    Board {
        item: Option<String>,
        marked: BTreeSet<String>,
    },
    /// An overlay, and what is selected in there.
    Overlay(Modal, Option<Selection>),
}

impl BoardView {
    /// The overlay that the list is about, or would be. `None` if that is the board itself.
    pub fn below_more(&self) -> Option<Modal> {
        let mut open = self.open_modals().into_iter();
        open.find(|modal| *modal != Modal::More)
    }

    /// The list for what is on top now.
    pub fn new_more(&self) -> More {
        More {
            about: self.about(),
            selected: None,
        }
    }

    fn about(&self) -> About {
        match self.below_more() {
            None => About::Board {
                item: self.selected_item().map(|item| item.key.clone()),
                marked: self.marked.iter().cloned().collect(),
            },
            // Its hints are for the whole document, and a draft brings other actions at any time.
            Some(modal @ Modal::Retro) => About::Overlay(modal, None),
            Some(modal) => About::Overlay(modal, self.selected_in(modal)),
        }
    }

    /// Why the open list has to close: it is not about the same any more.
    fn why_more_is_outdated(&self) -> Option<StatusText> {
        let (before, now) = (&self.more.as_ref()?.about, &self.about());
        if before == now {
            return None;
        }
        Some(match (before, now) {
            (About::Board { item: before, .. }, About::Board { item: now, .. })
                if before != now =>
            {
                match before {
                    Some(key) => status_text!("closed the list: {} is no longer selected", key),
                    None => status_text!("closed the list: something else is selected by now"),
                }
            }
            (About::Board { .. }, About::Board { .. }) => {
                status_text!("closed the list: other items are marked by now")
            }
            (About::Overlay(before, _), About::Overlay(now, _)) if before == now => {
                status_text!("closed the list: something else is selected by now")
            }
            _ => status_text!("closed the list: something else is open by now"),
        })
    }

    /// The selected line, and how many there are.
    pub fn lines_of_more(&self) -> Option<(usize, usize)> {
        let selected = self.more.as_ref()?.selected;
        let keys = ui::keys_behind_more(self);
        let row = keys.iter().position(|key| Some(*key) == selected);
        (!keys.is_empty()).then_some((row.unwrap_or(0), keys.len()))
    }

    pub fn select_line_of_more(&mut self, row: usize) -> Option<()> {
        let key = ui::keys_behind_more(self).get(row).copied()?;
        self.more.as_mut()?.selected = Some(key);
        Some(())
    }
}

impl App {
    pub(super) fn open_more(&mut self) {
        if self.notice_deleted_boards() {
            return;
        }
        self.view.clear_status();
        self.view.asks_to_discard = false;
        self.view.more = Some(self.view.new_more());
        self.let_go_of_scroll();
    }

    /// Close the list if it is not about the same any more, and say so. Returns whether it was
    /// closed.
    pub(super) fn close_outdated_more(&mut self) -> bool {
        let Some(why) = self.view.why_more_is_outdated() else {
            return false;
        };
        self.close_more();
        self.view.info(why);
        true
    }

    fn close_more(&mut self) {
        self.view.more = None;
        self.let_go_of_scroll();
    }

    /// The keys of the lines do what they always do, without a click on theirs.
    pub(super) fn key_more(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        if code == KeyCode::Esc || self.view.keymap.is_quit(code) {
            self.close_more();
            return;
        }
        let keys = ui::keys_behind_more(&self.view);
        let has_control = |modifiers: KeyModifiers| modifiers.contains(KeyModifiers::CONTROL);
        let key = match code {
            // That of a line, such as `⏎ Full details`, is for the selected one here.
            KeyCode::Enter => {
                let selected = self.view.lines_of_more().map(|(row, _)| row);
                selected.and_then(|row| keys.get(row))
            }
            _ => keys
                .iter()
                .find(|(key, with)| *key == code && has_control(*with) == has_control(modifiers)),
        };
        if let Some((code, modifiers)) = key.copied() {
            if !self.close_outdated_more() {
                self.close_more();
                self.dispatch_key(code, modifiers);
            }
            return;
        }
        let Some((row, rows)) = self.view.lines_of_more() else {
            return;
        };
        let row = match code {
            KeyCode::Up | KeyCode::Char('k') => (row + rows - 1) % rows,
            KeyCode::Down | KeyCode::Char('j') => (row + 1) % rows,
            KeyCode::Home => 0,
            KeyCode::End => rows - 1,
            KeyCode::PageUp | KeyCode::PageDown => {
                let Some(top) = self.next_page_of_more(code == KeyCode::PageDown) else {
                    return;
                };
                let mut tops = self.view.list_tops.borrow_mut();
                tops.insert(Modal::More, top);
                top.min(rows - 1)
            }
            _ => return,
        };
        self.view.select_line_of_more(row);
    }

    /// The line that the next page begins with, or the one before. Only the last frame knows how
    /// many lines there is room for.
    fn next_page_of_more(&self, down: bool) -> Option<usize> {
        let (first, last) = self.view.targets.borrow().entries()?;
        Some(if down {
            last + 1
        } else {
            first.saturating_sub(last + 1 - first)
        })
    }

    /// A click on a line is one on its hint.
    pub(super) fn click_more(&mut self, row: usize) {
        let key = ui::keys_behind_more(&self.view).get(row).copied();
        let Some((code, modifiers)) = key else {
            return;
        };
        if self.close_outdated_more() {
            return;
        }
        self.close_more();
        match self.view.text_behind(Target::Key(code, modifiers)) {
            Some(text) => self.open_text_box(text),
            None => self.click_key(code, modifiers),
        }
    }
}
