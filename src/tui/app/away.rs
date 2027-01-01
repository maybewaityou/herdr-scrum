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
        match SendAway::of(&self.store, &self.config, name) {
            Ok(plan) if plan.away.is_some() => self.call_back(name),
            Ok(plan) => {
                let scroll = Cell::default();
                self.view.away = Some(AwayDialog { plan, scroll });
            }
            Err(error) => {
                let why = format!("{error:#}");
                let shown = self.config.display_name(name).to_string();
                self.close_machines();
                self.view.error(status_text!("{}: {}", shown, why));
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
        let shown = self.config.display_name(name).to_string();
        self.close_machines();
        match called {
            Ok(_) => self
                .view
                .info(status_text!("{} is back and gets items again", shown)),
            Err(error) => {
                let why = format!("{error:#}");
                self.view.error(status_text!("{}: {}", shown, why));
            }
        }
    }

    /// The items may have gone on since.
    pub(super) fn refresh_away(&mut self) -> Option<StatusText> {
        let dialog = self.view.away.as_mut()?;
        match SendAway::of(&self.store, &self.config, &dialog.plan.machine) {
            Ok(plan) => {
                dialog.plan = plan;
                None
            }
            Err(error) => {
                let name = self.view.away.take()?.plan.machine;
                let shown = self.config.display_name(&name).to_string();
                Some(status_text!("{}: {}", shown, format_args!("{error:#}")))
            }
        }
    }

    pub(super) fn key_away(&mut self, code: KeyCode) {
        let quit = self.view.keymap.is_quit(code);
        let Some(dialog) = &self.view.away else {
            return;
        };
        let name = dialog.plan.machine.clone();
        if quit || matches!(code, KeyCode::Char('n' | 'N') | KeyCode::Esc) {
            // What the question was asked from is still open.
            self.view.away = None;
            return;
        }
        match code {
            KeyCode::Char('y' | 'Y') => self.send_away(&name, false),
            KeyCode::Char('k' | 'K') if dialog.plan.hands_over() => {
                self.send_away(&name, true);
            }
            KeyCode::Up => scroll_by(&dialog.scroll, -1),
            KeyCode::Down => scroll_by(&dialog.scroll, 1),
            KeyCode::PageUp => scroll_by(&dialog.scroll, -10),
            KeyCode::PageDown => scroll_by(&dialog.scroll, 10),
            _ => {}
        }
    }

    fn send_away(&mut self, name: &str, keep: bool) {
        let sent = send_away(&mut self.store, &self.config, name, keep);
        let shown = self.config.display_name(name).to_string();
        self.close_machines();
        let sent = match sent {
            Ok(sent) => sent,
            Err(error) => {
                let why = format!("{error:#}");
                self.view.error(status_text!("{}: {}", shown, why));
                return;
            }
        };
        let items = sent.handed_over.join(", ");
        let mut status = if items.is_empty() && !sent.staying.is_empty() {
            status_text!("{} gets no new items; it finishes what it has", shown)
        } else if items.is_empty() {
            status_text!("{} is away and gets no items", shown)
        } else if !sent.staying.is_empty() {
            let staying = sent.staying.join(", ");
            status_text!(
                "{} is away; on their way to another machine: {}; finished there: {}",
                shown,
                items,
                staying
            )
        } else {
            status_text!(
                "{} is away; on their way to another machine: {}",
                shown,
                items
            )
        };
        for warning in &sent.progress.warnings {
            status.push(StatusText::in_config(&self.config, warning));
        }
        if !sent.is_seen_to {
            status.push(status_text!(
                "the background timer does not run; `herdr-scrum watch install` starts it"
            ));
        }
        self.view.info(status);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::Status;
    use crate::store::{Store, dispatched_to_mini, rate_hard};
    use crate::tui::app::test_support::*;
    use crate::tui::app::view::Modal;
    use crate::tui::ui;

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(code, KeyModifiers::NONE);
    }

    fn ctrl_o(app: &mut App) {
        app.handle_key(KeyCode::Char('o'), KeyModifiers::CONTROL);
    }

    /// The board of the Main Machine `mac`. Its first item is at `mini`, and the second one, which
    /// is selected, has no machine.
    fn board() -> App {
        let mut app = test_app();
        let board = app.board.clone();
        dispatched_to_mini(&mut app.store, &board);
        let other = app
            .store
            .create_item(board.id, &sample_new_item("work"), None);
        let other = other.expect("item").key;
        load_all_items(&mut app);
        app.select_item(&other);
        app
    }

    /// The board in Chinese. Each character of that is followed by a blank cell.
    fn in_chinese(app: &App) -> String {
        ui::in_chinese(|| shown(app)).replace(' ', "")
    }

    /// Whether `mini` is away, and if so, whether it finishes what it has.
    fn away(store: &Store) -> Option<bool> {
        let link = store.hub().expect("read").expect("a connection");
        link.away("mini").map(|away| away.keep)
    }

    fn first(app: &App) -> (Status, Option<String>) {
        let item = app.store.get_item(app.board.id, "S-1").unwrap().unwrap();
        (item.status, item.machine)
    }

    #[test]
    fn the_list_sends_the_selected_machine_away_and_calls_it_back() {
        let mut app = board();
        press(&mut app, KeyCode::Char('M'));
        for character in "min".chars() {
            press(&mut app, KeyCode::Char(character));
        }
        ctrl_o(&mut app);
        assert_eq!(app.view.active_modal(), Some(Modal::Away));
        let shown = in_chinese(&app);
        for part in ["让mini离开？", "-S-1·进行中", "mini不再得到新的工作项"] {
            assert!(shown.contains(part), "no {part}: {shown}");
        }
        // Nothing has happened yet, and the filter is as it was.
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.view.active_modal(), Some(Modal::Machines));
        assert_eq!(
            app.view.machine_picker.as_ref().expect("the list").input,
            "min"
        );
        assert_eq!(
            (away(&app.store), first(&app).0),
            (None, Status::InProgress)
        );

        ctrl_o(&mut app);
        // Not the key of a habit.
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.view.active_modal(), Some(Modal::Away));
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(app.view.active_modal(), None);
        let status = app.view.status.to_string();
        assert!(
            status.starts_with("mini is away; on their way to another machine: S-1"),
            "{status}"
        );
        assert_eq!(away(&app.store), Some(false));
        assert_eq!(first(&app), (Status::Ready, None));

        app.reload();
        app.select_item("S-2");
        press(&mut app, KeyCode::Char('M'));
        let shown = in_chinese(&app);
        assert!(shown.contains("起离开"), "{shown}");
        // It cannot be chosen.
        for character in "mini".chars() {
            press(&mut app, KeyCode::Char(character));
        }
        press(&mut app, KeyCode::Enter);
        let status = app.view.status.to_string();
        assert!(status.contains("mini has been away for "), "{status}");

        press(&mut app, KeyCode::Char('M'));
        press(&mut app, KeyCode::Char('i'));
        press(&mut app, KeyCode::Char('n'));
        ui::in_chinese(|| ctrl_o(&mut app));
        assert_eq!(app.view.active_modal(), None);
        assert_eq!(app.view.status, "mini 回来了，会再得到工作项");
        assert_eq!(away(&app.store), None);
    }

    #[test]
    fn the_question_about_an_item_at_a_machine_leads_there_as_well() {
        let mut app = board();
        app.select_item("S-1");
        press(&mut app, KeyCode::Char('M'));
        assert_eq!(app.view.active_modal(), Some(Modal::TakeBack));
        ctrl_o(&mut app);
        assert_eq!(app.view.active_modal(), Some(Modal::Away));
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.view.active_modal(), Some(Modal::TakeBack));

        ctrl_o(&mut app);
        press(&mut app, KeyCode::Char('k'));
        assert_eq!(app.view.active_modal(), None);
        let status = "mini gets no new items; it finishes what it has";
        assert!(
            app.view.status.to_string().starts_with(status),
            "{}",
            app.view.status
        );
        assert_eq!(away(&app.store), Some(true));
        assert_eq!(first(&app), (Status::InProgress, Some("mini".to_string())));

        // It is back, from there too.
        app.reload();
        press(&mut app, KeyCode::Char('M'));
        ctrl_o(&mut app);
        assert_eq!(app.view.active_modal(), None);
        assert_eq!(away(&app.store), None);
    }

    #[test]
    fn the_question_says_what_stays_because_nobody_else_takes_it() {
        let mut app = board();
        rate_hard(&app.store, "S-1");
        let config = "[machines.mac]\nmax_difficulty = \"medium\"\n";
        app.config = toml::from_str(config).expect("config");
        press(&mut app, KeyCode::Char('M'));
        press(&mut app, KeyCode::Char('i'));
        press(&mut app, KeyCode::Char('n'));
        ctrl_o(&mut app);
        let shown = in_chinese(&app);
        for part in [
            "这些留在mini上做完，因为没有别的机器接受这么难的：",
            "-S-1·进行中",
        ] {
            assert!(shown.contains(part), "no {part}: {shown}");
        }
        press(&mut app, KeyCode::Char('y'));
        let status = app.view.status.to_string();
        let expected = "mini gets no new items; it finishes what it has";
        assert!(status.starts_with(expected), "{status}");
        assert_eq!(away(&app.store), Some(false));
        assert_eq!(first(&app), (Status::InProgress, Some("mini".to_string())));
    }

    #[test]
    fn this_computer_cannot_be_sent_away() {
        let mut app = board();
        press(&mut app, KeyCode::Char('M'));
        for character in "mac".chars() {
            press(&mut app, KeyCode::Char(character));
        }
        ctrl_o(&mut app);
        assert_eq!(app.view.active_modal(), None);
        let status = app.view.status.to_string();
        assert!(status.starts_with("mac: mac is this computer"), "{status}");
    }

    /// The next key is meant for the question, so it stays and says how it is now.
    #[test]
    fn the_question_follows_what_happens_meanwhile() {
        let mut app = board();
        press(&mut app, KeyCode::Char('M'));
        press(&mut app, KeyCode::Char('i'));
        press(&mut app, KeyCode::Char('n'));
        ctrl_o(&mut app);
        let taken = app.store.take_back(app.board.id, &["S-1".to_string()]);
        taken.expect("in a terminal");
        app.reload();
        assert_eq!(app.view.active_modal(), Some(Modal::Away));
        assert!(
            app.view
                .away
                .as_ref()
                .expect("open")
                .plan
                .unfinished
                .is_empty()
        );
        // Nothing is there to be kept.
        press(&mut app, KeyCode::Char('k'));
        assert_eq!(app.view.active_modal(), Some(Modal::Away));
        press(&mut app, KeyCode::Char('y'));
        let status = app.view.status.to_string();
        assert!(
            status.starts_with("mini is away and gets no items"),
            "{status}"
        );
    }
}
