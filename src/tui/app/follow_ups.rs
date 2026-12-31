//! The list of Follow-ups, where the human decides about them.

use std::cell::Cell;

use crossterm::event::KeyCode;

use super::App;
use super::view::{BoardView, scroll_by};
use crate::domain::FollowUp;
use crate::service::file_follow_up;
use crate::tui::ui::{StatusText, status_text};

/// The list as the human sees it. What is in it comes from [`BoardView::follow_ups`],
/// which every reload renews.
#[derive(Debug, Clone, Default)]
pub struct FollowUpsView {
    /// The id of the selected one, or of the one that the human has just decided about. If
    /// it is no longer shown, the next one is selected: see
    /// [`BoardView::selected_follow_up`]. Showing all of them leads back to it, so that a
    /// wrong key press is quickly put right.
    pub selected: i64,
    /// Show those too that the human has decided about.
    pub all: bool,
    /// Only drawing knows how many lines the text takes, so it keeps this in range and
    /// brings the selected one into view when asked to.
    pub scroll: Cell<u16>,
    pub show_selected: Cell<bool>,
    pub message: Option<StatusText>,
}

impl BoardView {
    /// What the list shows, oldest first.
    pub fn listed_follow_ups(&self) -> Vec<&FollowUp> {
        let all = self.follow_up_list.as_ref().is_some_and(|list| list.all);
        let follow_ups = self.follow_ups.iter();
        follow_ups.filter(|it| all || it.is_open()).collect()
    }

    /// The selected one of [`Self::listed_follow_ups`], by its index.
    pub fn selected_follow_up(&self) -> Option<usize> {
        let selected = self.follow_up_list.as_ref()?.selected;
        let listed = self.listed_follow_ups();
        let next = listed.iter().position(|it| it.id >= selected);
        next.or(listed.len().checked_sub(1))
    }

    /// Select one, and bring it into view.
    pub(super) fn show_follow_up(&mut self, id: i64) {
        if let Some(list) = &mut self.follow_up_list {
            list.selected = id;
            list.show_selected.set(true);
        }
    }
}

impl App {
    pub(super) fn open_follow_ups(&mut self) {
        self.view.follow_up_list = Some(FollowUpsView::default());
        self.reload_follow_ups();
    }

    /// Read them again. A failure takes the place of what the list had to say.
    fn reload_follow_ups(&mut self) {
        match self.store.follow_ups(self.board.id) {
            Ok(follow_ups) => self.view.follow_ups = follow_ups,
            Err(error) => self.say_in_follow_ups(status_text!("follow-ups: {}", error)),
        }
    }

    fn say_in_follow_ups(&mut self, message: StatusText) {
        if let Some(list) = &mut self.view.follow_up_list {
            list.message = Some(message);
        }
    }

    pub(super) fn key_follow_ups(&mut self, code: KeyCode) {
        let quit = self.view.keymap.is_quit(code);
        if matches!(code, KeyCode::Char('n' | 'x')) && !quit && self.guard_on_main_machine() {
            return;
        }
        let Some(list) = &mut self.view.follow_up_list else {
            return;
        };
        list.message = None;
        let close = quit || code == KeyCode::Esc || code == KeyCode::Char('O');
        match code {
            _ if close => {
                self.view.follow_up_list = None;
            }
            KeyCode::Up | KeyCode::Char('k') => self.select_follow_up(-1),
            KeyCode::Down | KeyCode::Char('j') => self.select_follow_up(1),
            KeyCode::PageUp => scroll_by(&list.scroll, -10),
            KeyCode::PageDown => scroll_by(&list.scroll, 10),
            KeyCode::Char('a') => {
                list.all = !list.all;
                list.show_selected.set(true);
            }
            KeyCode::Char('n') => self.file_selected_follow_up(),
            KeyCode::Char('x') => self.dismiss_selected_follow_up(),
            _ => {}
        }
    }

    fn select_follow_up(&mut self, step: isize) {
        let Some(selected) = self.view.selected_follow_up() else {
            return;
        };
        let listed = self.view.listed_follow_ups();
        let next = selected.saturating_add_signed(step).min(listed.len() - 1);
        let id = listed[next].id;
        self.view.show_follow_up(id);
    }

    fn file_selected_follow_up(&mut self) {
        self.decide_follow_up(|app, id| {
            let item = file_follow_up(&mut app.store, &app.board, id)?;
            // Its card is new on the board behind the list.
            app.reload_requested = true;
            Ok(status_text!("{} added to the Product Backlog", item.key))
        });
    }

    fn dismiss_selected_follow_up(&mut self) {
        self.decide_follow_up(|app, id| {
            app.store.dismiss_follow_up(app.board.id, id)?;
            Ok(status_text!("#{} dismissed", id))
        });
    }

    fn decide_follow_up(
        &mut self,
        decide: impl FnOnce(&mut Self, i64) -> anyhow::Result<StatusText>,
    ) {
        let Some(selected) = self.view.selected_follow_up() else {
            return;
        };
        let follow_up = self.view.listed_follow_ups()[selected];
        let id = follow_up.id;
        let message = match &follow_up.filed_as {
            Some(key) => status_text!("#{} is already filed as {}", id, key),
            None => decide(self, id)
                .unwrap_or_else(|error| status_text!("follow-ups: {}", format_args!("{error:#}"))),
        };
        self.say_in_follow_ups(message);
        self.reload_follow_ups();
        self.view.show_follow_up(id);
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::KeyModifiers;

    use super::*;
    use crate::domain::{FollowUpState, Status};
    use crate::store::NewReport;
    use crate::tui::app::Modal;
    use crate::tui::app::test_support::*;

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(code, KeyModifiers::NONE);
    }

    /// S-1 is in Review and has left `texts` for later. The list is open.
    fn app_with(texts: &[&str]) -> App {
        let mut app = test_app();
        let board = app.board.id;
        let new = sample_new_item("upload");
        let key = app.store.create_item(board, &new, None).unwrap().key;
        for status in [Status::Ready, Status::InProgress] {
            app.store.move_item(board, &key, status).unwrap();
        }
        let follow_ups: Vec<String> = texts.iter().map(|text| text.to_string()).collect();
        let report = NewReport {
            summary: "done",
            follow_ups: &follow_ups,
        };
        app.store
            .report_completion(board, &key, report, None)
            .unwrap();
        press(&mut app, KeyCode::Char('O'));
        assert_eq!(app.view.active_modal(), Some(Modal::FollowUps));
        app
    }

    fn selected(app: &App) -> Option<&str> {
        let index = app.view.selected_follow_up()?;
        Some(&app.view.listed_follow_ups()[index].text)
    }

    fn message(app: &App) -> &str {
        let list = app.view.follow_up_list.as_ref().expect("the list");
        list.message.as_deref().unwrap_or_default()
    }

    fn states(app: &App) -> Vec<FollowUpState> {
        app.view.follow_ups.iter().map(|it| it.state).collect()
    }

    #[test]
    fn a_follow_up_becomes_an_item_or_is_dismissed() {
        use FollowUpState::{Dismissed, Filed, Open};
        let mut app = app_with(&["no limit", "slow", "rename it"]);
        assert_eq!(selected(&app), Some("no limit"));

        press(&mut app, KeyCode::Char('n'));
        assert_eq!(message(&app), "S-2 added to the Product Backlog");
        assert!(app.reload_requested, "the card is new");
        let item = app.store.get_item(app.board.id, "S-2").unwrap().unwrap();
        assert_eq!(
            (item.title.as_str(), item.status),
            ("no limit", Status::Backlog)
        );
        // On to the next one, so that the list can be worked off.
        assert_eq!(selected(&app), Some("slow"));

        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        assert_eq!((message(&app), selected(&app)), ("", Some("rename it")));
        press(&mut app, KeyCode::Char('x'));
        assert_eq!(message(&app), "#3 dismissed");
        assert_eq!(states(&app), [Filed, Open, Dismissed]);
        // It was the last one.
        assert_eq!(selected(&app), Some("slow"));

        // A wrong key press can be put right.
        press(&mut app, KeyCode::Char('a'));
        assert_eq!(selected(&app), Some("rename it"));
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(message(&app), "S-3 added to the Product Backlog");
        assert_eq!(states(&app), [Filed, Open, Filed]);

        // What has become an item stays that way.
        press(&mut app, KeyCode::Char('k'));
        press(&mut app, KeyCode::Char('k'));
        assert_eq!(selected(&app), Some("no limit"));
        for key in ['n', 'x'] {
            press(&mut app, KeyCode::Char(key));
            assert_eq!(message(&app), "#1 is already filed as S-2");
        }
        assert!(app.store.get_item(app.board.id, "S-4").unwrap().is_none());

        press(&mut app, KeyCode::Esc);
        assert_eq!(app.view.active_modal(), None);
    }

    #[test]
    fn the_keys_do_nothing_in_an_empty_list() {
        let mut app = app_with(&[]);
        for key in ['n', 'x', 'j', 'k', 'a'] {
            press(&mut app, KeyCode::Char(key));
            assert_eq!((selected(&app), message(&app)), (None, ""));
        }
        press(&mut app, KeyCode::Char('O'));
        assert_eq!(app.view.active_modal(), None);
        assert!(app.store.get_item(app.board.id, "S-2").unwrap().is_none());
    }

    #[test]
    fn what_another_process_decided_is_not_done_again() {
        let mut app = app_with(&["no limit", "slow"]);
        let first = app.view.follow_ups[0].id;
        file_follow_up(&mut app.store, &app.board, first).unwrap();

        // The list does not know about it yet.
        assert!(app.view.follow_ups[0].is_open());
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(
            message(&app),
            "follow-ups: follow-up #1 is already filed as S-2"
        );
        assert_eq!(selected(&app), Some("slow"));
        assert!(app.store.get_item(app.board.id, "S-3").unwrap().is_none());
    }
}
