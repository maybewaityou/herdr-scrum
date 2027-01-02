//! A click on each hint in the last line of the board: it is its key, in every state that the board
//! can be in.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::layout::Rect;

use super::App;
use super::keymap::Keymap;
use super::targets::Target;
use super::test_support::*;
use super::view::{Modal, SprintView};
use crate::domain::{Completion, Status};
use crate::store::{CycleTime, NewReport, connect_to_sample_hub};
use crate::tui::ui::in_chinese;

/// Wide enough for all hints there are.
pub(super) const WIDE: Rect = Rect::new(0, 0, 300, 12);

/// The moment that every board of these tests was made at, so that two boards opened on either
/// side of a minute show the same times.
const FIXED_AT: &str = "2026-12-10T00:00:00Z";

/// What the board must not do for a click: nobody gets back to it without a keyboard.
const NEVER: &[&str] = &["Quit", "退出"];

pub(super) fn press(app: &mut App, code: KeyCode) {
    app.handle_key(code, KeyModifiers::NONE);
}

/// S-1 with an agent in this status, and selected.
pub(super) fn with_item(status: Status) -> App {
    let mut app = test_app();
    add(&mut app, status);
    app.view.show_cancelled = true;
    app.reload();
    app.select_item("S-1");
    assert_eq!(
        app.view.selected_item().map(|item| item.status),
        Some(status)
    );
    app
}

/// Another item in this status.
pub(super) fn add(app: &mut App, status: Status) {
    let board = app.board.id;
    let item = app.store.create_item(board, &sample_new_item("work"), None);
    let key = item.expect("item").key;
    let way: &[Status] = match status {
        Status::Backlog => &[],
        Status::Ready => &[Status::Ready],
        Status::InProgress => &[Status::Ready, Status::InProgress],
        Status::Blocked => &[Status::Ready, Status::InProgress, Status::Blocked],
        Status::Review => &[Status::Ready, Status::InProgress, Status::Review],
        Status::Done => &[
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ],
        Status::Cancelled => &[Status::Cancelled],
    };
    for status in way {
        app.store.move_item(board, &key, *status).expect("move");
        if *status == Status::InProgress {
            let linked = app
                .store
                .link_item(board, &key, None, None, None, Some("dev"));
            linked.expect("link");
        }
    }
}

/// S-1 in this status is marked, and there is a sprint.
pub(super) fn marked(status: Status) -> App {
    let mut app = with_item(status);
    let started = app.store.start_sprint(app.board.id, "sprint-1", 14, None);
    started.expect("sprint");
    app.reload();
    app.select_item("S-1");
    press(&mut app, KeyCode::Char(' '));
    assert_eq!(app.view.marked.len(), 1);
    app
}

fn marked_in_the_sprint() -> App {
    let mut app = marked(Status::Ready);
    let sprint = app.view.sprint.as_ref().expect("sprint").id;
    let planned = app.store.set_item_sprint(app.board.id, "S-1", Some(sprint));
    planned.expect("plan");
    app.reload();
    app.select_item("S-1");
    app
}

fn marked_in_the_archive() -> App {
    let mut app = with_item(Status::Backlog);
    press(&mut app, KeyCode::Char(' '));
    press(&mut app, KeyCode::Char('A'));
    press(&mut app, KeyCode::Char('H'));
    app.reload();
    app.select_item("S-1");
    press(&mut app, KeyCode::Char(' '));
    assert_eq!(app.view.marked.len(), 1, "{}", app.view.status);
    app
}

fn with_machines() -> App {
    let mut app = with_item(Status::Ready);
    connect_to_sample_hub(&mut app.store);
    app.reload();
    app
}

/// What an agent has left for later, another board, and a turn of the human.
fn with_everything_else() -> App {
    let mut app = with_item(Status::InProgress);
    let board = app.board.id;
    let report = NewReport {
        summary: "done",
        follow_ups: &["no limit for retries".to_string()],
    };
    let reported = app.store.report_completion(board, "S-1", report, None);
    reported.expect("report");
    let other = app.store.get_or_create_board("other", "Other", None);
    other.expect("board");
    app.reload();
    app.view.your_turns.insert("S-1".to_string());
    app.select_item("S-1");
    app
}

fn filtered(typing: bool) -> App {
    let mut app = with_item(Status::Backlog);
    for key in "/work".chars() {
        press(&mut app, KeyCode::Char(key));
    }
    if !typing {
        press(&mut app, KeyCode::Enter);
    }
    app
}

fn expanded() -> App {
    let mut app = with_item(Status::Ready);
    press(&mut app, KeyCode::Char('z'));
    app
}

fn closed_sprint() -> App {
    let mut app = with_item(Status::Done);
    let board = app.board.id;
    let sprint = app.store.start_sprint(board, "sprint-1", 14, None);
    let sprint = sprint.expect("sprint").id;
    app.store.close_sprint(board).expect("close");
    app.reload();
    app.view.sprint_view = SprintView::Sprint(sprint);
    app.reload();
    app
}

/// All that an action can bring about: the screen, what is open, and what the board does before it
/// draws again.
pub(super) fn outcome(app: &App) -> String {
    format!(
        "{}\n{:?} {:?} {:?} {} {} {} {:?}",
        shown_on(app, WIDE),
        app.view.open_modals(),
        app.view.status,
        app.edit_requested,
        app.reload_requested,
        app.should_quit,
        app.config_requested,
        app.view.marked,
    )
}

fn tap(app: &mut App, at: u16, now: Instant) -> bool {
    click_on(app, WIDE, (at, WIDE.height - 1), now)
}

/// Without what the last key has opened or asked the board for.
fn close_all(mut app: App) -> App {
    while app.has_modal() {
        press(&mut app, KeyCode::Esc);
    }
    app.edit_requested = None;
    app.reload_requested = false;
    app
}

/// Show the times of `FIXED_AT` on this board, in what it shows and in the history that its
/// details take from the store.
pub(super) fn at_a_fixed_moment(mut app: App) -> App {
    let at: jiff::Timestamp = FIXED_AT.parse().expect("a time");
    for item in &mut app.view.items {
        item.created_at = FIXED_AT.to_string();
        item.updated_at = FIXED_AT.to_string();
        if item.completed_at.is_some() {
            item.completed_at = Some(FIXED_AT.to_string());
        }
        if item.archived_at.is_some() {
            item.archived_at = Some(FIXED_AT.to_string());
        }
    }
    for since in app.view.status_since.values_mut() {
        *since = at;
    }
    for cycle in app.view.cycle_times.values_mut() {
        *cycle = CycleTime {
            started_at: at,
            finished_at: at,
        };
    }
    for completion in app.view.completions.values_mut() {
        if let Completion::Reported { at: reported, .. } = completion {
            *reported = FIXED_AT.to_string();
        }
    }
    let fix_sprint = |sprint: &mut crate::domain::Sprint| {
        sprint.starts_on = "2026-12-10".to_string();
        sprint.ends_on = "2026-12-24".to_string();
        sprint.created_at = FIXED_AT.to_string();
        if sprint.closed_at.is_some() {
            sprint.closed_at = Some(FIXED_AT.to_string());
        }
        if sprint.review_held_at.is_some() {
            sprint.review_held_at = Some(FIXED_AT.to_string());
        }
        if sprint.retro_held_at.is_some() {
            sprint.retro_held_at = Some(FIXED_AT.to_string());
        }
    };
    if let Some(sprint) = &mut app.view.sprint {
        fix_sprint(sprint);
    }
    for sprint in &mut app.view.sprints {
        fix_sprint(sprint);
    }
    let ids: BTreeSet<i64> = app
        .view
        .items
        .iter()
        .map(|item| item.id)
        .chain(app.view.events.keys().copied())
        .collect();
    for id in ids {
        let mut events = app.store.events_for_item(id).expect("events");
        for event in &mut events {
            event.at = FIXED_AT.to_string();
        }
        app.view.events.insert(id, events);
    }
    app
}

/// Click on every hint of the board that `open` opens, and compare that with the key. Returns what
/// the hints are about.
fn every_hint(open: impl Fn() -> App) -> BTreeSet<String> {
    let open = || at_a_fixed_moment(open());
    let first = open();
    let hints = hints_on(&first, WIDE);
    for (locale_is_chinese, width) in [(false, 300), (false, 80), (false, 40), (true, 300)]
        .into_iter()
        .chain([(true, 80), (true, 40)])
    {
        let check = || assert_hints_are_hit(&first, Rect { width, ..WIDE }, NEVER);
        if locale_is_chinese {
            in_chinese(check);
        } else {
            check();
        }
    }
    // To open a board takes a while, so one of them is for the clicks and one for the keys, as long
    // as both still have the hint.
    let mut both: Option<[App; 2]> = None;
    for hint in &hints {
        let Some(Target::Key(code, modifiers)) = hint.targets().first().copied() else {
            continue;
        };
        let before = both.take();
        let before = before.filter(|[clicked, _]| hints_on(clicked, WIDE).contains(hint));
        let [mut clicked, mut pressed] = before.unwrap_or_else(|| [open(), open()]);
        let now = Instant::now();
        let before = outcome(&clicked);
        let reacts = tap(&mut clicked, hint.middle(), now);
        if NEVER.contains(&hint.does.as_str()) {
            assert!(!reacts && outcome(&clicked) == before, "{hint:?}");
            continue;
        }
        assert!(reacts, "{hint:?}");
        assert_eq!(for_the_editor(&clicked), None, "{hint:?}");
        // A second tap right after that is not another key.
        let after = outcome(&clicked);
        let soon = now + Duration::from_millis(200);
        assert!(!tap(&mut clicked, hint.middle(), soon), "{hint:?}");
        assert_eq!(outcome(&clicked), after, "{hint:?}");

        pressed.handle_key(code, modifiers);
        if clicked.view.active_modal() == Some(Modal::ClickQuestion) {
            let asks = ["Archive", "Restore", "Tosprint", "Tobacklog", "Edit"];
            assert!(asks.contains(&hint.does.as_str()), "{hint:?}");
            press(&mut clicked, KeyCode::Char('y'));
        }
        assert_eq!(outcome(&clicked), outcome(&pressed), "{hint:?}");
        both = Some([clicked, pressed].map(close_all));
    }
    hints.into_iter().map(|hint| hint.does).collect()
}

/// The names of the hints, as the screen has them without blanks.
fn names(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| name.replace(' ', "")).collect()
}

const ON_EVERY_ITEM: &[&str] = &[
    "Full details",
    "Details",
    "New",
    "Filter",
    "Navigate",
    "Reload",
    "Expand",
    "Help",
    "Quit",
];

#[test]
fn a_click_on_each_hint_for_an_item_to_be_started_is_its_key() {
    for (status, own) in [
        (Status::Backlog, &["Move", "Edit", "Dependencies"][..]),
        (Status::Ready, &["Start", "Move", "Edit", "Dependencies"]),
        (Status::Cancelled, &["Move"]),
    ] {
        let seen = every_hint(|| with_item(status));
        assert_eq!(seen, names(&[own, ON_EVERY_ITEM].concat()), "{status:?}");
    }
}

#[test]
fn a_click_on_each_hint_for_an_item_at_work_is_its_key() {
    for (status, own) in [
        (
            Status::InProgress,
            &["Changes", "Focus", "Prompt", "Move", "Block"][..],
        ),
        (
            Status::Blocked,
            &["Focus", "Unblock", "Prompt", "Changes", "Move"],
        ),
    ] {
        let seen = every_hint(|| with_item(status));
        assert_eq!(seen, names(&[own, ON_EVERY_ITEM].concat()), "{status:?}");
    }
}

#[test]
fn a_click_on_each_hint_for_an_item_to_be_accepted_is_its_key() {
    let own = [
        "Changes",
        "Rework",
        "Agent review",
        "Accept",
        "Focus",
        "Prompt",
        "Move",
    ];
    let seen = every_hint(|| with_item(Status::Review));
    assert_eq!(seen, names(&[&own, ON_EVERY_ITEM].concat()));
    let seen = every_hint(|| with_item(Status::Done));
    assert_eq!(seen, names(&[&["Changes", "Move"], ON_EVERY_ITEM].concat()));
}

#[test]
fn a_click_on_each_hint_for_marked_items_is_its_key() {
    let all = every_hint(|| marked(Status::Ready));
    for hint in names(&["Start", "Move", "To sprint", "Archive", "Clear marks"]) {
        assert!(all.contains(&hint), "{hint}: {all:?}");
    }
}

#[test]
fn a_click_on_each_hint_for_marked_items_of_the_sprint_is_its_key() {
    assert!(every_hint(marked_in_the_sprint).contains("Tobacklog"));
}

#[test]
fn a_click_on_each_hint_for_marked_items_in_the_archive_is_its_key() {
    assert!(every_hint(marked_in_the_archive).contains("Restore"));
}

/// The key for the archive asks about these.
#[test]
fn a_click_on_each_hint_for_marked_items_at_work_is_its_key() {
    assert!(every_hint(|| marked(Status::Review)).contains("Archive"));
}

#[test]
fn a_click_on_each_hint_without_an_item_is_its_key() {
    let expected = [
        "New", "Filter", "Navigate", "Reload", "Expand", "Help", "Quit",
    ];
    assert_eq!(every_hint(test_app), names(&expected));
}

#[test]
fn a_click_on_the_hint_for_the_machines_is_its_key() {
    assert!(every_hint(with_machines).contains("Machines"));
}

#[test]
fn a_click_on_each_hint_for_what_waits_for_the_human_is_its_key() {
    let all = every_hint(with_everything_else);
    for hint in names(&["Your turn", "Follow-ups", "Boards"]) {
        assert!(all.contains(&hint), "{hint}: {all:?}");
    }
}

#[test]
fn a_click_on_each_hint_while_a_filter_is_typed_is_its_key() {
    assert_eq!(
        every_hint(|| filtered(true)),
        names(&["Clear filter", "End input"])
    );
}

#[test]
fn a_click_on_the_hint_that_clears_the_filter_is_its_key() {
    assert!(every_hint(|| filtered(false)).contains("Clearfilter"));
}

#[test]
fn a_click_on_the_hint_that_restores_the_columns_is_its_key() {
    assert!(every_hint(expanded).contains("Restorecolumns"));
}

#[test]
fn a_click_on_the_hint_that_leaves_a_closed_sprint_is_its_key() {
    assert!(every_hint(closed_sprint).contains("Backtocurrentwork"));
}

/// What was typed stays as the filter.
#[test]
fn a_click_ends_the_input_of_a_filter_and_keeps_it() {
    let mut app = filtered(true);
    let hints = hints_on(&app, WIDE);
    let end = hints.iter().find(|hint| hint.does == "Endinput");
    assert!(tap(
        &mut app,
        end.expect("the hint").middle(),
        Instant::now()
    ));
    assert!(!app.view.filter_mode);
    assert_eq!(app.view.filter, "work");
}

#[test]
fn a_click_is_the_key_that_the_human_has_chosen() {
    let keys = [
        ("start", "x"),
        ("move", "y"),
        ("help", "~"),
        ("toggle_expand", "E"),
        ("mark", "1"),
        ("quit", "0"),
        ("reload", "Q"),
        ("edit", "m"),
    ];
    let keys = keys.map(|(name, key)| (name.to_string(), key.to_string()));
    let open = |mark: bool| {
        let mut app = with_item(Status::Ready);
        app.view.keymap = Keymap::from_config(&keys.clone().into());
        if mark {
            press(&mut app, KeyCode::Char('1'));
            assert_eq!(app.view.marked.len(), 1);
        }
        app
    };
    every_hint(|| open(false));
    every_hint(|| open(true));
    let hints = hints_on(&open(true), WIDE);
    let leave = hints.last().expect("a hint");
    assert_eq!(
        (leave.keys.as_str(), leave.does.as_str()),
        ("0", "Clearmarks")
    );
    for (does, modal) in [
        ("Start", Modal::StartForm),
        ("Move", Modal::MovePicker),
        ("Help", Modal::Help),
    ] {
        let mut app = open(false);
        let hints = hints_on(&app, WIDE);
        let hint = hints.iter().find(|hint| hint.does == does);
        let hint = hint.expect("the hint");
        assert!(["x", "y", "~"].contains(&hint.keys.as_str()), "{hint:?}");
        tap(&mut app, hint.middle(), Instant::now());
        assert_eq!(app.view.active_modal(), Some(modal));
    }

    // Without a key, the last hint is the one that always works.
    let keys = [("expand", "q"), ("toggle_expand", "q")];
    let keys = keys.map(|(name, key)| (name.to_string(), key.to_string()));
    let mut app = with_item(Status::Ready);
    press(&mut app, KeyCode::Char(' '));
    app.view.keymap = Keymap::from_config(&keys.into());
    let hints = hints_on(&app, WIDE);
    assert_eq!(hints.last().expect("a hint").does, "Clearmarks");
    tap(
        &mut app,
        hints.last().expect("a hint").middle(),
        Instant::now(),
    );
    assert!(app.view.marked.is_empty() && !app.should_quit);
}

/// Something else has cleared the marks since the last frame, and now the key quits.
#[test]
fn a_click_never_quits() {
    let mut app = marked(Status::Ready);
    let hints = hints_on(&app, WIDE);
    let leave = hints.last().expect("a hint");
    assert_eq!(leave.does, "Clearmarks");
    app.view.marked.clear();
    let Some(Target::Key(code, modifiers)) = leave.targets().first().copied() else {
        panic!("{leave:?}");
    };
    app.click_key(code, modifiers);
    assert!(!app.should_quit);
    press(&mut app, KeyCode::Char('q'));
    assert!(app.should_quit, "the keyboard still does");
}
