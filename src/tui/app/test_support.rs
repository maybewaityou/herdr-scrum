//! Fixtures shared by the store tests.

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::time::Instant;

use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use ratatui::text::Span;

use super::App;
use super::targets::Target;
use super::view::{BoardColumn, BoardView};
use crate::config::{Config, TEST_HERDR_BIN};
use crate::domain::{Item, ItemEvent, ItemKind, NewItem, Status};
use crate::herdr::Herdr;
use crate::service::{EditedText, StartOutcome};
use crate::store::{ItemFilter, SprintFilter, Store};
use crate::test_fake::write_fake;
use crate::tui::input::Came;
use crate::tui::ui;

pub(super) fn status_columns(statuses: &[Status]) -> Vec<BoardColumn> {
    statuses.iter().copied().map(BoardColumn::Status).collect()
}

pub(in crate::tui) fn test_app() -> App {
    let mut store = Store::open_in_memory().expect("in-memory store");
    let board = store
        .get_or_create_board("demo", "Demo", None)
        .expect("board");
    App::for_board(store, board, Config::default())
}

/// The same with this name of the board, and S-1 in Review. Nobody works on it, so nothing here asks
/// Herdr.
pub(in crate::tui) fn app_in_review(slug: &str) -> App {
    let mut store = Store::open_in_memory().expect("in-memory store");
    let board = store.get_or_create_board(slug, "Demo", None);
    let board = board.expect("board");
    let mut app = App::for_board(store, board, Config::default());
    let (store, board) = (&mut app.store, app.board.id);
    let created = store.create_item(board, &sample_new_item("work"), None);
    created.expect("item");
    for status in [Status::Ready, Status::InProgress, Status::Review] {
        store.move_item(board, "S-1", status).expect("move");
    }
    load_all_items(&mut app);
    app.select_item("S-1");
    app
}

/// How large the board is for [`turn_wheel`].
pub(in crate::tui) const SCREEN: Rect = Rect::new(0, 0, 170, 40);

/// One event of the mouse that reaches the board at once. Returns whether it has to be
/// drawn.
pub(in crate::tui) fn turn_wheel(
    app: &mut App,
    kind: MouseEventKind,
    (column, row): (u16, u16),
    at: Instant,
) -> bool {
    let mouse = MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    let came = Came {
        after: at,
        read: at,
    };
    app.handle_mouse(mouse, came, SCREEN)
}

/// What the board shows on [`SCREEN`], row by row.
pub(super) fn shown(app: &App) -> String {
    shown_on(app, SCREEN)
}

/// The same in a window of another size.
pub(super) fn shown_on(app: &App, screen: Rect) -> String {
    let backend = TestBackend::new(screen.width, screen.height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let frame = terminal.draw(|frame| ui::draw(frame, &app.view));
    let buffer = frame.expect("draw").buffer;
    let cells = buffer.content.chunks(usize::from(screen.width));
    let rows = cells.map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>());
    rows.collect::<Vec<_>>().join("\n")
}

/// The board draws before it waits for the next event.
fn draw(app: &App, screen: Rect) {
    let backend = TestBackend::new(screen.width, screen.height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let frame = terminal.draw(|frame| ui::draw(frame, &app.view));
    frame.expect("draw");
}

/// Where a click hits `target` on [`SCREEN`]: the cells in this column, from top to bottom.
pub(super) fn cells_of(app: &App, target: Target, column: u16) -> Vec<(u16, u16)> {
    draw(app, SCREEN);
    let targets = app.view.targets.borrow();
    let rows = (0..SCREEN.height).filter(|row| targets.at(column, *row) == Some(target));
    rows.map(|row| (column, row)).collect()
}

/// Press the left button on what the board shows on a screen of this size.
pub(in crate::tui) fn click_on(app: &mut App, screen: Rect, at: (u16, u16), time: Instant) -> bool {
    draw(app, screen);
    turn_wheel(app, MouseEventKind::Down(MouseButton::Left), at, time)
}

/// A Herdr whose only agent, in `pane`, has this status. The current thread uses
/// it from now on.
pub(super) fn herdr_listing(dir: &Path, pane: &str, status: &str) -> Herdr {
    let list = serde_json::json!({ "result": { "agents": [{
        "agent": "claude", "name": "dev", "pane_id": pane, "agent_status": status,
    }]}});
    herdr_running(dir, &format!("echo '{list}'"))
}

/// A Herdr that runs `script` for every call. The current thread uses it from now
/// on.
pub(super) fn herdr_running(dir: &Path, script: &str) -> Herdr {
    let path = dir.join("herdr");
    write_fake(&path, format!("#!/bin/sh\n{script}\n"));
    TEST_HERDR_BIN.set(path.to_string_lossy().into_owned());
    Herdr::new()
}

pub(super) fn blocked_view() -> BoardView {
    let item = Item {
        id: 7,
        board_id: 1,
        key: "S-7".to_string(),
        kind: ItemKind::Task,
        title: "block me".to_string(),
        description: Some("a description".to_string()),
        acceptance: None,
        status: Status::Blocked,
        priority: 2,
        points: Some(3),
        difficulty: None,
        sprint_id: None,
        workspace_id: None,
        pane_id: None,
        tab_id: None,
        agent_name: None,
        blocked_by: Some(crate::domain::BlockedBy::Human),
        labels: vec!["tui".to_string()],
        external_ref: None,
        created_at: "2026-12-10T00:00:00Z".to_string(),
        updated_at: "2026-12-10T00:00:00Z".to_string(),
        completed_at: None,
        archived_at: None,
        rank: 0,
        parent_id: None,
        due_on: None,
        estimate_minutes: None,
        spent_minutes: None,
        awaiting_agent_work: false,
        waiting: None,
        base_branch: None,
        goal_item: false,
        machine: None,
        always_worktree: false,
        branch: None,
    };

    let events = vec![
        ItemEvent {
            id: 1,
            item_id: 7,
            at: "2026-12-10T00:00:00Z".to_string(),
            kind: "created".to_string(),
            from_status: None,
            to_status: Some(Status::Backlog),
            // Created events duplicate the title, so they are hidden.
            note: Some("block me".to_string()),
            edit: None,
            extra_changes: None,
            from_machine: None,
            rework: None,
        },
        ItemEvent {
            id: 2,
            item_id: 7,
            at: "2026-12-10T00:01:00Z".to_string(),
            kind: "blocked".to_string(),
            from_status: Some(Status::InProgress),
            to_status: Some(Status::Blocked),
            note: Some("need API key".to_string()),
            edit: None,
            extra_changes: None,
            from_machine: None,
            rework: None,
        },
    ];

    let mut events_by_item = HashMap::new();
    events_by_item.insert(7, events);

    BoardView {
        selected_col: 3, // Blocked
        items: vec![item],
        events: events_by_item,
        ..BoardView::default()
    }
}

pub(super) fn detail_test_item(app: &mut App) -> Item {
    app.store
        .create_item(
            app.board.id,
            &NewItem {
                kind: ItemKind::Task,
                title: "review me".to_string(),
                description: None,
                acceptance: None,
                priority: 3,
                points: None,
                difficulty: None,
                labels: Vec::new(),
                external_ref: None,
                workspace_id: None,
                pane_id: None,
                tab_id: None,
                agent_name: None,
                due_on: None,
                estimate_minutes: None,
                spent_minutes: None,
                goal_item: false,
                machine: None,
            },
            None,
        )
        .expect("item")
}

pub(in crate::tui) fn sample_new_item(title: &str) -> NewItem {
    NewItem {
        kind: ItemKind::Task,
        title: title.to_string(),
        description: None,
        acceptance: None,
        priority: 3,
        points: Some(3),
        difficulty: None,
        labels: Vec::new(),
        external_ref: None,
        workspace_id: None,
        pane_id: None,
        tab_id: None,
        agent_name: None,
        due_on: None,
        estimate_minutes: None,
        spent_minutes: None,
        goal_item: false,
        machine: None,
    }
}

/// What the board has asked the editor to open and not handed over yet.
pub(in crate::tui) fn for_the_editor(app: &App) -> Option<String> {
    let config = app.config_requested.then_some("config.toml");
    let (item, text) = (&app.edit_requested, &app.long_text_request);
    let is_asked = config.is_some() || item.is_some() || text.is_some();
    is_asked.then(|| format!("{config:?} {item:?} {text:?}"))
}

/// What an editor that did not fail leaves.
pub(super) fn edited(text: &str) -> EditedText {
    EditedText {
        text: text.to_string(),
        failure: None,
    }
}

pub(super) fn load_all_items(app: &mut App) {
    app.view.items = app
        .store
        .list_items(
            app.board.id,
            ItemFilter {
                status: None,
                sprint: SprintFilter::All,
                include_archived: false,
            },
        )
        .expect("items");
}

pub(super) fn outcome(key: &str) -> StartOutcome {
    StartOutcome {
        key: key.to_string(),
        workspace_id: Some("w9".to_string()),
        tab_id: Some("w9:t2".to_string()),
        pane_id: Some("w9:p1".to_string()),
        agent_name: "scrum-s-1".to_string(),
        workspace_label: "demo · scrum".to_string(),
        tab_label: "[S-1] task".to_string(),
        workspace_mode: "shared".to_string(),
        branch: None,
        base_branch: None,
        worktree_path: None,
        setup: None,
        prompt: "do the work".to_string(),
        agent_args: Vec::new(),
        dry_run: false,
        prompt_error: None,
        earlier_work: None,
        warning: None,
        left_open: Default::default(),
    }
}

/// A hint in the last line of the screen.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::tui) struct ShownHint {
    /// The keys, without the second one of `Esc Esc`.
    pub keys: String,
    /// What they do, without the blanks between words.
    pub does: String,
    /// The cells of both.
    pub cells: Range<u16>,
}

impl ShownHint {
    /// The keys that the human reads, as far as they all do the same.
    pub(in crate::tui) fn targets(&self) -> Vec<Target> {
        if matches!(self.keys.as_str(), "hjkl" | "↑/↓" | "←/→" | "Tab/Space") {
            return Vec::new();
        }
        // The key for the filter is the same character as what is between two keys.
        let keys = match self.keys.as_str() {
            "/" => vec!["/"],
            keys => keys.split('/').collect(),
        };
        if self.keys == "⋯" {
            return vec![Target::More];
        }
        let keys = keys.into_iter().filter(|key| !matches!(*key, "←" | "→"));
        let keys = keys.map(|key| {
            let mut modifiers = KeyModifiers::NONE;
            let code = match key {
                "⏎" => KeyCode::Enter,
                "Esc" => KeyCode::Esc,
                "Tab" => KeyCode::Tab,
                "Shift-Tab" => KeyCode::BackTab,
                "Space" => KeyCode::Char(' '),
                key => {
                    let letter = key.strip_prefix("Ctrl-");
                    if letter.is_some() {
                        modifiers = KeyModifiers::CONTROL;
                    }
                    let letter = letter.map_or(key.to_string(), str::to_lowercase);
                    let mut letters = letter.chars();
                    let first = letters.next().expect("a key");
                    assert_eq!(letters.next(), None, "{self:?}");
                    KeyCode::Char(first)
                }
            };
            Target::Key(code, modifiers)
        });
        keys.collect()
    }

    /// The cell that a finger aims at.
    pub(in crate::tui) fn middle(&self) -> u16 {
        (self.cells.start + self.cells.end) / 2
    }
}

/// The hints that the board shows on a screen of this size, as the human reads them.
pub(in crate::tui) fn hints_on(app: &App, screen: Rect) -> Vec<ShownHint> {
    let backend = TestBackend::new(screen.width, screen.height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let frame = terminal.draw(|frame| ui::draw(frame, &app.view));
    let buffer = frame.expect("draw").buffer;
    let y = screen.height - 1;
    let symbol = |x: u16| buffer[(x, y)].symbol();
    let bullets = (0..screen.width).filter(|x| symbol(*x) == "•");
    let ends: Vec<u16> = bullets.chain([screen.width]).collect();
    let mut from = 0;
    let parts = ends.into_iter().filter_map(|end| {
        let cells = from..end;
        from = end + 1;
        let first = cells.clone().find(|x| symbol(*x) != " ")?;
        let last = cells.rev().find(|x| symbol(*x) != " ")?;
        let text: String = (first..=last).map(symbol).collect();
        let (keys, does) = text.split_once(' ').unwrap_or((&text, ""));
        let does = does.strip_prefix("Esc ").unwrap_or(does).replace(' ', "");
        Some(ShownHint {
            keys: keys.to_string(),
            does,
            cells: first..last + Span::raw(symbol(last)).width() as u16,
        })
    });
    parts.collect()
}

/// Every cell of the last line hits the hint that is there, or nothing: no cell between two hints
/// belongs to both or to the wrong one, and what is not one key cannot be hit. `never` names what
/// must not be hit either.
pub(in crate::tui) fn assert_hints_are_hit(app: &App, screen: Rect, never: &[&str]) {
    let hints = hints_on(app, screen);
    let targets = app.view.targets.borrow();
    let y = screen.height - 1;
    for (index, hint) in hints.iter().enumerate() {
        let can_be_hit = !never.contains(&hint.does.as_str());
        let keys = hint.targets();
        for x in hint.cells.clone() {
            let hit = targets.at(x, y);
            match hit {
                Some(target) => assert!(can_be_hit && keys.contains(&target), "{hint:?}: {hit:?}"),
                None => assert!(
                    !can_be_hit || keys.is_empty(),
                    "{hint:?} at {x} in {hints:?}"
                ),
            }
        }
        // The blanks around it may belong to it, but what is between two hints to none.
        let to = hints
            .get(index + 1)
            .map_or(screen.width, |next| next.cells.start);
        let between: Vec<_> = (hint.cells.end..to).map(|x| targets.at(x, y)).collect();
        if index + 1 < hints.len() {
            let end = targets.at(hint.cells.end - 1, y);
            let start = targets.at(to, y);
            assert_eq!(between.len(), 4, "{hints:?}");
            assert_eq!(between[2], None, "{hint:?}");
            assert_eq!((between[0], between[1], between[3]), (end, end, start));
        } else {
            assert!(between.iter().skip(3).all(Option::is_none), "{hint:?}");
        }
    }
    assert!(!hints.is_empty());
}
