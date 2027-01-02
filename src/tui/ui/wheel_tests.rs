//! The wheel in every overlay: it scrolls a text or a list, and does nothing to the rest.

use std::time::{Duration, Instant};

use crossterm::event::MouseEventKind::{self, ScrollDown, ScrollLeft, ScrollRight, ScrollUp};
use crossterm::event::{KeyCode, KeyModifiers};

use super::modal_hints::tests::{MODALS, opened};
use super::selection_tests::selection_lists;
use super::test_support::*;
use super::{draw, status_text};
use crate::tui::app::test_support::{test_app, turn_wheel};
use crate::tui::app::{App, BoardView, Modal};

const EVERY_WAY: [MouseEventKind; 4] = [ScrollUp, ScrollDown, ScrollLeft, ScrollRight];

/// What an overlay has for the wheel.
#[derive(Debug, PartialEq)]
pub(super) enum Content {
    /// It is scrolled down by so many lines.
    Text(u16),
    /// The selected row and the number of rows.
    List(usize, usize),
    /// Fields, a question or a chart.
    Nothing,
}

use Content::{List, Nothing, Text};

pub(super) fn content(view: &BoardView, modal: Modal) -> Content {
    match modal {
        Modal::More => {
            let (row, rows) = view.lines_of_more().unwrap();
            List(row, rows)
        }
        Modal::TextBox => Text(view.text_box.as_ref().unwrap().top()),
        Modal::PlannerPreview => Text(view.planner_preview.as_ref().unwrap().scroll.get()),
        Modal::Planner => Text(view.planner.scroll_back.get()),
        Modal::Help => Text(view.help_scroll.get()),
        Modal::SprintReview => Text(view.sprint_review.as_ref().unwrap().scroll.get()),
        Modal::Retro => Text(view.retro.as_ref().unwrap().scroll.get()),
        Modal::Standup => Text(view.standup.as_ref().unwrap().scroll.get()),
        Modal::ItemDetail => Text(view.item_detail.as_ref().unwrap().scroll.get()),
        Modal::PendingDone => Text(view.done_scroll.get()),
        Modal::PromptPreview => Text(view.prompt_preview.as_ref().unwrap().scroll.get()),
        Modal::Flow => Text(view.flow.as_ref().unwrap().scroll.get()),
        Modal::Away => Text(view.away.as_ref().unwrap().scroll.get()),
        Modal::EditConflict => Text(view.conflict.as_ref().unwrap().scroll.get()),
        Modal::ReworkForm => Text(view.rework_form.as_ref().unwrap().scroll.get()),
        Modal::Push => Text(view.push_dialog.as_ref().unwrap().scroll.get()),
        Modal::FollowUps => List(
            view.selected_follow_up().unwrap(),
            view.listed_follow_ups().len(),
        ),
        Modal::BatchMove => {
            let picker = view.batch_move.as_ref().unwrap();
            List(picker.selected, picker.options.len())
        }
        Modal::MovePicker => {
            let picker = view.move_picker.as_ref().unwrap();
            List(picker.selected, picker.options.len())
        }
        Modal::Dependencies => {
            let picker = view.dependency_picker.as_ref().unwrap();
            List(picker.selected, picker.shown().len())
        }
        Modal::Machines => {
            let picker = view.machine_picker.as_ref().unwrap();
            List(picker.selected, picker.choices().len())
        }
        Modal::Dropdown => {
            let dropdown = view.dropdown.as_ref().unwrap();
            List(dropdown.selected, dropdown.options.len())
        }
        Modal::SprintHistory => {
            let views = view.sprint_views();
            let selected = view.sprint_history.as_ref().unwrap().selected;
            let row = views.iter().position(|view| *view == selected);
            List(row.unwrap(), views.len())
        }
        Modal::Boards => {
            let selected = view.selected_board().unwrap().id();
            let row = view.boards.iter().position(|it| it.id() == selected);
            List(row.unwrap(), view.boards.len())
        }
        Modal::ClickQuestion
        | Modal::Burndown
        | Modal::Cfd
        | Modal::Swimlane
        | Modal::Round
        | Modal::PendingArchive
        | Modal::PendingUnplan
        | Modal::PendingUnlink
        | Modal::TakeBack
        | Modal::StartForm
        | Modal::LinkForm
        | Modal::PromptForm
        | Modal::NoteForm
        | Modal::RenameForm
        | Modal::NewItem
        | Modal::MachineForm
        | Modal::SprintForm
        | Modal::SprintEditForm
        | Modal::PendingCloseSprint
        | Modal::EventPrompt
        | Modal::Deleted => Nothing,
    }
}

/// `modal` is open, and an action before it has left a result.
fn app_with(modal: Modal) -> App {
    let mut app = test_app();
    app.view = opened(modal);
    if modal == Modal::FollowUps {
        app.view.follow_ups = (1..=3).map(|id| follow_up(id, "S-1", "上传")).collect();
    }
    app.view.info(status_text!("no item selected"));
    app
}

fn press(app: &mut App, code: KeyCode) {
    app.handle_key(code, KeyModifiers::NONE);
}

/// The pointer does not matter while an overlay is open.
fn wheel(app: &mut App, kind: MouseEventKind, at: Instant) -> bool {
    turn_wheel(app, kind, (3, 10), at)
}

fn state(app: &App) -> String {
    format!("{:?}", app.view)
}

#[test]
fn one_event_scrolls_a_text_by_one_line() {
    let now = Instant::now();
    for modal in MODALS {
        let mut app = app_with(modal);
        if !matches!(content(&app.view, modal), Text(_)) {
            continue;
        }
        app.view.asks_to_discard = true;
        // Only this one counts from the bottom.
        let (further, back) = match modal {
            Modal::Planner => (ScrollUp, ScrollDown),
            _ => (ScrollDown, ScrollUp),
        };
        for (kind, changed, lines) in [
            (back, false, 0),
            (further, true, 1),
            (further, true, 2),
            (ScrollLeft, false, 2),
            (ScrollRight, false, 2),
            (further, true, 3),
            (back, true, 2),
        ] {
            assert_eq!(wheel(&mut app, kind, now), changed, "{modal:?} {kind:?}");
            assert_eq!(content(&app.view, modal), Text(lines), "{modal:?} {kind:?}");
        }
        assert!(app.view.asks_to_discard, "{modal:?}");
        assert_eq!(app.view.status, "no item selected", "{modal:?}");
    }
}

#[test]
fn a_text_is_not_drawn_again_once_it_is_at_its_end() {
    let now = Instant::now();
    for modal in MODALS {
        let mut app = app_with(modal);
        if !matches!(content(&app.view, modal), Text(_)) {
            continue;
        }
        let further = match modal {
            Modal::Planner => ScrollUp,
            _ => ScrollDown,
        };
        // Drawing brings back what went past the end. The first event there cannot know
        // yet that it does.
        let mut end = content(&app.view, modal);
        while wheel(&mut app, further, now) {
            screen_cells(80, 24, |frame| draw(frame, &app.view));
            let reached = content(&app.view, modal);
            if reached == end {
                break;
            }
            end = reached;
        }
        for _ in 0..3 {
            assert!(!wheel(&mut app, further, now), "{modal:?}");
            assert_eq!(content(&app.view, modal), end, "{modal:?}");
        }
    }
}

#[test]
fn the_wheel_stops_at_the_ends_of_a_list_and_the_keys_go_around() {
    let mut now = Instant::now();
    for modal in MODALS {
        let mut app = app_with(modal);
        let List(0, rows) = content(&app.view, modal) else {
            continue;
        };
        assert!(rows > 1, "{modal:?}");
        let last = rows - 1;
        for (kind, from, to) in [(ScrollDown, 0, last), (ScrollUp, last, 0)] {
            for turn in 1..=rows + 1 {
                // As fast as cards.
                let changed = [0; 4].map(|_| wheel(&mut app, kind, now));
                let row = if from < to {
                    turn.min(last)
                } else {
                    last.saturating_sub(turn)
                };
                assert_eq!(content(&app.view, modal), List(row, rows), "{modal:?}");
                assert_eq!(changed, [turn <= last, false, false, false], "{modal:?}");
                now += Duration::from_millis(50);
            }
            assert_eq!(app.view.status, "no item selected", "{modal:?}");
        }

        // The keys never went around this one.
        if modal == Modal::FollowUps {
            continue;
        }
        for (key, row) in [(KeyCode::Up, last), (KeyCode::Down, 0)] {
            press(&mut app, key);
            assert_eq!(content(&app.view, modal), List(row, rows), "{modal:?}");
        }
    }
}

/// They are a list for the keys and for clicks, but the wheel is for the text around them.
#[test]
fn the_wheel_scrolls_the_text_of_a_retrospective_and_selects_none_of_its_actions() {
    let mut lists = selection_lists().into_iter();
    let mut list = lists.find(|list| list.modal == Modal::Retro).expect("it");
    list.select(2);
    let mut app = test_app();
    app.view = list.view;
    let draw = |app: &App| screen_cells(170, 40, |frame| draw(frame, &app.view));
    draw(&app);
    let Text(mut line) = content(&app.view, Modal::Retro) else {
        panic!("it has no text");
    };
    assert!(line > 3, "{line}");
    let now = Instant::now();
    // At the top of the text, over the actions, and outside of the overlay.
    for at in [(80, 5), (80, 30), (1, 1)] {
        for (kind, down) in [(ScrollUp, -1), (ScrollUp, -1), (ScrollDown, 1)] {
            assert!(turn_wheel(&mut app, kind, at, now), "{at:?} {kind:?}");
            draw(&app);
            line = line.saturating_add_signed(down);
            assert_eq!(content(&app.view, Modal::Retro), Text(line), "{at:?}");
            let retro = app.view.retro.as_ref().expect("the retrospective");
            assert_eq!(retro.selected_action, 2, "{at:?} {kind:?}");
        }
    }
}

#[test]
fn the_wheel_leaves_forms_questions_and_charts_alone() {
    let mut now = Instant::now();
    for modal in MODALS {
        let mut app = app_with(modal);
        if content(&app.view, modal) != Nothing {
            continue;
        }
        app.handle_paste("7");
        // Every field of the longest form has its turn.
        for _ in 0..12 {
            app.view.info(status_text!("no item selected"));
            app.view.asks_to_discard = true;
            let before = state(&app);
            for kind in EVERY_WAY {
                now += Duration::from_secs(1);
                assert!(!wheel(&mut app, kind, now), "{modal:?} {kind:?}");
                assert_eq!(state(&app), before, "{modal:?} {kind:?}");
            }
            press(&mut app, KeyCode::Tab);
            assert_eq!(app.view.active_modal(), Some(modal));
        }
    }
}

/// The wheel changes neither the text nor the field of the form that has a text to scroll.
#[test]
fn the_wheel_does_not_leave_the_field_of_the_reason() {
    let mut app = app_with(Modal::ReworkForm);
    for text in ["why\n", "how\n"] {
        app.handle_paste(text);
        let form = |app: &App| {
            let form = app.view.rework_form.as_ref().expect("the form");
            (form.field, form.text.clone())
        };
        let before = form(&app);
        for kind in EVERY_WAY {
            wheel(&mut app, kind, Instant::now());
            assert_eq!(form(&app), before, "{kind:?}");
        }
        press(&mut app, KeyCode::Tab);
    }
}

#[test]
fn the_message_in_a_list_stays_as_well() {
    let now = Instant::now();
    let mut app = app_with(Modal::FollowUps);
    let list = app.view.follow_up_list.as_mut().expect("the list");
    list.message = Some(status_text!("#{} dismissed", 1));
    assert!(wheel(&mut app, ScrollDown, now));
    let list = app.view.follow_up_list.as_ref().expect("the list");
    assert_eq!(list.message.as_deref(), Some("#1 dismissed"));

    let mut app = app_with(Modal::Dependencies);
    let picker = app.view.dependency_picker.as_mut().expect("the list");
    picker.message = Some((status_text!("#{} dismissed", 1), false));
    assert!(wheel(&mut app, ScrollDown, now));
    let picker = app.view.dependency_picker.as_ref().expect("the list");
    assert!(picker.message.is_some());
}

#[test]
fn the_flow_window_scrolls_to_the_last_machine_by_keys_and_by_the_wheel() {
    use crate::service::flow::{
        FlowMachine, FlowReport, FlowStageStats, FlowSummary, MergeCapacity,
    };
    use crate::tui::app::FlowView;

    let stats = |minutes: i64| FlowStageStats {
        count: 1,
        median_minutes: Some(minutes),
        average_minutes: Some(minutes),
        longest_minutes: Some(minutes),
        longest_key: Some("S-1".to_string()),
    };
    let machines: Vec<FlowMachine> = (1..=6)
        .map(|index| FlowMachine {
            machine: Some(format!("machine-{index}")),
            machine_alias: None,
            summary: FlowSummary {
                completed: 1,
                development: stats(30),
                review: stats(20),
                merge: stats(10),
                total: stats(60),
            },
        })
        .collect();
    let flow = || FlowView {
        sprint: burndown_sprint(),
        report: FlowReport {
            items: Vec::new(),
            summary: FlowSummary::default(),
            machines: machines.clone(),
            merge_capacity: MergeCapacity::default(),
        },
        scroll: Default::default(),
    };
    let shown = |app: &App| {
        let rows = screen_cells(80, 16, |frame| draw(frame, &app.view));
        rows.iter()
            .map(|row| row.concat())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let last_machine = "Machine: machine-6";

    // The keys reach the last machine in a short window.
    let mut app = test_app();
    app.view.flow = Some(flow());
    let top = shown(&app);
    assert!(!top.contains(last_machine), "{top}");
    let mut reached = false;
    for _ in 0..50 {
        press(&mut app, KeyCode::Down);
        if shown(&app).contains(last_machine) {
            reached = true;
            break;
        }
    }
    assert!(reached, "the keys did not reach the last machine");
    let bottom = shown(&app);
    assert!(!bottom.contains("Machine: machine-1"), "{bottom}");

    // The wheel, as a touchpad or touch screen sends it, does too.
    let mut app = test_app();
    app.view.flow = Some(flow());
    let now = Instant::now();
    let mut reached = false;
    for step in 0..200 {
        let at = now + Duration::from_millis(step * 10);
        turn_wheel(&mut app, ScrollDown, (3, 10), at);
        if shown(&app).contains(last_machine) {
            reached = true;
            break;
        }
    }
    assert!(reached, "the wheel did not reach the last machine");
    let bottom = shown(&app);
    assert!(!bottom.contains("Machine: machine-1"), "{bottom}");
}
