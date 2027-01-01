//! Taking an item back from the Machine that it is at, after the board has said what follows
//! from that.

use crossterm::event::{KeyCode, KeyModifiers};

use super::App;
use super::away::is_away_key;
use super::machine_form::is_look_key;
use crate::domain::Item;
use crate::service::take_back::{TakeBack, take_back};
use crate::store::StoreError;
use crate::tui::ui::{StatusText, status_text};

/// The question whether an item is to be taken back.
#[derive(Debug, Clone)]
pub struct TakeBackDialog {
    pub item_key: String,
    /// `None` once the item is not at another Machine any more, for example because it is Done.
    pub there: Option<TakeBack>,
}

impl App {
    /// Ask whether `item` is to be taken back. `false` if it is not at another Machine.
    pub(super) fn ask_to_take_back(&mut self, item: &Item) -> bool {
        match TakeBack::of(&self.store, &self.board, item) {
            Ok(None) => false,
            Ok(there) => {
                self.view.take_back = Some(TakeBackDialog {
                    item_key: item.key.clone(),
                    there,
                });
                true
            }
            Err(error) => {
                self.view.error(status_text!("take back: {}", error));
                true
            }
        }
    }

    /// The Machine may have come online or reported since. The dialog stays open in any case:
    /// the next key is meant for it.
    pub(super) fn refresh_take_back(&mut self) -> Option<StatusText> {
        let dialog = self.view.take_back.as_mut()?;
        let item = self.store.get_item(self.board.id, &dialog.item_key);
        let there = item.and_then(|item| match item {
            Some(item) => TakeBack::of(&self.store, &self.board, &item),
            None => Ok(None),
        });
        match there {
            Ok(there) => {
                dialog.there = there;
                None
            }
            Err(error) => Some(status_text!("take back: {}", error)),
        }
    }

    pub(super) fn key_take_back(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        let quit = self.view.keymap.is_quit(code);
        let Some(dialog) = &self.view.take_back else {
            return;
        };
        if let Some(there) = &dialog.there
            && is_away_key(code, modifiers)
        {
            let machine = there.machine.clone();
            self.send_away_or_call_back(&machine);
            return;
        }
        if let Some(there) = &dialog.there
            && is_look_key(code, modifiers)
        {
            let machine = there.machine.clone();
            self.open_machine_form(&machine);
            return;
        }
        let is_there = dialog.there.is_some();
        let key = dialog.item_key.clone();
        if quit || code == KeyCode::Esc {
            self.view.take_back = None;
            if is_there {
                self.view.info(status_text!("{} stays where it is", key));
            }
            return;
        }
        match code {
            KeyCode::Char('y') | KeyCode::Char('Y') if is_there => {
                self.view.take_back = None;
                self.take_back_item(key);
            }
            KeyCode::Char('n') | KeyCode::Char('N') if is_there => {
                self.view.take_back = None;
                self.view.info(status_text!("{} stays where it is", key));
            }
            _ => {}
        }
    }

    fn take_back_item(&mut self, key: String) {
        // Whatever comes of it, the card may look different now.
        self.reload_requested = true;
        self.pending_select = Some(key.clone());
        let keys = std::slice::from_ref(&key);
        let taken = match take_back(&mut self.store, &self.board, &self.config, keys) {
            Ok(taken) => taken,
            Err(error) => {
                let over = matches!(error.downcast_ref(), Some(StoreError::NotDispatched(_)));
                let why = self.explain(&error);
                self.view.error(if over {
                    StatusText::verbatim(why)
                } else {
                    status_text!("take back: {}", why)
                });
                return;
            }
        };
        let machine = taken.from.first().map_or("", |from| &from.machine);
        let shown = self.view.display_name(machine).to_string();
        let mut status = status_text!("{} is taken back from {}; it is Ready now", key, shown);
        for (_, note) in &taken.saved {
            status.push(StatusText::in_board(&self.view, note));
        }
        for warning in taken.progress.warnings {
            status.push(StatusText::in_board(&self.view, &warning));
        }
        self.view.info(status);
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use ratatui::layout::{Position, Rect};

    use super::*;

    use crate::domain::Status;
    use crate::store::dispatched_to_mini;
    use crate::tui::app::Target;
    use crate::tui::app::test_support::*;
    use crate::tui::app::view::Modal;

    /// The board of the Main Machine. The selected item is at `mini`.
    fn board() -> (App, String) {
        let mut app = test_app();
        let board = app.board.clone();
        let key = dispatched_to_mini(&mut app.store, &board).key;
        load_all_items(&mut app);
        app.select_item(&key);
        (app, key)
    }

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(code, KeyModifiers::NONE);
    }

    fn item(app: &App, key: &str) -> Item {
        let item = app.store.get_item(app.board.id, key).expect("look up");
        item.expect("the item")
    }

    #[test]
    fn the_assign_key_takes_an_item_back_from_its_machine() {
        let (mut app, key) = board();
        for no in [KeyCode::Esc, KeyCode::Char('n')] {
            press(&mut app, KeyCode::Char('M'));
            assert_eq!(app.view.active_modal(), Some(Modal::TakeBack));
            // Nothing but `y` takes it back, above all not the key of a habit.
            press(&mut app, KeyCode::Enter);
            assert_eq!(app.view.active_modal(), Some(Modal::TakeBack));
            press(&mut app, no);
            assert_eq!(app.view.active_modal(), None);
            assert_eq!(app.view.status, format!("{key} stays where it is").as_str());
            assert_eq!(item(&app, &key).machine.as_deref(), Some("mini"));
        }

        press(&mut app, KeyCode::Char('M'));
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(app.view.active_modal(), None);
        assert_eq!(
            app.view.status,
            format!("{key} is taken back from mini; it is Ready now").as_str()
        );
        let taken = item(&app, &key);
        assert_eq!((taken.status, taken.machine), (Status::Ready, None));

        // Now the same key assigns it.
        app.reload();
        assert_eq!(app.view.selected_item().expect("selected").key, key);
        press(&mut app, KeyCode::Char('M'));
        assert_eq!(app.view.active_modal(), Some(Modal::Machines));
    }

    /// Without a keyboard, there is no `y`.
    #[test]
    fn an_item_is_taken_back_with_two_taps() {
        let (mut app, key) = board();
        // Herdr and the hub are not there, but the footer only shows the key with Machines.
        app.view.machines.insert("mini".to_string());
        for screen in [Rect::new(0, 0, 80, 24), Rect::new(0, 0, 40, 24)] {
            let mut now = Instant::now();
            let mut tap = |app: &mut App, code| {
                let _ = hints_on(app, screen);
                let target = Target::Key(code, KeyModifiers::NONE);
                let hits = |at: &Position| app.view.targets.borrow().at(at.x, at.y) == Some(target);
                let at = screen.positions().find(hits).expect("something to tap");
                now += Duration::from_secs(1);
                assert!(click_on(app, screen, at.into(), now));
            };
            tap(&mut app, KeyCode::Char('M'));
            assert_eq!(app.view.active_modal(), Some(Modal::TakeBack));
            tap(&mut app, KeyCode::Esc);
            assert_eq!(app.view.active_modal(), None);
            assert_eq!(item(&app, &key).machine.as_deref(), Some("mini"));
            if screen.width < 80 {
                tap(&mut app, KeyCode::Char('M'));
                tap(&mut app, KeyCode::Char('y'));
                assert_eq!(app.view.active_modal(), None);
                let taken = item(&app, &key);
                assert_eq!((taken.status, taken.machine), (Status::Ready, None));
            }
        }
    }

    /// The list of the Machines does not open for this item, so this is the only way from it.
    #[test]
    fn the_question_leads_to_how_the_machine_is_shown() {
        let (mut app, key) = board();
        press(&mut app, KeyCode::Char('M'));
        app.handle_key(KeyCode::Char('e'), KeyModifiers::CONTROL);
        let form = app.view.machine_form.as_ref().expect("the form");
        assert_eq!(form.machine, "mini");
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.view.active_modal(), Some(Modal::TakeBack));
        assert_eq!(item(&app, &key).machine.as_deref(), Some("mini"));
    }

    /// The next key is meant for the question, so it stays even if there is nothing to ask.
    #[test]
    fn the_question_follows_what_happens_meanwhile() {
        let (mut app, key) = board();
        press(&mut app, KeyCode::Char('M'));
        let board = app.board.id;
        let keys = [key.clone()];
        app.store.take_back(board, &keys).expect("in a terminal");
        app.reload();
        assert_eq!(app.view.active_modal(), Some(Modal::TakeBack));
        assert!(app.view.take_back.as_ref().expect("open").there.is_none());
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(app.view.active_modal(), Some(Modal::TakeBack));
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.view.active_modal(), None);

        // The board has not noticed it yet.
        let (mut app, key) = self::board();
        press(&mut app, KeyCode::Char('M'));
        let keys = [key.clone()];
        app.store.take_back(board, &keys).expect("in a terminal");
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(
            app.view.status,
            format!("{key} is not at another machine").as_str()
        );
    }

    #[test]
    fn a_refusal_says_which_key_takes_the_item_back() {
        let (mut app, key) = board();
        app.view.marked.insert(key.clone());
        press(&mut app, KeyCode::Char('M'));
        if app.view.active_modal() == Some(Modal::Machines) {
            // Nobody else has it, so the list ends with the way to assign it to nobody.
            press(&mut app, KeyCode::Up);
            press(&mut app, KeyCode::Enter);
        }
        assert!(
            app.view
                .status
                .contains(&format!("{key} has been dispatched to mini"))
                && app
                    .view
                    .status
                    .contains("take it back first (select it and press M)"),
            "{}",
            app.view.status
        );
        assert_eq!(item(&app, &key).machine.as_deref(), Some("mini"));
    }

    #[test]
    fn closing_the_sprint_says_how_many_items_come_back() {
        let (mut app, key) = board();
        let board = app.board.id;
        app.store
            .start_sprint(board, "s1", 14, None)
            .expect("sprint");
        let sprint = app.store.current_sprint(board).expect("look up");
        let sprint = Some(sprint.expect("s1").id);
        app.store
            .set_item_sprint(board, &key, sprint)
            .expect("plan");
        app.request_close_sprint();
        let preview = app.view.pending_close_sprint.clone().expect("the question");
        assert_eq!((preview.carryover_count, preview.elsewhere_count), (1, 1));
        app.confirm_close_sprint();
        let returned = item(&app, &key);
        assert_eq!((returned.status, returned.machine), (Status::Backlog, None));
    }
}
