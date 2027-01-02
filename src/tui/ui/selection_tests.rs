//! The selected entry in every list of an overlay: highlighted from one border to the
//! other in all of its lines, like a card on the board, and nothing else is.

use std::cell::Cell;

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier};

use super::modal_hints::tests::{MODALS, opened};
use super::test_support::*;
use super::theme::{accent, cyan, gray, hint_key, in_every_theme, muted_text, on_accent, yellow};
use super::{draw_modal, tr};
use crate::domain::{FollowUp, Item, Sprint, Status};
use crate::service::retro::ProposedAction;
use crate::tui::app::{
    BoardList, BoardView, DependencyPicker, Dropdown, DropdownTarget, MachinePicker, Modal,
    ReworkField, SpawnKind, SprintView,
};

/// One for each entry of a list. They take two columns each.
pub(super) const NAMES: [&str; 6] = ["甲", "乙", "丙", "丁", "戊", "己"];

/// An overlay with a list. The first entry has text in every colour that the list knows.
pub(super) struct SelectionList {
    pub modal: Modal,
    pub view: BoardView,
    /// For each entry a text that is in all of its rows, and in no other row.
    pub texts: Vec<String>,
    /// The colours in the first entry, besides that of all text.
    colors: Vec<fn() -> Color>,
}

impl SelectionList {
    pub(super) fn select(&mut self, index: usize) {
        select_entry(&mut self.view, self.modal, index);
    }

    fn scroll(&self) -> Option<&Cell<u16>> {
        list_scroll(&self.view, self.modal)
    }

    /// Only the overlay: the board below it has a selected card.
    fn drawn(&self, screen: Rect) -> Buffer {
        drawn(&self.view, self.modal, screen)
    }
}

pub(super) fn select_entry(view: &mut BoardView, modal: Modal, index: usize) {
    match modal {
        Modal::More => view.select_line_of_more(index).unwrap(),
        Modal::MovePicker => view.move_picker.as_mut().unwrap().selected = index,
        Modal::BatchMove => view.batch_move.as_mut().unwrap().selected = index,
        Modal::Boards => view.board_list.as_mut().unwrap().selected = view.boards[index].id(),
        Modal::SprintHistory => {
            let selected = view.sprint_views()[index];
            view.sprint_history.as_mut().unwrap().selected = selected;
        }
        Modal::Dependencies => view.dependency_picker.as_mut().unwrap().selected = index,
        Modal::Machines => view.machine_picker.as_mut().unwrap().selected = index,
        Modal::Dropdown => view.dropdown.as_mut().unwrap().selected = index,
        Modal::FollowUps => {
            let list = view.follow_up_list.as_mut().unwrap();
            list.selected = view.follow_ups[index].id;
            list.show_selected.set(true);
        }
        Modal::Retro => {
            let retro = view.retro.as_mut().unwrap();
            retro.selected_action = index;
            retro.show_action.set(true);
        }
        other => panic!("{other:?} has no list"),
    }
}

/// How far down a list is scrolled, if that does not depend on the selected entry alone: its
/// entries are part of a text, and the first and the last one on the screen can be cut off.
pub(super) fn list_scroll(view: &BoardView, modal: Modal) -> Option<&Cell<u16>> {
    match modal {
        Modal::FollowUps => view.follow_up_list.as_ref().map(|list| &list.scroll),
        Modal::Retro => view.retro.as_ref().map(|retro| &retro.scroll),
        _ => None,
    }
}

pub(super) fn drawn(view: &BoardView, modal: Modal, screen: Rect) -> Buffer {
    frame_buffer(screen, |frame| {
        draw_modal(frame, view, modal, screen);
    })
}

/// Every overlay that has a list to choose from.
pub(super) fn selection_lists() -> Vec<SelectionList> {
    let names = || NAMES.map(str::to_string).to_vec();
    let list = |modal, texts, colors: &[fn() -> Color], fill: &dyn Fn(&mut BoardView)| {
        let mut view = opened(modal);
        fill(&mut view);
        SelectionList {
            modal,
            view,
            texts,
            colors: colors.to_vec(),
        }
    };
    let ids = || 1..=NAMES.len() as i64;

    let statuses = [
        Status::Ready,
        Status::InProgress,
        Status::Blocked,
        Status::Cancelled,
    ];
    let labels = || statuses.map(|status| tr(status.label()).to_string());
    let hints = [
        "Start",
        "Move",
        "Edit",
        "Dependencies",
        "Full details",
        "Details",
        "New",
        "Filter",
        "Reload",
        "Expand",
        "Help",
    ];
    vec![
        list(
            Modal::More,
            hints.map(str::to_string).to_vec(),
            &[hint_key],
            &|_| {},
        ),
        list(Modal::MovePicker, labels().to_vec(), &[], &|view| {
            view.move_picker.as_mut().unwrap().options = statuses.to_vec();
        }),
        list(Modal::BatchMove, labels().to_vec(), &[], &|view| {
            view.batch_move.as_mut().unwrap().options = statuses.to_vec();
        }),
        list(Modal::Boards, names(), &[yellow, gray], &|view| {
            let boards = ids().zip(NAMES).map(|(id, name)| {
                let mut board = listed_board(id, name);
                let (sprint, _) = board.overview.sprint.as_mut().expect("a sprint");
                sprint.name = name.to_string();
                board
            });
            view.boards = boards.collect();
            view.boards[0].overview.your_turns = ["S-1".to_string()].into();
            let starting = ("S-9".to_string(), SpawnKind::Start.into());
            view.boards[0].pending.extend([starting]);
            view.board_list = Some(BoardList { selected: 1 });
        }),
        list(
            Modal::SprintHistory,
            [vec!["Current".to_string(), "All".to_string()], names()].concat(),
            &[],
            &|view| {
                let sprints = ids().zip(NAMES).map(|(id, name)| Sprint {
                    id,
                    name: name.to_string(),
                    ..burndown_sprint()
                });
                view.sprints = sprints.collect();
                view.sprint_history.as_mut().unwrap().selected = SprintView::CurrentWork;
            },
        ),
        list(Modal::Dependencies, names(), &[cyan], &|view| {
            let items = ids().zip(NAMES).map(|(id, name)| Item {
                id: id + 1,
                key: format!("S-{}", id + 1),
                title: name.repeat(60),
                ..view.items[0].clone()
            });
            let picker = DependencyPicker::new(&view.items[0], items.collect());
            view.dependency_picker = Some(picker);
            view.dependencies.insert(view.items[0].id, vec![2, 4]);
        }),
        list(
            Modal::Machines,
            [names(), vec!["cancel the assignment".to_string()]].concat(),
            &[muted_text],
            &|view| {
                let known = names().into_iter().collect();
                let current = [NAMES[0].to_string()].into();
                let picker = MachinePicker::new(vec!["S-1".to_string()], known, current);
                view.machine_picker = Some(picker);
                // In the order of `NAMES`.
                view.machine_picker.as_mut().unwrap().known = names();
            },
        ),
        list(Modal::Dropdown, names(), &[cyan], &|view| {
            view.dropdown = Some(Dropdown {
                target: DropdownTarget::AgentKind,
                title: "Agent",
                options: names(),
                selected: 0,
                current: 0,
            });
        }),
        list(Modal::FollowUps, names(), &[muted_text], &|view| {
            let follow_ups = ids().zip(NAMES).map(|(id, name)| FollowUp {
                agent: Some(name.to_string()),
                item_title: name.repeat(100),
                ..follow_up(id, "S-1", &name.repeat(180))
            });
            view.follow_ups = follow_ups.collect();
        }),
        list(Modal::Retro, names(), &[], &|view| {
            let actions = NAMES.map(|name| ProposedAction {
                text: name.repeat(240),
                selected: name == NAMES[0],
            });
            view.retro.as_mut().unwrap().work.notes.actions = actions.to_vec();
        }),
    ]
}

/// The area inside the frame of the only overlay.
pub(super) fn inside_frame(buffer: &Buffer) -> Rect {
    let corner = |symbol: &str| {
        let mut positions = buffer.area.positions();
        let at = positions.find(|at| buffer[*at].symbol() == symbol);
        at.unwrap_or_else(|| panic!("no {symbol}"))
    };
    let (first, last) = (corner("╭"), corner("╯"));
    let (width, height) = (last.x - first.x - 1, last.y - first.y - 1);
    Rect::new(first.x + 1, first.y + 1, width, height)
}

/// The rows of the entry with `text`, from one border of the frame to the other.
pub(super) fn entry(buffer: &Buffer, text: &str) -> Vec<Rect> {
    let has_text = |row: &Rect| {
        let symbols = row.positions().map(|at| buffer[at].symbol());
        symbols.collect::<String>().contains(text)
    };
    inside_frame(buffer).rows().filter(has_text).collect()
}

fn cells(rows: &[Rect]) -> Vec<Position> {
    rows.iter().copied().flat_map(Rect::positions).collect()
}

#[test]
fn the_selected_entry_is_highlighted_from_border_to_border() {
    in_every_theme(|theme| {
        for mut list in selection_lists() {
            for (width, height) in [(80, 10), (80, 24), (120, 40), (200, 100)] {
                for index in 0..list.texts.len() {
                    list.select(index);
                    let buffer = list.drawn(Rect::new(0, 0, width, height));
                    let expected = cells(&entry(&buffer, &list.texts[index]));
                    let modal = list.modal;
                    let case = format!("{theme}, {modal:?}, {width}x{height}, entry {index}");
                    assert!(!expected.is_empty(), "{case}");
                    assert_eq!(highlighted_cells(&buffer), expected, "{case}");
                }
            }
        }
    });
}

/// Entries of several lines, in all the ways in which scrolling can cut them off.
#[test]
fn the_highlight_of_an_entry_that_is_cut_off_stays_inside() {
    let screen = Rect::new(0, 0, 80, 14);
    let mut scrolling = 0;
    for mut list in selection_lists() {
        list.select(2);
        if list.scroll().is_none() {
            continue;
        }
        scrolling += 1;
        // Afterwards the entry is no longer brought into view.
        list.drawn(screen);
        in_every_theme(|theme| {
            let mut heights = Vec::new();
            for offset in 0.. {
                let scroll = list.scroll().unwrap();
                scroll.set(offset);
                let buffer = list.drawn(screen);
                if scroll.get() < offset {
                    break;
                }
                let rows = entry(&buffer, &list.texts[2]);
                heights.push(rows.len());
                let case = format!("{theme}, {:?} from line {offset}", list.modal);
                assert_eq!(highlighted_cells(&buffer), cells(&rows), "{case}");
            }
            // Out of sight below, coming in, and out of sight above.
            let all = heights.iter().max().copied().unwrap();
            assert!(all > 2, "{heights:?}");
            assert_eq!((heights[0], heights[heights.len() - 1]), (0, 0));
            assert!((1..all).all(|part| heights.contains(&part)), "{heights:?}");
        });
    }
    assert_eq!(scrolling, 2);
}

/// Check that the entry at `rows` is the only one with the marker, and that its first
/// line is bold.
fn assert_marked(buffer: &Buffer, rows: &[Rect], case: &str) {
    let is_marker = |at: &Position| buffer[*at].symbol() == "▸";
    let inside = inside_frame(buffer);
    let markers: Vec<_> = inside.positions().filter(is_marker).collect();
    assert_eq!(markers, [rows[0].as_position()], "{case}");
    let title = rows[0].positions().map(|at| &buffer[at]);
    let mut title = title.filter(|cell| !cell.symbol().trim().is_empty());
    let is_bold = title.all(|cell| cell.modifier.contains(Modifier::BOLD));
    assert!(is_bold, "{case}");
}

#[test]
fn choosing_another_entry_moves_only_the_marker_and_the_highlight() {
    // Nothing has to scroll.
    let screen = Rect::new(0, 0, 120, 120);
    let bare = |symbol: &str| symbol.replace('▸', " ");
    in_every_theme(|theme| {
        for mut list in selection_lists() {
            let case = format!("{theme}, {:?}", list.modal);
            list.select(0);
            let first = list.drawn(screen);
            let first_rows = entry(&first, &list.texts[0]);
            assert_marked(&first, &first_rows, &case);
            for color in &list.colors {
                let mut cells = first_rows.iter().copied().flat_map(Rect::positions);
                assert!(cells.any(|at| first[at].fg == color()), "{case}");
            }
            for index in 1..list.texts.len() {
                list.select(index);
                let other = list.drawn(screen);
                let other_rows = entry(&other, &list.texts[index]);
                assert_marked(&other, &other_rows, &case);
                for row in inside_frame(&first).rows() {
                    let was_selected = first_rows.contains(&row) || other_rows.contains(&row);
                    for at in row.positions() {
                        let (one, two) = (&first[at], &other[at]);
                        if was_selected {
                            let (before, after) = (bare(one.symbol()), bare(two.symbol()));
                            assert_eq!(before, after, "{case}, entry {index}, {at}");
                            assert_eq!(one.fg, two.fg, "{case}, entry {index}, {at}");
                        } else {
                            assert_eq!(one, two, "{case}, entry {index}, {at}");
                        }
                    }
                }
            }
        }
    });
}

#[test]
fn nothing_is_highlighted_in_a_list_without_entries() {
    let empty = |modal: Modal, change: &dyn Fn(&mut BoardView)| {
        let mut view = opened(modal);
        change(&mut view);
        in_every_theme(|theme| {
            let buffer = drawn(&view, modal, Rect::new(0, 0, 80, 24));
            assert_eq!(highlighted_cells(&buffer), [], "{theme}, {modal:?}");
        });
    };
    empty(Modal::MovePicker, &|view| {
        view.move_picker.as_mut().unwrap().options.clear();
    });
    empty(Modal::BatchMove, &|view| {
        view.batch_move.as_mut().unwrap().options.clear();
    });
    empty(Modal::Boards, &|view| view.boards.clear());
    empty(Modal::Dropdown, &|view| {
        view.dropdown.as_mut().unwrap().options.clear();
    });
    empty(Modal::Dependencies, &|view| {
        view.dependency_picker.as_mut().unwrap().items.clear();
    });
    empty(Modal::Dependencies, &|view| {
        let picker = view.dependency_picker.as_mut().unwrap();
        picker.filter = "nowhere".to_string();
        assert!(picker.shown().is_empty() && !picker.items.is_empty());
    });
    empty(Modal::Machines, &|view| {
        let picker = view.machine_picker.as_mut().unwrap();
        picker.input = "Nowhere".to_string();
        assert!(picker.choices().is_empty() && !picker.known.is_empty());
    });
    empty(Modal::FollowUps, &|view| view.follow_ups.clear());
    empty(Modal::Retro, &|view| {
        let notes = &view.retro.as_ref().unwrap().work.notes;
        assert!(notes.actions.is_empty());
    });
}

/// The field or button that the keys are for looks as it always did, and no overlay
/// without a list has the background of a selected entry.
#[test]
fn the_fields_and_buttons_of_forms_are_not_highlighted_as_entries() {
    let lists: Vec<Modal> = selection_lists().iter().map(|list| list.modal).collect();
    let forms = [
        Modal::StartForm,
        Modal::LinkForm,
        Modal::ReworkForm,
        Modal::NewItem,
        Modal::MachineForm,
        Modal::SprintForm,
        Modal::SprintEditForm,
        Modal::Push,
    ];
    in_every_theme(|theme| {
        for modal in MODALS {
            if lists.contains(&modal) {
                continue;
            }
            let mut view = opened(modal);
            if let Some(form) = &mut view.rework_form {
                // It opens in the text, which has no background.
                form.field = ReworkField::Send;
            }
            let buffer = drawn(&view, modal, Rect::new(0, 0, 100, 30));
            assert_eq!(highlighted_cells(&buffer), [], "{theme}, {modal:?}");
            let mut active = buffer.content().iter().filter(|cell| cell.bg == accent());
            let is_active = active.any(|cell| cell.fg == on_accent());
            assert_eq!(is_active, forms.contains(&modal), "{theme}, {modal:?}");
        }
    });
}
