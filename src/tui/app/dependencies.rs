//! Choosing what an item depends on.

use crossterm::event::{KeyCode, KeyModifiers};

use super::App;
use super::forms::DependencyPicker;
use crate::domain::{ChangeAction, Status};
use crate::store::{ItemFilter, SprintFilter, StoreError};
use crate::tui::ui::status_text;

impl App {
    /// List the other items of the board, whatever part of it is on screen.
    pub(super) fn open_dependencies(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some(item) = self.view.selected_item().cloned() else {
            self.view.error(status_text!("no item selected"));
            return;
        };
        let filter = ItemFilter {
            status: None,
            sprint: SprintFilter::All,
            include_archived: true,
        };
        let loaded = self
            .store
            .dependencies_for_board(self.board.id)
            .and_then(|dependencies| {
                let items = self.store.list_items(self.board.id, filter)?;
                Ok((dependencies, items))
            });
        let mut items = match loaded {
            Ok((dependencies, items)) => {
                self.view.dependencies = dependencies;
                items
            }
            Err(error) => {
                self.view.error(status_text!("dependencies: {}", error));
                return;
            }
        };
        // An archived item no longer blocks anything, but it can be taken out.
        items.retain(|other| {
            other.id != item.id
                && (other.archived_at.is_none() || self.view.depends_on(item.id, other.id))
        });
        if items.is_empty() {
            self.view
                .error(status_text!("the board has no other item to depend on"));
            return;
        }
        items.sort_by_key(|other| {
            let is_finished = matches!(other.status, Status::Done | Status::Cancelled);
            (!self.view.depends_on(item.id, other.id), is_finished)
        });
        self.view.dependency_picker = Some(DependencyPicker::new(&item, items));
    }

    pub(super) fn key_dependencies(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        let Some(picker) = &mut self.view.dependency_picker else {
            return;
        };
        match code {
            // Every choice is saved already.
            KeyCode::Esc | KeyCode::Enter => {
                self.view.dependency_picker = None;
                self.view.info(status_text!("dependencies closed"));
            }
            KeyCode::Up => picker.select(-1),
            KeyCode::Down => picker.select(1),
            KeyCode::Char(' ') => self.toggle_dependency(),
            KeyCode::Char('u') if modifiers.contains(KeyModifiers::CONTROL) => {
                picker.filter.clear();
                picker.filter_changed();
            }
            KeyCode::Backspace => {
                picker.filter.pop();
                picker.filter_changed();
            }
            KeyCode::Char(character) => {
                picker.filter.push(character);
                picker.filter_changed();
            }
            _ => {}
        }
    }

    /// Add or remove the dependency on the selected item, as `item depend` and
    /// `item undepend` do.
    fn toggle_dependency(&mut self) {
        let Some(picker) = &self.view.dependency_picker else {
            return;
        };
        let Some(blocker) = picker.shown().get(picker.selected).copied() else {
            return;
        };
        let (item, item_id) = (picker.item_key.clone(), picker.item_id);
        let (blocker, blocker_id) = (blocker.key.clone(), blocker.id);
        let board = self.board.id;

        let depends = self.view.depends_on(item_id, blocker_id);
        if self.is_joined() {
            let asked = self.ask_for_change(&item, |seen| {
                let (on, seen) = (blocker, seen.status);
                match depends {
                    true => ChangeAction::RemoveDependency { on, seen },
                    false => ChangeAction::AddDependency { on, seen },
                }
            });
            let sent = self.view.pending.get(&item).and_then(|it| it.sent.as_ref());
            let message = match asked {
                Ok(()) => sent.map(|sent| (sent.what.clone(), false)),
                Err(why) => Some((why, true)),
            };
            if let Some(picker) = &mut self.view.dependency_picker {
                picker.message = message;
            }
            return;
        }
        let changed = if depends {
            self.store.remove_dependency(board, &item, &blocker)
        } else {
            self.store.add_dependency(board, &item, &blocker)
        };
        let message = match changed {
            Ok(()) if depends => (
                status_text!("{} no longer depends on {}", item, blocker),
                false,
            ),
            Ok(()) => (status_text!("{} now depends on {}", item, blocker), false),
            Err(StoreError::DependencyCycle(..)) => (
                status_text!(
                    "not added: {} already depends on {}, directly or through other items, \
                     so each would wait for the other",
                    blocker,
                    item
                ),
                true,
            ),
            Err(error) => (status_text!("dependencies: {}", error), true),
        };
        // The next key may come before the reload.
        if let Ok(dependencies) = self.store.dependencies_for_board(board) {
            self.view.dependencies = dependencies;
        }
        if let Some(picker) = &mut self.view.dependency_picker {
            picker.message = Some(message);
        }
        self.reload_requested = true;
    }
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;

    use crate::store::ItemDependency;
    use crate::tui::app::test_support::*;
    use crate::tui::app::view::SprintView;
    use crate::tui::ui;

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(code, KeyModifiers::NONE);
    }

    fn write(app: &mut App, text: &str) {
        for character in text.chars() {
            press(app, KeyCode::Char(character));
        }
    }

    /// Items with these titles and S-1 selected.
    fn board(titles: &[&str]) -> App {
        let mut app = test_app();
        for title in titles {
            app.store
                .create_item(app.board.id, &sample_new_item(title), None)
                .expect("item");
        }
        load_all_items(&mut app);
        app.select_item("S-1");
        app
    }

    fn picker(app: &App) -> &DependencyPicker {
        app.view.dependency_picker.as_ref().expect("the list")
    }

    fn shown(app: &App) -> Vec<&str> {
        let items = picker(app).shown().into_iter();
        items.map(|item| item.key.as_str()).collect()
    }

    fn message(app: &App) -> (&str, bool) {
        let (text, is_refusal) = picker(app).message.as_ref().expect("a message");
        (text, *is_refusal)
    }

    /// `(blocked, blocker)` for all dependencies of the board.
    fn dependencies(app: &App) -> Vec<(String, String)> {
        let all = app.store.list_dependencies(app.board.id).unwrap();
        let pair = |it: ItemDependency| (it.blocked_key, it.blocker_key);
        all.into_iter().map(pair).collect()
    }

    fn pair(blocked: &str, blocker: &str) -> (String, String) {
        (blocked.to_string(), blocker.to_string())
    }

    #[test]
    fn space_adds_and_removes_a_dependency_as_the_cli_does() {
        let mut app = board(&["work", "first", "second"]);
        press(&mut app, KeyCode::Char('a'));
        assert_eq!(shown(&app), ["S-2", "S-3"]);

        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(dependencies(&app), [pair("S-1", "S-3")]);
        assert_eq!(message(&app), ("S-1 now depends on S-3", false));
        assert!(app.reload_requested);
        // The list stays as it is and shows the choice right away.
        assert_eq!(shown(&app), ["S-2", "S-3"]);
        let (item, blocker) = (picker(&app).item_id, picker(&app).items[1].id);
        assert!(app.view.depends_on(item, blocker));

        app.reload();
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(dependencies(&app), []);
        assert_eq!(message(&app), ("S-1 no longer depends on S-3", false));

        let kinds = |app: &App| -> Vec<(String, Option<String>)> {
            let events = app.store.events_for_item(item).unwrap().into_iter();
            let events = events.filter(|event| event.kind.starts_with("dependency"));
            events.map(|event| (event.kind, event.note)).collect()
        };
        let in_the_tui = kinds(&app);
        app.store
            .add_dependency(app.board.id, "S-1", "S-3")
            .unwrap();
        app.store
            .remove_dependency(app.board.id, "S-1", "S-3")
            .unwrap();
        assert_eq!(kinds(&app), [in_the_tui.clone(), in_the_tui].concat());
    }

    #[test]
    fn a_cycle_is_refused_with_the_reason() {
        let mut app = board(&["work", "next", "last"]);
        for (blocked, blocker) in [("S-2", "S-1"), ("S-3", "S-2")] {
            app.store
                .add_dependency(app.board.id, blocked, blocker)
                .unwrap();
        }
        let before = dependencies(&app);
        press(&mut app, KeyCode::Char('a'));
        for (row, key) in ["S-2", "S-3"].into_iter().enumerate() {
            assert_eq!(picker(&app).selected, row);
            press(&mut app, KeyCode::Char(' '));
            let refused = format!(
                "not added: {key} already depends on S-1, directly or through other items, so \
                 each would wait for the other"
            );
            assert_eq!(message(&app), (refused.as_str(), true));
            ui::in_chinese(|| press(&mut app, KeyCode::Char(' ')));
            let refused = format!("没有添加：{key} 已经直接或间接依赖 S-1，再加上就会互相等待");
            assert_eq!(message(&app), (refused.as_str(), true));
            press(&mut app, KeyCode::Down);
        }
        assert_eq!(dependencies(&app), before);
    }

    #[test]
    fn typing_finds_items_by_key_and_title_in_any_language() {
        let mut app = board(&["work", "重试上传", "Log uploads", "重写日志"]);
        press(&mut app, KeyCode::Char('a'));
        for (text, found) in [
            ("重", vec!["S-2", "S-4"]),
            ("重试", vec!["S-2"]),
            ("日志", vec!["S-4"]),
            ("LOG", vec!["S-3"]),
            ("s-4", vec!["S-4"]),
            ("j", vec![]),
        ] {
            write(&mut app, text);
            assert_eq!(shown(&app), found, "{text}");
            app.handle_key(KeyCode::Char('u'), KeyModifiers::CONTROL);
            assert_eq!(shown(&app).len(), 3);
        }

        // Without a match there is nothing to choose.
        write(&mut app, "x");
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(dependencies(&app), []);
        press(&mut app, KeyCode::Backspace);

        // The row belongs to what is shown.
        press(&mut app, KeyCode::Up);
        write(&mut app, "日志");
        assert_eq!(picker(&app).selected, 0);
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(dependencies(&app), [pair("S-1", "S-4")]);
        app.handle_paste("\n");
        assert_eq!(picker(&app).filter, "日志 ");
        assert_eq!(shown(&app), ["S-4"], "a pasted line break does not count");

        // The filter is nothing to lose, and the board keeps its own.
        press(&mut app, KeyCode::Esc);
        assert!(app.view.dependency_picker.is_none());
        assert_eq!(app.view.filter, "");
        assert_eq!(app.view.status, "dependencies closed");
    }

    type Enter = fn(&mut App, &str);

    /// The ways to enter a filter, which have to come to the same.
    const WAYS: [(&str, Enter); 3] = [
        ("typed", write),
        ("pasted", App::handle_paste),
        ("corrected", |app, text| {
            write(app, text);
            press(app, KeyCode::Char('0'));
            press(app, KeyCode::Backspace);
        }),
    ];

    fn finish(app: &mut App, key: &str) {
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            app.store.move_item(app.board.id, key, status).unwrap();
        }
    }

    /// The key of the item that `Space` changes.
    fn chosen(app: &App) -> Option<&str> {
        shown(app).get(picker(app).selected).copied()
    }

    /// Enter `S-3` in the list of S-20, on a board with S-1 to S-31 that `prepare`
    /// changes, and press `Space`. `listed` is what the list shows then, and `after` what
    /// S-20 depends on.
    fn assert_s_3_is_changed(prepare: fn(&mut App), listed: &[&str], after: &[&str]) {
        for text in ["S-3", "s-3"] {
            for (way, enter) in WAYS {
                let mut app = board(&["work"; 31]);
                prepare(&mut app);
                app.select_item("S-20");
                press(&mut app, KeyCode::Char('a'));
                // Where the cursor was does not count.
                press(&mut app, KeyCode::Down);
                enter(&mut app, text);
                assert_eq!(shown(&app), listed, "{text} {way}");
                assert_eq!(chosen(&app), Some("S-3"), "{text} {way}");

                press(&mut app, KeyCode::Char(' '));
                let mut blockers: Vec<String> = Vec::new();
                for (blocked, blocker) in dependencies(&app) {
                    assert_eq!(blocked, "S-20", "{text} {way}");
                    blockers.push(blocker);
                }
                blockers.sort();
                assert_eq!(blockers, after, "{text} {way}");
            }
        }
    }

    #[test]
    fn a_key_chooses_its_item_and_not_a_dependency_above_it() {
        let depend_on_30 = |app: &mut App| {
            let board = app.board.id;
            app.store.add_dependency(board, "S-20", "S-30").unwrap();
        };
        assert_s_3_is_changed(depend_on_30, &["S-30", "S-3", "S-31"], &["S-3", "S-30"]);
    }

    #[test]
    fn a_key_chooses_its_item_even_if_that_is_done() {
        let finish_3 = |app: &mut App| finish(app, "S-3");
        assert_s_3_is_changed(finish_3, &["S-30", "S-31", "S-3"], &["S-3"]);
    }

    #[test]
    fn a_key_removes_the_dependency_on_its_item() {
        let depend_on_both = |app: &mut App| {
            for blocker in ["S-3", "S-30"] {
                let board = app.board.id;
                app.store.add_dependency(board, "S-20", blocker).unwrap();
            }
            finish(app, "S-3");
        };
        assert_s_3_is_changed(depend_on_both, &["S-30", "S-3", "S-31"], &["S-30"]);
    }

    #[test]
    fn the_cursor_goes_to_a_key_only_while_it_is_the_filter() {
        let mut app = board(&["work"; 31]);
        finish(&mut app, "S-3");
        app.select_item("S-20");
        press(&mut app, KeyCode::Char('a'));

        // `Space` is a choice, so blanks only come from pasted text.
        app.handle_paste(" s-3\n");
        assert_eq!(picker(&app).filter, " s-3 ");
        assert_eq!(chosen(&app), Some("S-3"));

        // With one character more or less it is the first row, unless that is a key too.
        press(&mut app, KeyCode::Backspace);
        assert_eq!(chosen(&app), Some("S-3"));
        press(&mut app, KeyCode::Char('1'));
        assert_eq!(chosen(&app), Some("S-31"));
        press(&mut app, KeyCode::Backspace);
        assert_eq!(chosen(&app), Some("S-3"));
        press(&mut app, KeyCode::Backspace);
        assert_eq!((picker(&app).selected, chosen(&app)), (0, Some("S-1")));
        press(&mut app, KeyCode::Char('3'));
        assert_eq!(chosen(&app), Some("S-3"));
        app.handle_key(KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert_eq!((picker(&app).selected, chosen(&app)), (0, Some("S-1")));
    }

    #[test]
    fn a_key_that_is_not_in_the_list_leaves_the_cursor_in_the_first_row() {
        // S-1 is the item itself, and S-9 is archived.
        let mut titles = vec!["work", "after S-9", "before S-9"];
        titles.resize(12, "work");
        for (way, enter) in WAYS {
            let mut app = board(&titles);
            app.store.archive_item(app.board.id, "S-9").unwrap();
            press(&mut app, KeyCode::Char('a'));
            for (text, listed) in [
                ("S-1", ["S-10", "S-11", "S-12"].as_slice()),
                ("S-9", ["S-2", "S-3"].as_slice()),
            ] {
                enter(&mut app, text);
                assert_eq!(shown(&app), listed, "{text} {way}");
                assert_eq!(picker(&app).selected, 0, "{text} {way}");
                app.handle_key(KeyCode::Char('u'), KeyModifiers::CONTROL);
            }
        }
    }

    #[test]
    fn the_item_whose_key_is_the_filter_is_on_the_screen() {
        for (way, enter) in WAYS {
            // All others match as well and come first.
            let mut app = board(&["see S-3"; 60]);
            finish(&mut app, "S-3");
            let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
            let mut screen = |app: &App| -> String {
                terminal.draw(|frame| ui::draw(frame, &app.view)).unwrap();
                terminal.backend().to_string()
            };
            press(&mut app, KeyCode::Char('a'));
            let before = screen(&app);
            assert!(before.contains("▸ [ ] S-2 "), "{way}:\n{before}");
            assert!(!before.contains("] S-3 "), "{way}:\n{before}");

            enter(&mut app, "S-3");
            assert_eq!(picker(&app).selected, 58, "{way}");
            let found = screen(&app);
            assert!(found.contains("▸ [ ] S-3 "), "{way}:\n{found}");

            app.handle_key(KeyCode::Char('u'), KeyModifiers::CONTROL);
            let cleared = screen(&app);
            assert!(cleared.contains("▸ [ ] S-2 "), "{way}:\n{cleared}");
        }
    }

    #[test]
    fn the_list_has_the_whole_board_with_the_dependencies_on_top() {
        let mut app = board(&["work", "done", "open", "chosen", "old", "old but chosen"]);
        let board = app.board.id;
        let sprint = app.store.start_sprint(board, "s1", 7, None).unwrap();
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            app.store.move_item(board, "S-2", status).unwrap();
        }
        for blocker in ["S-4", "S-6"] {
            app.store.add_dependency(board, "S-1", blocker).unwrap();
        }
        for key in ["S-5", "S-6"] {
            app.store.archive_item(board, key).unwrap();
        }
        // Only S-1 is on screen.
        app.store
            .set_item_sprint(board, "S-1", Some(sprint.id))
            .unwrap();
        app.view.sprint_view = SprintView::Sprint(sprint.id);
        app.reload();
        assert_eq!(app.view.items.len(), 1);

        press(&mut app, KeyCode::Char('a'));
        assert_eq!(shown(&app), ["S-4", "S-6", "S-3", "S-2"]);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(dependencies(&app), [pair("S-1", "S-4")]);
    }

    #[test]
    fn there_is_no_list_where_nothing_can_be_chosen() {
        let mut app = board(&["work"]);
        press(&mut app, KeyCode::Char('a'));
        assert!(app.view.dependency_picker.is_none());
        assert_eq!(app.view.status, "the board has no other item to depend on");

        // Neither in a sprint that is over, nor for an archived item.
        let board = app.board.id;
        let sprint = app.store.start_sprint(board, "s1", 7, None).unwrap();
        for title in ["one", "two"] {
            let new = sample_new_item(title);
            app.store.create_item(board, &new, Some(sprint.id)).unwrap();
        }
        app.store.close_sprint(board).unwrap();
        app.view.sprint_view = SprintView::Sprint(sprint.id);
        app.reload();
        app.view.event_prompt = None;
        press(&mut app, KeyCode::Char('a'));
        assert!(app.view.status.contains("read-only"), "{}", app.view.status);

        app.store.archive_item(board, "S-1").unwrap();
        app.view.sprint_view = SprintView::All;
        app.view.show_archived = true;
        app.reload();
        app.select_item("S-1");
        press(&mut app, KeyCode::Char('a'));
        assert!(app.view.status.contains("archived"), "{}", app.view.status);
        assert!(app.view.dependency_picker.is_none());
    }
}
