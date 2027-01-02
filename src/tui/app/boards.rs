//! The list of all boards, and going from one to another.
//!
//! A board that the human leaves stays as it is, with its filter, its marks, its drafts
//! and the channel of its workers. What they come to therefore reaches the board that it
//! belongs to, and waits there until the human is back.

use std::collections::HashMap;
use std::sync::mpsc;

use anyhow::Context;
use crossterm::event::KeyCode;

use super::changes::Counting;
use super::push::Pushing;
use super::view::{BoardList, BoardView, ListedBoard};
use super::{App, KeyAction};
use crate::store::{Store, StoreError};
use crate::tui::ui::{StatusText, status_text};

impl App {
    /// The numbers of all boards, those with something that waits for the human first.
    pub(super) fn refresh_boards(&mut self) -> Result<(), StoreError> {
        let mut boards = self.local().list_boards()?;
        boards.retain(|board| board.archived_at.is_none());
        let overviews = boards.into_iter().map(|board| self.overview(board));
        let overviews = overviews.collect::<Result<Vec<_>, _>>()?;
        let mut names: HashMap<String, usize> = HashMap::new();
        for overview in &overviews {
            *names.entry(overview.board.name.clone()).or_default() += 1;
        }
        let mut listed = Vec::with_capacity(overviews.len());
        for overview in overviews {
            let board = &overview.board;
            let left = self.left.get(&board.id);
            // A new board may have the id of the one that was open here and is deleted.
            let is_open = board.is_same(self.own_board());
            let pending = if is_open {
                Some(&self.view.pending)
            } else {
                left.map(|app| &app.view.pending)
            };
            // Two repositories can have the same folder name.
            let label = if names[&board.name] > 1 {
                format!("{} ({})", board.name, board.slug)
            } else {
                board.name.clone()
            };
            listed.push(ListedBoard {
                label,
                is_open,
                pending: pending.cloned().unwrap_or_default(),
                has_report: left.is_some_and(|app| !app.waiting_reports.is_empty()),
                overview,
            });
        }
        listed.sort_by_key(|board| board.turns() == 0);
        self.view.boards = listed;
        Ok(())
    }

    /// Show the list, with the board selected that the human most likely wants to go to:
    /// the first other one that waits for them.
    pub(super) fn open_boards(&mut self) {
        if let Err(error) = self.refresh_boards() {
            self.view.error(status_text!("boards: {}", error));
            return;
        }
        let boards = &self.view.boards;
        let waiting = boards
            .iter()
            .find(|board| !board.is_open && board.turns() > 0);
        let selected = waiting.or_else(|| boards.iter().find(|board| board.is_open));
        self.view.board_list = Some(BoardList {
            selected: selected.map_or(0, ListedBoard::id),
        });
    }

    pub(super) fn key_boards(&mut self, code: KeyCode) {
        let quit = self.view.keymap.is_quit(code);
        if code == KeyCode::Esc || quit {
            self.view.board_list = None;
            return;
        }
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.select_board(-1),
            KeyCode::Down | KeyCode::Char('j') => self.select_board(1),
            KeyCode::Enter => {
                let selected = self.view.selected_board().cloned();
                self.view.board_list = None;
                if let Some(board) = selected.filter(|board| !board.is_open)
                    && let Err(error) = self.go_to_board(&board)
                {
                    let why = self.explain(&error);
                    self.view
                        .error(status_text!("switch to {}: {}", board.label, why));
                }
            }
            KeyCode::Char(character)
                if self.view.keymap.action_for(character) == Some(KeyAction::Boards) =>
            {
                self.view.board_list = None;
            }
            _ => {}
        }
    }

    /// Go `step` boards down in the list, around its ends.
    fn select_board(&mut self, step: isize) {
        let boards = &self.view.boards;
        let Some(selected) = self.view.selected_board().map(ListedBoard::id) else {
            return;
        };
        let current = boards.iter().position(|board| board.id() == selected);
        let next = (current.unwrap_or(0) + boards.len()).saturating_add_signed(step);
        let selected = boards[next % boards.len()].id();
        self.view.board_list = Some(BoardList { selected });
    }

    /// Show another board in place of this one. If that fails, this one stays.
    fn go_to_board(&mut self, to: &ListedBoard) -> anyhow::Result<()> {
        let board = self.local().board_by_id(to.id())?;
        let board = board.filter(|board| board.is_same(&to.overview.board));
        let board = board.context("the board no longer exists")?;
        let mut next = match self.left.remove(&board.id) {
            Some(app) => app,
            None => {
                let path = self.local().path().context("the database has no file")?;
                let store = Store::open(path).context("open scrum database")?;
                Self::for_board(store, board.clone(), self.config.clone())
            }
        };
        next.set_own_board(board);
        next.is_left = false;
        next.has_arrived = true;
        let mut left = self.replace_board(next);
        // Nobody comes back to a deleted board, and this one may have its id.
        if !left.view.is_deleted {
            left.is_left = true;
            left.stop_watching();
            self.left.insert(left.own_board().id, left);
        }

        // First, because what the reload may have to say matters more.
        self.view.info(status_text!("switched to {}", to.label));
        self.reload_requested = false;
        self.reload();
        Ok(())
    }

    /// Put `next` in this window, and return what was in it before.
    pub(super) fn replace_board(&mut self, mut next: Self) -> Self {
        // An expanded column belongs to the board that was open, not to the window.
        next.view.expanded = None;
        self.view.expanded = None;
        // Something else was on the screen since.
        next.view.forget_motion();
        // These belong to the window and not to a board.
        next.config = self.config.clone();
        next.config_path = self.config_path.clone();
        next.opened_with = self.opened_with.clone();
        next.running_build = self.running_build.clone();
        next.view.take_window_from(&self.view);
        next.scroll = self.scroll.take();
        next.listed_copies = std::mem::take(&mut self.listed_copies);
        next.left = std::mem::take(&mut self.left);
        std::mem::replace(self, next)
    }

    /// Let go of the boards of this window that somebody has deleted since the last
    /// reload. Returns whether the open one is among them. This comes before anything
    /// that reads or writes for a board: a new one may have its id by now.
    pub fn notice_deleted_boards(&mut self) -> bool {
        self.db_changed() && self.let_go_of_deleted_boards()
    }

    pub(super) fn let_go_of_deleted_boards(&mut self) -> bool {
        // If the database cannot say, the next reload shows what is wrong.
        let mut left = std::mem::take(&mut self.left);
        let is_there = |app: &Self| self.local().has_board(app.own_board()).unwrap_or(true);
        left.retain(|_, app| is_there(app));
        let is_open_there = is_there(self);
        self.left = left;
        if self.view.is_deleted || is_open_there {
            return false;
        }

        self.stop_watching();
        let mut view = BoardView {
            is_deleted: true,
            was_joined: self.is_joined(),
            board_name: std::mem::take(&mut self.view.board_name),
            ..BoardView::default()
        };
        view.take_window_from(&self.view);
        self.view = view;
        // What its workers still come to must not reach the view any more.
        (self.start_tx, self.start_rx) = mpsc::channel();
        (self.planner_tx, self.planner_rx) = mpsc::channel();
        self.counting = Counting::default();
        self.pushing = Pushing::default();
        self.has_lost_board = true;
        true
    }

    /// Whether the board of this window has just turned out to be deleted.
    pub fn take_loss(&mut self) -> bool {
        std::mem::take(&mut self.has_lost_board)
    }

    /// In place of a deleted board: go to another one, or quit.
    pub(super) fn key_deleted(&mut self, code: KeyCode) {
        let action = match code {
            KeyCode::Char(character) => self.view.keymap.action_for(character),
            _ => None,
        };
        let quit = self.view.keymap.is_quit(code);
        if code == KeyCode::Esc || quit {
            self.should_quit = true;
        } else if code == KeyCode::Enter || action == Some(KeyAction::Boards) {
            self.open_boards();
            if self.view.boards.is_empty() {
                self.view.board_list = None;
            }
        }
    }

    /// Whether the human has just come to this board from another one.
    pub fn take_arrival(&mut self) -> bool {
        std::mem::take(&mut self.has_arrived)
    }

    /// Say something else once the status line is on the screen.
    pub fn report_later(&mut self, text: StatusText, failed: bool) {
        self.waiting_reports.push((text, failed));
    }

    /// Have the boards that the human has left take in what their workers came to.
    /// Returns whether there was anything.
    pub fn poll_left_boards(&mut self) -> bool {
        let mut any = false;
        for app in self.left.values_mut() {
            any |= app.poll_start_results();
            any |= app.poll_planner_results();
            any |= app.poll_push();
        }
        if any {
            // Best effort: the next reload says what is wrong.
            let _ = self.refresh_boards();
        }
        any
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::{Duration, Instant};

    use crossterm::event::KeyModifiers;

    use super::*;
    use crate::config::{Config, unsaved_dir};
    use crate::domain::{Board, Status};
    use crate::service::retro::RetroDraft;
    use crate::service::{load_form_draft, remove_form_draft};
    use crate::tui::app::drafts::retro_key;
    use crate::tui::app::test_support::*;
    use crate::tui::app::{
        BoardColumn, Modal, PlannerResult, PlannerTurn, SpawnKind, StartResult, Target,
        WorkerUpdate,
    };

    /// The database in `dir`, with a board for each name. Those after the first have a
    /// slug that says where they are.
    fn store_with(dir: &Path, names: &[&str]) -> (Store, Vec<Board>) {
        let mut store = Store::open(&dir.join("scrum.db")).expect("database");
        let boards = (1..).zip(names).map(|(place, name)| {
            let slug = match place {
                1 => name.to_string(),
                _ => format!("{name}-{place}"),
            };
            store.get_or_create_board(&slug, name, None).expect("board")
        });
        let boards = boards.collect();
        (store, boards)
    }

    fn open(store: Store, board: &Board) -> App {
        let mut app = App::for_board(store, board.clone(), Config::default());
        app.reload();
        app
    }

    /// One board for each name, of which the first one is open.
    fn app_with(dir: &Path, names: &[&str]) -> App {
        let (store, boards) = store_with(dir, names);
        open(store, &boards[0])
    }

    /// Create an item with 3 points in the active sprint, if there is one.
    fn add_item(store: &mut Store, board: i64, title: &str, status: Status) -> String {
        let sprint = store.current_sprint(board).expect("sprint");
        let new = sample_new_item(title);
        let item = store.create_item(board, &new, sprint.map(|sprint| sprint.id));
        let key = item.expect("item").key;
        let path = match status {
            Status::Backlog => &[][..],
            Status::Ready => &[Status::Ready],
            Status::Blocked => &[Status::Ready, Status::InProgress, Status::Blocked],
            Status::InProgress => &[Status::Ready, Status::InProgress],
            Status::Review => &[Status::Ready, Status::InProgress, Status::Review],
            _ => &[
                Status::Ready,
                Status::InProgress,
                Status::Review,
                Status::Done,
            ],
        };
        for status in path {
            store.move_item(board, &key, *status).expect("move");
        }
        key
    }

    /// Create an item whose agent has a question for the human.
    fn add_question(store: &mut Store, board: i64) -> String {
        let key = add_item(store, board, "ask", Status::Ready);
        store
            .start_item_link(board, &key, "w1", "w1:p1", None, "dev")
            .expect("start");
        store
            .block_item(board, &key, Some("which one?"), Some("w1:p1"))
            .expect("block");
        key
    }

    fn press(app: &mut App, keys: &str) {
        for key in keys.chars() {
            let code = match key {
                '\n' => KeyCode::Enter,
                '\x1b' => KeyCode::Esc,
                key => KeyCode::Char(key),
            };
            app.handle_key(code, KeyModifiers::NONE);
        }
    }

    /// Go to a board as the human does, wherever it is in the list.
    fn go_to(app: &mut App, label: &str) {
        press(app, "o");
        let boards = app.view.boards.iter();
        for _ in 0..boards.len() {
            if app.view.selected_board().expect("a board").label == label {
                break;
            }
            press(app, "j");
        }
        assert_eq!(app.view.selected_board().expect("a board").label, label);
        press(app, "\n");
        assert_eq!(app.view.active_modal(), None);
    }

    fn labels(app: &App) -> Vec<&str> {
        let boards = app.view.boards.iter();
        boards.map(|board| board.label.as_str()).collect()
    }

    /// The end of what `submit_start` begins on the open board, without a worker.
    fn begin_start(app: &mut App, key: &str) -> impl FnOnce(Result<(), &str>) + use<> {
        app.starting.insert(key.to_string(), SpawnKind::Start);
        app.view
            .pending
            .insert(key.to_string(), SpawnKind::Start.into());
        let (tx, key) = (app.start_tx.clone(), key.to_string());
        move |result| {
            let result = StartResult {
                outcome: match result {
                    Ok(()) => Ok(Some(outcome(&key))),
                    Err(error) => Err(error.to_string()),
                },
                key,
                kind: SpawnKind::Start,
                warnings: Vec::new(),
            };
            tx.send(WorkerUpdate::Finished(Box::new(result)))
                .expect("the board that began it still listens");
        }
    }

    /// One turn of the loop that the board runs in.
    fn tick(app: &mut App) -> bool {
        let mut changed = app.notice_deleted_boards();
        changed |= app.poll_start_results();
        changed |= app.poll_planner_results();
        changed |= app.poll_left_boards();
        changed | app.reload_if_changed()
    }

    /// What has moved on a board while another one was open has moved when the human is back.
    #[test]
    fn no_card_glides_when_the_human_comes_back_to_a_board() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = app_with(dir.path(), &["one", "two"]);
        let board = app.board.id;
        let key = add_item(&mut app.store, board, "work", Status::Ready);
        app.reload();
        let glides = |app: &App| shown(app).contains('┏');
        assert!(!glides(&app));
        go_to(&mut app, "two");
        assert!(!glides(&app));
        let mut other = Store::open(&dir.path().join("scrum.db")).expect("store");
        other.move_item(board, &key, Status::InProgress).unwrap();
        go_to(&mut app, "one");
        assert!(!glides(&app));

        other.move_item(board, &key, Status::Review).unwrap();
        assert!(tick(&mut app));
        assert!(glides(&app));
    }

    /// The planner takes minutes, and nobody has to wait for it on the board that it drafts for. On
    /// the other one, an editor may have the terminal.
    #[test]
    fn a_draft_for_a_board_that_was_left_survives_a_crash() {
        draft_for_a_board_that_was_left("s412-left", |app| {
            assert!(tick(app));
            app.keep_texts();
        });
        draft_for_a_board_that_was_left("s413-left", App::keep_drafts_beside_editor);
    }

    fn draft_for_a_board_that_was_left(name: &str, keep: impl Fn(&mut App)) {
        let dir = tempfile::tempdir().expect("tempdir");
        // A name of its own, because all tests share the directory for what is not submitted.
        let name = format!("{name}-{}", std::process::id());
        let mut app = app_with(dir.path(), &[&name, "two"]);
        let board = app.board.clone();
        let sprint = app.store.start_sprint(board.id, "s1", 7, None);
        let sprint_id = sprint.expect("sprint").id;
        press(&mut app, "T");
        app.view.retro.as_mut().expect("open").work.drafting = true;
        press(&mut app, "q");
        let drafted = app.retro_tx.clone();
        let key = retro_key(sprint_id);
        let kept = || load_form_draft(&unsaved_dir(), &board, &key);
        assert_eq!(kept(), None);
        go_to(&mut app, "two");

        let draft = RetroDraft {
            went_well: vec!["S-1 shipped".to_string()],
            ..RetroDraft::default()
        };
        let sent = drafted.send((sprint_id, Ok(draft)));
        sent.expect("the board still listens");
        keep(&mut app);
        assert!(kept().expect("the draft").to_string().contains("shipped"));

        // The human hears of it, and it is there once.
        tick(&mut app);
        let listed = app.view.boards.iter().find(|board| board.label == name);
        assert!(listed.expect("the board").has_report);
        go_to(&mut app, &name);
        press(&mut app, "T");
        let notes = &app.view.retro.as_ref().expect("open").work.notes;
        assert_eq!(notes.went_well, "- S-1 shipped");
        remove_form_draft(&unsaved_dir(), &board, &key).expect("tidy up");
    }

    #[test]
    fn the_list_has_the_numbers_that_each_board_shows_once_it_is_open() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut store, boards) = store_with(dir.path(), &["quiet", "busy", "waits", "old"]);
        let [quiet, busy, waits, old] = [0, 1, 2, 3].map(|index: usize| boards[index].id);
        for (board, statuses) in [
            (quiet, &[Status::Ready][..]),
            (
                busy,
                &[Status::Done, Status::InProgress, Status::InProgress],
            ),
            (
                waits,
                &[
                    Status::Done,
                    Status::Done,
                    Status::Blocked,
                    Status::InProgress,
                    Status::Review,
                ],
            ),
        ] {
            if board != quiet {
                store.start_sprint(board, "s1", 5, None).expect("sprint");
            }
            for status in statuses {
                add_item(&mut store, board, "work", *status);
            }
        }
        // It is not in the sprint, but on the board all the same.
        let loose = store.create_item(busy, &sample_new_item("loose"), None);
        let loose = loose.expect("item").key;
        for status in [Status::Ready, Status::InProgress] {
            store.move_item(busy, &loose, status).expect("move");
        }
        add_question(&mut store, waits);
        store.archive_board(old).expect("archive");

        let app = open(store, &boards[0]);

        assert_eq!(labels(&app), ["waits", "quiet", "busy"]);
        for listed in &app.view.boards {
            let store = Store::open(&dir.path().join("scrum.db")).expect("database");
            let shown = open(store, &listed.overview.board).view;
            let count = |status| {
                let columns = shown.columns();
                let column = columns
                    .iter()
                    .position(|it| *it == BoardColumn::Status(status));
                shown.items_in_column(column.expect("a column")).len() as u32
            };
            let overview = &listed.overview;
            let label = &listed.label;
            assert_eq!(overview.in_progress, count(Status::InProgress), "{label}");
            assert_eq!(overview.blocked, count(Status::Blocked), "{label}");
            assert_eq!(listed.turns(), shown.turns().count(), "{label}");
            let sprint = overview.sprint.as_ref();
            assert_eq!(sprint.map(|(_, progress)| *progress), shown.progress);
            let name = sprint.map(|(sprint, _)| (sprint.id, &sprint.ends_on));
            let open = shown.sprint.as_ref().map(|it| (it.id, &it.ends_on));
            assert_eq!(name, open, "{label}");
        }
        let turns = app.view.boards.iter().map(ListedBoard::turns);
        assert!(turns.clone().next() > Some(0), "something waits there");
        assert_eq!(turns.sum::<usize>(), app.view.turns_elsewhere());
        assert_eq!(app.view.boards[2].overview.in_progress, 3);
    }

    #[test]
    fn two_clicks_on_a_board_go_there_as_enter_does() {
        let state = |app: &mut App| {
            let marks = app.view.boards.iter().map(|board| board.is_open);
            let marks: Vec<bool> = marks.collect();
            let modals = app.view.open_modals();
            let (name, status) = (app.board.name.clone(), app.view.status.clone());
            (name, modals, marks, status, app.take_arrival())
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let boards = ["api", "web", "app"];
        let mut mouse = app_with(dir.path(), &boards);
        let store = Store::open(&dir.path().join("scrum.db")).expect("database");
        let mut keys = open(store, &mouse.board.clone());
        mouse.view.mouse = true;
        let mut now = Instant::now();
        for (row, name) in [(1, "web"), (2, "app"), (0, "api")] {
            press(&mut mouse, "o");
            go_to(&mut keys, name);
            let rows = cells_of(&mouse, Target::Entry(row), 80);
            assert_eq!(rows.len(), 2);

            now += Duration::from_secs(1);
            click_on(&mut mouse, SCREEN, rows[0], now);
            assert_eq!(mouse.view.selected_board().expect("a board").label, name);
            assert_ne!(mouse.board.name, name);
            now += Duration::from_millis(200);
            assert!(click_on(&mut mouse, SCREEN, rows[1], now));
            assert_eq!(state(&mut mouse), state(&mut keys));
            assert_eq!(mouse.board.name, name);
            assert!(mouse.view.mouse, "the help still has it");

            // One more has nothing to do with those on the other board.
            now += Duration::from_millis(100);
            click_on(&mut mouse, SCREEN, rows[0], now);
            assert_eq!(mouse.view.active_modal(), None);
        }
    }

    #[test]
    fn the_list_opens_where_something_waits_and_esc_stays() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = app_with(dir.path(), &["api", "web", "app"]);
        press(&mut app, "o");
        assert_eq!(app.view.active_modal(), Some(Modal::Boards));
        assert_eq!(app.view.selected_board().expect("a board").label, "api");
        // Around both ends.
        for (key, label) in [("k", "app"), ("j", "api"), ("j", "web")] {
            press(&mut app, key);
            assert_eq!(app.view.selected_board().expect("a board").label, label);
        }
        for close in ["\x1b", "q", "o"] {
            assert_eq!(app.view.active_modal(), Some(Modal::Boards));
            press(&mut app, close);
            assert_eq!(app.view.active_modal(), None, "{close:?}");
            assert_eq!(app.board.name, "api");
            assert!(!app.should_quit && !app.take_arrival());
            press(&mut app, "o");
        }
        press(&mut app, "\x1b");

        // The open board waits as well, but the human is there already.
        for board in [1, 3] {
            add_question(&mut app.store, board);
        }
        press(&mut app, "o");
        assert_eq!(labels(&app), ["api", "app", "web"]);
        assert_eq!(app.view.selected_board().expect("a board").label, "app");

        // The selection stays with its board when another one goes past it.
        press(&mut app, "j");
        assert_eq!(app.view.selected_board().expect("a board").label, "web");
        add_question(&mut app.store, 2);
        app.reload();
        assert_eq!(labels(&app), ["api", "web", "app"]);
        press(&mut app, "\n");
        assert_eq!(app.board.name, "web");
        assert!(app.take_arrival() && !app.take_arrival());
    }

    #[test]
    fn the_open_board_can_be_chosen_as_well() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = app_with(dir.path(), &["api", "web"]);
        app.view.filter = "retry".to_string();
        go_to(&mut app, "api");
        assert_eq!((app.board.name.as_str(), app.left.len()), ("api", 0));
        assert_eq!(app.view.filter, "retry");
        assert!(!app.take_arrival() && app.view.status.is_empty());
    }

    #[test]
    fn each_board_keeps_its_items_filter_marks_and_undo() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = app_with(dir.path(), &["api", "web"]);
        for (board, title) in [(1, "retry the upload"), (1, "log in"), (2, "a new page")] {
            add_item(&mut app.store, board, title, Status::Ready);
        }
        app.reload();
        app.select_item("S-1");
        press(&mut app, " ");
        press(&mut app, "/retry\n");
        app.view.show_cancelled = true;
        press(&mut app, "z");
        assert!(app.view.expanded_column().is_some());

        go_to(&mut app, "web");
        let titles = |app: &App| {
            let items = app.view.items.iter();
            items.map(|item| item.title.clone()).collect::<Vec<_>>()
        };
        assert_eq!(app.view.board_name, "web");
        assert_eq!(app.view.status, "switched to web");
        assert_eq!(titles(&app), ["a new page"]);
        assert!(app.view.filter.is_empty() && app.view.marked.is_empty());
        assert!(!app.view.show_cancelled);
        assert_eq!(app.view.expanded_column(), None);
        // The same key is another item here.
        app.select_item("S-1");
        press(&mut app, " ");
        assert_eq!(app.view.marked.len(), 1);
        press(&mut app, " ");

        go_to(&mut app, "api");
        assert_eq!(titles(&app), ["retry the upload", "log in"]);
        assert_eq!(app.view.filter, "retry");
        assert_eq!(app.view.marked, ["S-1".to_string()].into());
        assert!(app.view.show_cancelled);
        // An expanded column belongs to the board that was open.
        assert_eq!(app.view.expanded_column(), None);

        go_to(&mut app, "web");
        assert!(app.view.marked.is_empty());
        assert_eq!(app.left.len(), 1, "there is one of each board");
        assert!(app.left.values().all(|app| app.left.is_empty()));
    }

    #[test]
    fn the_settings_of_the_board_apply_once_it_is_open() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = dir.path().join("config.toml");
        let write = |agent: &str| {
            let text = format!(
                "[keys]\nboards = \"Z\"\n[review]\nagent = \"claude\"\n\
                 [boards.web-2.review]\nagent = \"{agent}\"\n"
            );
            std::fs::write(&config, text).expect("config");
        };
        write("codex");
        let mut app = app_with(dir.path(), &["api", "web"]);
        for board in [1, 2] {
            add_item(&mut app.store, board, "work", Status::Review);
        }
        app.config_path = Some(config.clone());
        app.view.show_details = true;
        app.reload();
        let reviewer = |app: &mut App| {
            app.select_item("S-1");
            app.open_review_form();
            let form = app.view.start_form.take().expect("review form");
            form.agent_kind.clone()
        };
        assert_eq!(reviewer(&mut app), "claude");
        // The key from the config, and not the one it has by default.
        press(&mut app, "o");
        assert_eq!(app.view.active_modal(), None);
        press(&mut app, "Z");
        assert_eq!(app.view.active_modal(), Some(Modal::Boards));
        press(&mut app, "Z");
        assert_eq!(app.view.active_modal(), None);

        press(&mut app, "Zj\n");
        assert_eq!(app.board.slug, "web-2");
        assert_eq!(reviewer(&mut app), "codex");
        assert!(app.view.show_details, "the panel belongs to the window");

        // A board that is back goes by the config as it is by then.
        press(&mut app, "Zj\n");
        assert_eq!(reviewer(&mut app), "claude");
        write("gemini");
        press(&mut app, "Zj\n");
        assert_eq!(reviewer(&mut app), "gemini");
    }

    #[test]
    fn a_result_waits_on_the_board_that_it_belongs_to() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = app_with(dir.path(), &["api", "web"]);
        for board in [1, 1, 2] {
            add_item(&mut app.store, board, "work", Status::Ready);
        }
        app.reload();
        let [first, second] = ["S-1", "S-2"].map(|key| begin_start(&mut app, key));

        go_to(&mut app, "web");
        let api = |app: &App| {
            let mut boards = app.view.boards.iter();
            boards.find(|it| it.label == "api").expect("api").clone()
        };
        assert_eq!(
            api(&app).pending.len(),
            2,
            "the human sees what goes on there"
        );
        assert!(
            app.view.pending.is_empty(),
            "S-1 of this board does not start"
        );
        assert!(!app.guard_busy("S-1"));

        app.view.status = StatusText::default();
        first(Ok(()));
        assert!(tick(&mut app), "the screen changes");
        assert_eq!(api(&app).pending.len(), 1);
        assert!(!api(&app).has_report, "the other start is still under way");
        second(Err("no space left"));
        tick(&mut app);
        assert!(api(&app).pending.is_empty() && api(&app).has_report);
        assert!(app.view.status.is_empty(), "{}", app.view.status);
        assert!(!tick(&mut app), "nothing more happens");

        go_to(&mut app, "api");
        tick(&mut app);
        assert_eq!(
            app.view.status,
            "switched to api · start S-2: no space left · started S-1 as scrum-s-1"
        );
        assert!(app.view.status_is_error);
        assert!(app.view.pending.is_empty() && app.starting.is_empty());
        tick(&mut app);
        assert!(!api(&app).has_report);
        // It is said once.
        go_to(&mut app, "web");
        tick(&mut app);
        assert_eq!(app.view.status, "switched to web");
    }

    #[test]
    fn a_reply_of_the_planner_and_a_message_that_failed_stay_with_their_board() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = app_with(dir.path(), &["api", "web"]);
        for board in [1, 2] {
            let key = add_item(&mut app.store, board, "work", Status::Ready);
            app.store
                .start_item_link(board, &key, "w1", "w1:p1", None, "dev")
                .expect("start");
        }
        app.reload();
        let key = "S-1".to_string();
        app.view
            .pending
            .insert(key.clone(), SpawnKind::Prompt.into());
        app.prompt_drafts.insert(key.clone(), "hello".to_string());
        app.view.planner.busy = true;
        let (updates, replies) = (app.start_tx.clone(), app.planner_tx.clone());
        let reply = PlannerResult {
            session: app.view.planner.session.clone(),
            turn: PlannerTurn::Chat,
            result: Ok("two items".to_string()),
            requirements_expected: false,
        };

        go_to(&mut app, "web");
        let result = Err(anyhow::anyhow!("herdr timed out"));
        let sent = updates.send(WorkerUpdate::Prompted { key, result });
        sent.expect("the board that sends it still listens");
        replies.send(reply).expect("and so does its planner");
        assert!(tick(&mut app));
        assert_eq!(app.view.status, "switched to web");
        let last = |app: &App| app.view.planner.messages.last().map(|it| it.text.clone());
        assert_ne!(last(&app).as_deref(), Some("two items"));
        let draft = |app: &mut App| {
            app.select_item("S-1");
            press(app, "p");
            let form = app.view.prompt_form.take().expect("prompt form");
            form.text.clone()
        };
        assert_eq!(draft(&mut app), "");

        go_to(&mut app, "api");
        tick(&mut app);
        assert_eq!(
            app.view.status,
            "switched to api · prompt S-1: herdr timed out"
        );
        assert!(!app.view.planner.busy);
        assert_eq!(last(&app).as_deref(), Some("two items"));
        assert_eq!(draft(&mut app), "hello", "for another try");
    }

    #[test]
    fn a_result_that_comes_after_the_return_is_shown_at_once() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = app_with(dir.path(), &["api", "web"]);
        add_item(&mut app.store, 1, "work", Status::Ready);
        app.reload();
        let finish = begin_start(&mut app, "S-1");
        go_to(&mut app, "web");
        go_to(&mut app, "api");
        assert!(app.view.pending.contains_key("S-1"));
        assert!(app.guard_busy("S-1"));
        finish(Ok(()));
        tick(&mut app);
        assert_eq!(app.view.status, "started S-1 as scrum-s-1");
        assert_eq!(app.view.selected_item().expect("an item").key, "S-1");
    }

    #[test]
    fn what_a_worker_is_busy_with_does_not_wait_for_the_human() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = app_with(dir.path(), &["api", "web"]);
        let key = add_question(&mut app.store, 1);
        app.reload();
        assert_eq!(
            (app.view.turns().count(), app.view.turns_elsewhere()),
            (1, 0)
        );

        go_to(&mut app, "web");
        assert_eq!(
            (app.view.turns().count(), app.view.turns_elsewhere()),
            (0, 1)
        );
        go_to(&mut app, "api");
        let _finish = begin_start(&mut app, &key);
        go_to(&mut app, "web");
        assert_eq!(app.view.turns_elsewhere(), 0);
    }

    #[test]
    fn boards_with_the_same_name_are_told_apart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = app_with(dir.path(), &["api", "api", "web"]);
        assert_eq!(labels(&app), ["api (api)", "api (api-2)", "web"]);
        go_to(&mut app, "api (api-2)");
        assert_eq!(app.board.id, 2);
        app.store.rename_board(2, "notes").expect("rename");
        app.reload();
        assert_eq!(labels(&app), ["api", "notes", "web"]);
        go_to(&mut app, "web");
        app.store.rename_board(2, "diary").expect("rename");
        go_to(&mut app, "diary");
        assert_eq!(app.view.board_name, "diary", "not the one it had before");
    }

    #[test]
    fn a_board_that_cannot_be_opened_leaves_the_human_where_they_are() {
        // Nobody else can open a database that is only in memory.
        let mut app = test_app();
        app.store
            .get_or_create_board("web", "Web", None)
            .expect("board");
        app.view.filter = "retry".to_string();
        app.reload();
        go_to(&mut app, "Web");
        assert_eq!(app.view.status, "switch to Web: the database has no file");
        assert!(app.view.status_is_error);
        assert_eq!((app.board.name.as_str(), app.left.len()), ("Demo", 0));
        assert_eq!(app.view.filter, "retry");
        assert!(!app.take_arrival());
    }

    /// As `boards delete` does in another process.
    fn delete(other: &mut Store, board: &Board) {
        let version = other.data_version().expect("version");
        assert!(other.delete_board(board, version).expect("delete"));
    }

    /// `web` and `api`, of which the second one is open, and another connection. The last
    /// board has to be the one that is deleted: only then a new one gets its id.
    fn two_boards(dir: &Path) -> (App, Store, Board) {
        let (mut store, mut boards) = store_with(dir, &["web", "api"]);
        let api = boards.remove(1);
        for title in ["first", "second"] {
            add_item(&mut store, api.id, title, Status::Ready);
        }
        let other = Store::open(&dir.join("scrum.db")).expect("database");
        (open(store, &api), other, api)
    }

    /// The name and the slug of the boards that take the place of `api`: that of another
    /// repository, and a new one for the same repository.
    const NEW_BOARDS: [(&str, &str); 2] = [("notes", "notes"), ("api", "api-2")];

    /// A new board with the id of `deleted`, and with an item that has the same key. It is
    /// made right after that one was deleted, which mostly is the same second.
    fn board_in_place_of(other: &mut Store, deleted: &Board, (name, slug): (&str, &str)) -> Board {
        let new = other.get_or_create_board(slug, name, None);
        let new = new.expect("board");
        assert_eq!(new.id, deleted.id);
        assert_eq!(add_item(other, new.id, "a new one", Status::Ready), "S-1");
        new
    }

    fn titles(app: &App) -> Vec<&str> {
        let items = app.view.items.iter();
        items.map(|item| item.title.as_str()).collect()
    }

    #[test]
    fn a_window_stops_with_a_board_that_is_deleted_whoever_gets_its_id() {
        // The loop finds out by itself, unless a key comes first.
        let ways = |place| [(place, false), (place, true)];
        for (place, key_first) in NEW_BOARDS.into_iter().flat_map(ways) {
            let dir = tempfile::tempdir().expect("tempdir");
            let (mut app, mut other, api) = two_boards(dir.path());
            app.view.show_details = true;
            app.select_item("S-1");
            press(&mut app, "n");
            assert_eq!(app.view.active_modal(), Some(Modal::NewItem));
            press(&mut app, "\x1b ");
            assert_eq!(app.view.marked.len(), 1);

            delete(&mut other, &api);
            let new = board_in_place_of(&mut other, &api, place);
            let asked = dir.path().join("asked");
            herdr_running(dir.path(), &format!("touch '{}'", asked.display()));
            let version = other.data_version().expect("version");
            if key_first {
                // Into the sprint, or on to the next status: whatever it is, not now.
                press(&mut app, "A");
            } else {
                assert!(tick(&mut app), "the screen changes");
            }
            assert_eq!(app.view.open_modals(), [Modal::Deleted]);
            assert!(app.take_loss() && !app.take_loss(), "it is lost once");
            assert!(titles(&app).is_empty() && app.view.marked.is_empty());
            assert!(app.view.show_details, "the panel belongs to the window");

            for key in ('!'..='~').filter(|key| !"oq".contains(*key)) {
                press(&mut app, &key.to_string());
                tick(&mut app);
                assert_eq!(app.view.open_modals(), [Modal::Deleted], "{key}");
            }
            app.reload();
            assert!(titles(&app).is_empty() && !app.should_quit);
            assert_eq!(other.data_version().expect("version"), version);
            assert!(!asked.exists(), "nobody looks after its agents");
            assert!(!app.take_loss());

            // The new one is a board like any other, and nothing of the old one is on it.
            press(&mut app, "o");
            assert_eq!(labels(&app), ["web", place.0]);
            assert!(app.view.boards.iter().all(|board| !board.is_open));
            press(&mut app, "\x1b");
            assert_eq!(app.view.active_modal(), Some(Modal::Deleted));
            go_to(&mut app, place.0);
            assert!(app.board.is_same(&new) && app.take_arrival());
            assert_eq!(titles(&app), ["a new one"]);
            assert!(app.left.is_empty() && app.view.marked.is_empty());
        }
    }

    #[test]
    fn a_deleted_board_can_be_left_or_the_window_closed() {
        for (keys, quits, active) in [
            ("\n", false, Some(Modal::Boards)),
            ("\x1b", true, Some(Modal::Deleted)),
            ("x", true, Some(Modal::Deleted)),
            // q is no longer the quit key; it does nothing here.
            ("q", false, Some(Modal::Deleted)),
        ] {
            let dir = tempfile::tempdir().expect("tempdir");
            let (mut app, mut other, api) = two_boards(dir.path());
            let bound = [("quit".to_string(), "x".to_string())];
            app.view.keymap = crate::tui::app::Keymap::from_config(&bound.into());
            delete(&mut other, &api);
            tick(&mut app);
            press(&mut app, keys);
            assert_eq!(app.view.active_modal(), active, "{keys:?}");
            assert_eq!(app.should_quit, quits, "{keys:?}");
        }

        // Without another board, there is none to choose.
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = app_with(dir.path(), &["api"]);
        let mut other = Store::open(&dir.path().join("scrum.db")).expect("database");
        delete(&mut other, &app.board);
        tick(&mut app);
        press(&mut app, "o\n");
        assert_eq!(app.view.open_modals(), [Modal::Deleted]);
        // Until somebody makes one.
        other
            .get_or_create_board("web", "web", None)
            .expect("board");
        tick(&mut app);
        go_to(&mut app, "web");
        assert_eq!(app.view.open_modals(), []);
    }

    #[test]
    fn a_board_that_was_left_and_is_deleted_does_not_come_back_as_another_one() {
        for place in NEW_BOARDS {
            let dir = tempfile::tempdir().expect("tempdir");
            let (mut app, mut other, api) = two_boards(dir.path());
            app.view.filter = "first".to_string();
            app.prompt_drafts.insert("S-1".into(), "hello".into());
            let finish = begin_start(&mut app, "S-1");
            go_to(&mut app, "web");
            assert_eq!(app.left.len(), 1);

            delete(&mut other, &api);
            let new = board_in_place_of(&mut other, &api, place);
            // What the worker came to is for the board that is gone.
            finish(Err("no space left"));
            tick(&mut app);

            assert!(!app.view.is_deleted && app.left.is_empty(), "{place:?}");
            assert!(!app.take_loss(), "the window shows another one");
            let mut listed = app.view.boards.iter();
            let listed = listed.find(|board| board.label == place.0);
            let listed = listed.expect("the new board");
            assert!(listed.pending.is_empty() && !listed.has_report);
            go_to(&mut app, place.0);
            tick(&mut app);
            assert_eq!(app.view.status, &*format!("switched to {}", place.0));
            assert!(app.board.is_same(&new) && app.view.filter.is_empty());
            assert!(app.prompt_drafts.is_empty() && app.view.pending.is_empty());
            assert_eq!(titles(&app), ["a new one"]);
        }
    }

    #[test]
    fn a_board_that_changes_hands_while_the_list_is_open_is_not_opened() {
        for place in NEW_BOARDS {
            let dir = tempfile::tempdir().expect("tempdir");
            let (store, boards) = store_with(dir.path(), &["web", "api"]);
            let mut other = Store::open(&dir.path().join("scrum.db")).expect("database");
            let mut app = open(store, &boards[0]);
            press(&mut app, "oj");
            delete(&mut other, &boards[1]);
            board_in_place_of(&mut other, &boards[1], place);
            press(&mut app, "\n");
            assert_eq!(app.board.name, "web", "{place:?}");
            assert_eq!(app.view.status, "switch to api: the board no longer exists");
        }
    }

    #[test]
    fn a_board_that_is_renamed_or_archived_stays_open() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut app, mut other, api) = two_boards(dir.path());
        app.select_item("S-1");
        press(&mut app, " ");
        other.rename_board(api.id, "invoices").expect("rename");
        tick(&mut app);
        assert_eq!(labels(&app), ["web", "invoices"]);
        other.archive_board(api.id).expect("archive");
        tick(&mut app);

        assert!(!app.view.is_deleted);
        assert_eq!(titles(&app), ["first", "second"]);
        assert_eq!(app.view.marked.len(), 1);
        go_to(&mut app, "web");
        assert_eq!(app.left.len(), 1, "it is still there");
    }
}
