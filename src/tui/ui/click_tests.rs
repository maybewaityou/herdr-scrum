//! Clicks in every overlay: one selects an entry or a field, two do what Enter does there,
//! and nothing else on the screen reacts.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::buffer::Buffer;
use ratatui::layout::{Margin, Position, Rect};

use super::language_tests::quiet_retro;
use super::modal_hints::tests::{MODALS, open, opened};
use super::selection_tests::{
    NAMES, drawn, entry, inside_frame, list_scroll, select_entry, selection_lists,
};
use super::test_support::*;
use super::wheel_tests::{Content, content};
use super::{draw, status_text};
use crate::service::retro::ProposedAction;
use crate::tui::app::test_support::{SCREEN, click_on, for_the_editor, test_app, turn_wheel};
use crate::tui::app::{App, BoardView, Modal, Target};

/// Not high enough for all entries of the longer lists.
const LOW: Rect = Rect::new(0, 0, 80, 8);

/// The board below an overlay, and a hand on the mouse.
struct Desk {
    app: App,
    modal: Modal,
    screen: Rect,
    now: Instant,
}

impl Desk {
    fn new(modal: Modal, view: BoardView, screen: Rect) -> Self {
        let mut app = test_app();
        app.view = view;
        let now = Instant::now();
        Self {
            app,
            modal,
            screen,
            now,
        }
    }

    /// The first of two clicks, or one that has nothing to do with those before it.
    fn click(&mut self, at: Position) -> bool {
        self.now += Duration::from_secs(1);
        click_on(&mut self.app, self.screen, at.into(), self.now)
    }

    /// The second one of a double click.
    fn click_again(&mut self, at: Position) -> bool {
        self.now += Duration::from_millis(200);
        click_on(&mut self.app, self.screen, at.into(), self.now)
    }

    fn press(&mut self, code: KeyCode) {
        self.app.handle_key(code, KeyModifiers::NONE);
    }

    /// The overlay as it is on the screen, whose last line is the footer.
    fn overlay(&self) -> Buffer {
        let height = self.screen.height - 1;
        let area = Rect {
            height,
            ..self.screen
        };
        drawn(&self.app.view, self.modal, area)
    }

    /// How far down the list is scrolled, if it scrolls by lines. A click brings the whole
    /// entry into view then, even if that is the selected one.
    fn scroll(&self) -> Option<&Cell<u16>> {
        list_scroll(&self.app.view, self.modal)
    }

    /// Have all entries on a [`SCREEN`]: in the Retrospective, they are at the end of a text.
    fn show_all(&self) {
        if let Some(retro) = &self.app.view.retro {
            retro.show_action.set(false);
            retro.scroll.set(u16::MAX);
        }
    }

    /// The selected entry of the list.
    fn selected(&self) -> usize {
        // For the wheel, it is a text.
        if let Some(retro) = &self.app.view.retro {
            return retro.selected_action;
        }
        match content(&self.app.view, self.modal) {
            Content::List(row, _) => row,
            other => panic!("{:?} has {other:?}", self.modal),
        }
    }

    /// Everything that a key or a click can bring about here: the screen, what is open,
    /// and what the board has to do before it draws again.
    fn outcome(&mut self) -> String {
        let Rect { width, height, .. } = self.screen;
        let cells = screen_cells(width, height, |frame| draw(frame, &self.app.view));
        let rows: Vec<String> = cells.iter().map(|row| row.concat()).collect();
        format!(
            "{}\n{:?} {:?} {:?} {} {}",
            rows.join("\n"),
            self.app.view.open_modals(),
            self.app.take_long_text_request(),
            self.app.take_edit_request(),
            self.app.reload_requested,
            self.app.should_quit,
        )
    }
}

/// Every list in which a click selects, with the text of each entry.
fn lists(screen: Rect, start: impl Fn(usize) -> usize) -> Vec<(Desk, Vec<String>)> {
    // There one click is enough, which `more_tests` has.
    let lists = selection_lists()
        .into_iter()
        .filter(|list| list.modal != Modal::More);
    let desks = lists.map(|mut list| {
        list.select(start(list.texts.len()));
        (Desk::new(list.modal, list.view, screen), list.texts)
    });
    desks.collect()
}

/// Every place in a list, with its first entry selected and its last one, so that it is
/// scrolled down as far as it goes.
#[test]
fn a_click_selects_the_entry_under_the_pointer_wherever_that_is() {
    let first: fn(usize) -> usize = |_| 0;
    let last: fn(usize) -> usize = |entries| entries - 1;
    for screen in [SCREEN, LOW] {
        let mut scrolled = 0;
        for start in [first, last] {
            for (mut desk, texts) in lists(screen, start) {
                let mut clicked = vec![0; texts.len()];
                let inside = inside_frame(&desk.overlay());
                for row in inside.rows() {
                    for x in [row.left(), row.left() + row.width / 2, row.right() - 1] {
                        let at = Position::new(x, row.y);
                        // The list of the Machines has buttons below it.
                        let target = desk.app.view.targets.borrow().at(at.x, at.y);
                        if matches!(target, Some(Target::Key(..))) {
                            continue;
                        }
                        // This one may have scrolled it.
                        let before = desk.overlay();
                        let rows_of = |text: &String| entry(&before, text);
                        let under = texts.iter().position(|text| rows_of(text).contains(&row));
                        let selected = desk.selected();
                        let changed = desk.click(at);
                        let case = format!("{:?}, {screen}, {at}", desk.modal);
                        assert_eq!(desk.selected(), under.unwrap_or(selected), "{case}");
                        assert_eq!(desk.app.view.active_modal(), Some(desk.modal), "{case}");
                        let Some(under) = under else {
                            assert!(!changed, "{case}");
                            continue;
                        };
                        clicked[under] += 1;
                        // It stays under the pointer. Only one that is cut off moves.
                        if desk.scroll().is_none() {
                            assert_eq!(changed, under != selected, "{case}");
                            let now = entry(&desk.overlay(), &texts[under]);
                            assert_eq!(now, rows_of(&texts[under]), "{case}");
                        }
                    }
                }
                let case = format!("{:?}, {screen}: {clicked:?}", desk.modal);
                assert!(clicked.iter().any(|clicks| *clicks > 0), "{case}");
                let lines = match desk.modal {
                    Modal::Boards => 2,
                    Modal::FollowUps => 3,
                    Modal::Retro => 4,
                    _ => 1,
                };
                assert!(clicked.iter().any(|clicks| *clicks >= 3 * lines), "{case}");
                // From the first action on, there is only the text above it.
                let has_all = match desk.modal {
                    Modal::FollowUps => false,
                    Modal::Retro => start(texts.len()) > 0,
                    _ => true,
                };
                if screen == SCREEN && has_all {
                    assert!(!clicked.contains(&0), "{case}");
                }
                if start(texts.len()) > 0 && clicked[0] == 0 {
                    scrolled += 1;
                }
            }
        }
        if screen == LOW {
            assert!(scrolled >= 3, "{scrolled} lists were scrolled");
        }
    }
}

#[test]
fn an_entry_that_is_cut_off_comes_into_view_as_a_whole() {
    const MIDDLE: usize = 3;
    let scrolling = lists(Rect::new(0, 0, 80, 24), |_| MIDDLE).into_iter();
    let scrolling = scrolling.filter(|(desk, _)| desk.scroll().is_some());
    let mut modals = Vec::new();
    for (mut desk, texts) in scrolling {
        let modal = desk.modal;
        let rows = |desk: &Desk| entry(&desk.overlay(), &texts[MIDDLE]);
        let whole = rows(&desk).len();
        let top = inside_frame(&desk.overlay()).y;
        let scroll_to = |desk: &Desk, offset: u16| {
            let scroll = desk.scroll().expect("it scrolls");
            scroll.set(offset);
            let rows = rows(desk);
            (scroll.get() == offset).then_some(rows)
        };

        // How many of its lines are left at the top of the list, and at the bottom.
        let mut parts = [Vec::new(), Vec::new()];
        for offset in 0.. {
            let Some(part) = scroll_to(&desk, offset) else {
                break;
            };
            if part.is_empty() || part.len() == whole {
                continue;
            }
            parts[usize::from(part[0].y != top)].push(part.len());
            // The wheel or a key can leave it cut off, and then it is selected already.
            for selected in [0, MIDDLE] {
                for row in [part[0], part[part.len() - 1]] {
                    let case = format!("{modal:?}, {} of {whole}, {selected}", part.len());
                    select_entry(&mut desk.app.view, modal, selected);
                    rows(&desk);
                    assert_eq!(scroll_to(&desk, offset).as_ref(), Some(&part), "{case}");
                    assert!(desk.click(row.as_position()), "{case}");
                    assert_eq!(desk.selected(), MIDDLE, "{case}");
                    assert_eq!(rows(&desk).len(), whole, "{case}");
                }
            }
        }
        parts[1].reverse();
        let every: Vec<usize> = (1..whole).rev().collect();
        assert_eq!(parts, [every.clone(), every], "{modal:?}");
        modals.push(modal);
    }
    assert_eq!(modals, [Modal::FollowUps, Modal::Retro]);
}

#[test]
fn a_list_that_opens_again_starts_at_its_top() {
    let list = |screen| {
        let mut lists = lists(screen, |entries| entries - 1).into_iter();
        let list = lists.find(|(desk, _)| desk.modal == Modal::SprintHistory);
        list.expect("the list of sprints")
    };
    let (mut desk, texts) = list(LOW);
    desk.outcome();
    assert!(entry(&desk.overlay(), &texts[0]).is_empty(), "scrolled");
    desk.press(KeyCode::Esc);
    desk.outcome();
    open(&mut desk.app.view, Modal::SprintHistory);
    desk.outcome();
    assert!(!entry(&desk.overlay(), &texts[0]).is_empty());

    // With more room it shows all that fits.
    let (mut desk, texts) = list(LOW);
    desk.outcome();
    desk.screen = SCREEN;
    desk.outcome();
    assert!(!entry(&desk.overlay(), &texts[0]).is_empty());
}

#[test]
fn two_clicks_on_an_entry_do_what_its_key_does() {
    // Nothing is selected in it, and the last one is.
    for start in [0, 1] {
        let by_mouse = lists(SCREEN, |_| start).into_iter();
        for ((mut mouse, texts), (mut keys, _)) in by_mouse.zip(lists(SCREEN, |_| 1)) {
            let modal = mouse.modal;
            mouse.show_all();
            keys.show_all();
            let rows = entry(&mouse.overlay(), &texts[1]);
            let (first, last) = (rows[0], rows[rows.len() - 1]);
            assert_eq!(
                mouse.click(first.as_position()),
                start != 1 || mouse.scroll().is_some()
            );
            let selected = mouse.outcome();
            assert_eq!(selected, keys.outcome(), "{modal:?}");

            // On another line of the same entry, if it is right below.
            let again = Position::new(first.x + 1, last.y.min(first.y + 1));
            let does_something = modal != Modal::FollowUps;
            assert_eq!(mouse.click_again(again), does_something, "{modal:?}");
            match modal {
                Modal::Dependencies | Modal::Retro => keys.press(KeyCode::Char(' ')),
                Modal::FollowUps => {}
                _ => keys.press(KeyCode::Enter),
            }
            // `click_question` has which moves ask first.
            if mouse.app.view.click_question.is_some() {
                assert_eq!(modal, Modal::BatchMove);
                mouse.press(KeyCode::Char('y'));
            }
            let result = mouse.outcome();
            assert_eq!(result, keys.outcome(), "{modal:?}");
            assert_eq!(result != selected, does_something, "{modal:?}");
            let stays = [Modal::Dependencies, Modal::FollowUps, Modal::Retro].contains(&modal);
            assert_eq!(mouse.app.view.open_modals().contains(&modal), stays);
        }
    }
}

#[test]
fn two_clicks_on_two_entries_only_select() {
    for (mut desk, texts) in lists(SCREEN, |_| 3) {
        desk.show_all();
        let overlay = desk.overlay();
        let place = |index: usize| entry(&overlay, &texts[index])[0].as_position();
        let modal = desk.modal;
        desk.click(place(0));
        desk.click_again(place(1));
        assert_eq!(desk.selected(), 1, "{modal:?}");
        assert_eq!(desk.app.view.active_modal(), Some(modal));
        desk.click_again(place(0));
        assert_eq!(desk.selected(), 0, "{modal:?}");
        assert_eq!(desk.app.view.active_modal(), Some(modal));
    }
}

/// Unlike in a column of the board, where a finger may miss by more.
#[test]
fn two_clicks_in_an_overlay_have_to_be_next_to_each_other() {
    for (mut desk, texts) in lists(SCREEN, |_| 0) {
        desk.show_all();
        let at = entry(&desk.overlay(), &texts[1])[0].as_position();
        desk.click(at);
        let selected = desk.outcome();
        desk.click_again(Position::new(at.x + 2, at.y));
        assert_eq!(desk.outcome(), selected, "{:?}", desk.modal);
    }
    for (modal, fields) in FORMS {
        for (name, _) in fields {
            let mut desk = form(modal);
            let at = field(&desk.overlay(), name)[0];
            desk.click(at);
            let focused = desk.outcome();
            desk.click_again(Position::new(at.x + 2, at.y));
            assert_eq!(desk.outcome(), focused, "{modal:?}, {name}");
        }
    }
}

/// What the actions of the Retrospective are, and which of them the human wants.
fn actions(desk: &Desk) -> Vec<ProposedAction> {
    let retro = desk.app.view.retro.as_ref().expect("the retrospective");
    retro.work.notes.actions.clone()
}

/// The Retrospective with all of its actions on the screen, and the rows of each.
fn retro_desk() -> (Desk, Vec<Vec<Rect>>) {
    let mut lists = lists(SCREEN, |_| 0).into_iter();
    let list = lists.find(|(desk, _)| desk.modal == Modal::Retro);
    let (desk, texts) = list.expect("the retrospective");
    desk.show_all();
    let overlay = desk.overlay();
    let rows = texts.iter().map(|text| entry(&overlay, text)).collect();
    (desk, rows)
}

/// Unlike other entries, they have several lines and no blank one between them.
#[test]
fn two_clicks_on_both_sides_of_the_border_between_two_actions_check_neither() {
    let (mut desk, rows) = retro_desk();
    let before = actions(&desk);
    let (last, first) = (rows[0][rows[0].len() - 1], rows[1][0]);
    assert_eq!(last.y + 1, first.y);
    desk.click(last.as_position());
    desk.click_again(first.as_position());
    assert_eq!(desk.selected(), 1);
    assert_eq!(actions(&desk), before);
}

/// The wheel leaves the selected action, but another one is under the pointer then.
#[test]
fn a_click_after_the_wheel_is_for_the_action_that_has_come_under_the_pointer() {
    let (mut desk, rows) = retro_desk();
    let before = actions(&desk);
    let at = rows[1][0].as_position();
    desk.click(at);
    assert_eq!(desk.selected(), 1);
    let up = MouseEventKind::ScrollUp;
    assert!(turn_wheel(&mut desk.app, up, at.into(), desk.now));
    let under = entry(&desk.overlay(), NAMES[1])[0].as_position();
    assert_eq!(under.y, at.y + 1);
    desk.click_again(at);
    assert_eq!(desk.selected(), 0);
    assert_eq!(actions(&desk), before);
}

/// What two clicks on a field do.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Twice {
    /// The same as Enter there.
    Enter,
    /// Nothing more than one does, which opens the Text Box. Enter opens the editor.
    Opens,
    /// No more than one: text is typed right into it.
    Nothing,
}

use Twice::{Enter, Nothing, Opens};

/// Every form with its fields as they are on the screen, in the order of Tab.
const FORMS: [(Modal, &[(&str, Twice)]); 7] = [
    (
        Modal::NewItem,
        &[
            ("Title", Nothing),
            ("Kind", Enter),
            ("Priority", Enter),
            ("Sprint", Enter),
            ("Points", Nothing),
            ("Difficulty", Enter),
            ("Labels", Nothing),
            ("Description", Opens),
            ("Acceptance", Opens),
            ("[ Create item ]", Enter),
        ],
    ),
    (
        Modal::StartForm,
        &[("Agent", Enter), ("Dry run", Enter), ("[ Start ]", Enter)],
    ),
    (
        Modal::LinkForm,
        &[
            ("Workspace", Nothing),
            ("Tab", Nothing),
            ("Pane", Nothing),
            ("Agent", Nothing),
            ("[ Link ]", Enter),
        ],
    ),
    (
        Modal::ReworkForm,
        &[("type the reason", Opens), ("[ Return for rework ]", Enter)],
    ),
    (
        Modal::SprintForm,
        &[
            ("Days", Nothing),
            ("Goal", Nothing),
            ("Mode", Enter),
            ("[ Start sprint ]", Enter),
        ],
    ),
    (
        Modal::SprintEditForm,
        &[
            ("Name", Nothing),
            ("Days", Nothing),
            ("Goal", Nothing),
            ("[ Save sprint ]", Enter),
        ],
    ),
    (
        Modal::MachineForm,
        &[
            ("Alias ", Nothing),
            ("Colour ", Enter),
            ("[ Save ]", Enter),
            ("[ Cancel ]", Enter),
        ],
    ),
];

/// The cells of a form that belong to the field called `name`: the whole row, or only the
/// label of a button.
fn field(buffer: &Buffer, name: &str) -> Vec<Position> {
    let is_its_row = |row: &Rect| {
        let symbols = row.positions().map(|at| buffer[at].symbol());
        symbols.collect::<String>().contains(name)
    };
    let mut rows = inside_frame(buffer).rows().filter(is_its_row);
    let row = rows.next().unwrap_or_else(|| panic!("no {name}"));
    assert_eq!(rows.next(), None, "{name}");
    let cells = row.positions();
    if !name.starts_with('[') {
        return cells.collect();
    }
    let cells: Vec<Position> = cells.collect();
    // There can be two of them next to each other.
    let is_label = |cells: &&[Position]| {
        let symbols = cells.iter().map(|at| buffer[*at].symbol());
        symbols.collect::<String>() == name
    };
    let label = cells.windows(name.len()).find(is_label);
    label.expect("the label").to_vec()
}

fn form(modal: Modal) -> Desk {
    let mut desk = Desk::new(modal, opened(modal), SCREEN);
    // Keys clear what the last action has left, and clicks do not.
    desk.app.view.status = Default::default();
    if modal == Modal::NewItem {
        desk.app.handle_paste("重试上传");
    }
    desk
}

#[test]
fn a_click_on_a_field_goes_there_and_a_second_one_does_what_enter_does() {
    for (modal, fields) in FORMS {
        for (index, (name, twice)) in fields.iter().enumerate() {
            let cells = field(&form(modal).overlay(), name);
            let places = [cells[0], cells[cells.len() / 2], cells[cells.len() - 1]];
            // From the first field and from the last one.
            for (at, back) in places.into_iter().flat_map(|at| [(at, false), (at, true)]) {
                let case = format!("{modal:?}, {name}, {at}");
                let (mut mouse, mut keys) = (form(modal), form(modal));
                if back {
                    mouse.press(KeyCode::BackTab);
                }
                (0..index).for_each(|_| keys.press(KeyCode::Tab));

                if *twice == Opens {
                    assert!(mouse.click(at), "{case}");
                    let opened = mouse.outcome();
                    assert_eq!(
                        mouse.app.view.active_modal(),
                        Some(Modal::TextBox),
                        "{case}"
                    );
                    assert!(!mouse.click_again(at), "{case}");
                    assert_eq!(mouse.outcome(), opened, "{case}");
                    // It is over the field that was clicked.
                    mouse.press(KeyCode::Esc);
                    assert_eq!(mouse.outcome(), keys.outcome(), "{case}");
                    keys.press(KeyCode::Enter);
                    assert!(for_the_editor(&keys.app).is_some(), "{case}");
                    continue;
                }

                let is_there = index == if back { fields.len() - 1 } else { 0 };
                assert_eq!(mouse.click(at), !is_there, "{case}");
                let focused = mouse.outcome();
                assert_eq!(focused, keys.outcome(), "{case}");

                let does_something = *twice != Nothing;
                assert_eq!(mouse.click_again(at), does_something, "{case}");
                if does_something {
                    keys.press(KeyCode::Enter);
                }
                assert_eq!(for_the_editor(&keys.app), None, "{case}");
                assert_eq!(mouse.app.view.click_question, None, "{case}");
                let result = mouse.outcome();
                assert_eq!(result, keys.outcome(), "{case}");
                assert_eq!(result != focused, does_something, "{case}");
            }
        }
    }
}

/// The overlays that have no other field than one text, and what is in them for a click.
fn input(desk: &Desk) -> Option<Rect> {
    match desk.modal {
        // From border to border, with the label.
        Modal::PromptForm | Modal::NoteForm => {
            let inside = inside_frame(&desk.overlay());
            Some(inside.outer(Margin::new(1, 0)))
        }
        // In a frame of its own, above the lower side of the one around all of it and the footer.
        Modal::Planner => {
            let Rect { width, height, .. } = desk.screen;
            Some(Rect::new(1, height - 5, width - 2, 3))
        }
        _ => None,
    }
}

#[test]
fn a_click_anywhere_in_an_input_opens_the_text_box_and_a_second_one_does_nothing() {
    for modal in [Modal::Planner, Modal::PromptForm, Modal::NoteForm] {
        let places = input(&Desk::new(modal, opened(modal), SCREEN));
        let places = places.expect("an input");
        assert!(places.area() > 150, "{modal:?}: {places}");
        for row in places.rows() {
            for x in [row.left(), row.left() + row.width / 2, row.right() - 1] {
                let case = format!("{modal:?}, {x}, {}", row.y);
                let mut desk = Desk::new(modal, opened(modal), SCREEN);
                desk.app.view.status = Default::default();
                desk.app.handle_paste("重试");
                let before = desk.outcome();
                let at = Position::new(x, row.y);
                assert!(desk.click(at), "{case}");
                let opened = desk.outcome();
                let text_box = desk.app.view.text_box.as_ref();
                assert_eq!(text_box.expect(&case).text(), "重试", "{case}");
                assert!(!desk.click_again(at), "{case}");
                assert_eq!(desk.outcome(), opened, "{case}");
                desk.press(KeyCode::Esc);
                assert_eq!(desk.outcome(), before, "{case}");
            }
        }
    }
}

/// The rows without a field, and what is next to a button.
#[test]
fn a_click_beside_the_fields_leaves_the_form_as_it_is() {
    for (modal, fields) in FORMS {
        let mut desk = form(modal);
        desk.press(KeyCode::Tab);
        let buffer = desk.overlay();
        let names = fields.iter().map(|(name, _)| *name);
        // While it is empty, the reason has all lines above the button.
        let mut fields: Vec<_> = names.flat_map(|name| field(&buffer, name)).collect();
        let inside = inside_frame(&buffer);
        if modal == Modal::ReworkForm {
            let reason = Rect {
                y: fields[0].y,
                height: inside.height - 3,
                ..inside
            };
            fields.extend(reason.positions());
        }
        let before = desk.outcome();
        let beside = inside.outer(Margin::new(1, 1)).positions();
        let mut places = 0;
        for at in beside.filter(|at| !fields.contains(at)) {
            assert!(!desk.click(at), "{modal:?} {at}");
            assert!(!desk.click_again(at), "{modal:?} {at}");
            places += 1;
        }
        assert!(places > 100, "{modal:?}: {places}");
        assert_eq!(desk.outcome(), before, "{modal:?}");
    }
}

#[test]
fn a_third_click_does_not_choose_in_the_list_that_the_second_one_opened() {
    let mut desk = form(Modal::NewItem);
    // Its list covers the field.
    let at = field(&desk.overlay(), "Sprint")[0];
    let value = |desk: &Desk| format!("{:?}", desk.app.view.new_item);
    desk.click(at);
    let before = value(&desk);
    desk.click_again(at);
    assert_eq!(desk.app.view.active_modal(), Some(Modal::Dropdown));
    desk.click_again(at);
    assert_eq!(desk.app.view.active_modal(), Some(Modal::Dropdown));
    assert_eq!(value(&desk), before);
}

/// The first Esc only asks whether to give up what was typed.
#[test]
fn a_click_on_a_field_goes_on_with_a_form_that_asks_to_discard_it() {
    let mut desk = form(Modal::NewItem);
    let at = field(&desk.overlay(), "Title")[0];
    desk.press(KeyCode::Esc);
    assert!(desk.app.view.asks_to_discard);
    // It is in this field already.
    assert!(desk.click(at));
    assert!(!desk.app.view.asks_to_discard);
    desk.press(KeyCode::Esc);
    let form = desk.app.view.new_item.as_ref().expect("asked again");
    assert_eq!(form.title, "重试上传");
}

/// Where something can happen. The tests above have what does.
fn reacting(desk: &Desk) -> Vec<Rect> {
    let modal = desk.modal;
    if let Some(retro) = &desk.app.view.retro {
        // The rest of the text has no list, and a question comes before that.
        if retro.asks() {
            return answers(&desk.overlay());
        }
        let overlay = desk.overlay();
        let rows = NAMES.iter().flat_map(|name| entry(&overlay, name));
        return rows.collect();
    }
    if modal == Modal::Push {
        let overlay = desk.overlay();
        let buttons = ["[ Cancel ]", "[ Push ]"].map(|label| button(&overlay, label));
        return buttons.map(|it| it.outer(Margin::new(2, 1))).to_vec();
    }
    if modal == Modal::TextBox {
        let overlay = desk.overlay();
        let buttons = answers(&overlay).into_iter();
        return buttons.chain([inside_frame(&overlay)]).collect();
    }
    if let Some(input) = input(desk) {
        return vec![input];
    }
    let is_form = FORMS.iter().any(|(form, _)| *form == modal);
    if !is_form && selection_lists().iter().all(|list| list.modal != modal) {
        return answers(&desk.overlay());
    }
    vec![inside_frame(&desk.overlay()).outer(Margin::new(1, 1))]
}

/// What belongs to the buttons on the lower side of a question: one cell around each of them.
fn answers(overlay: &Buffer) -> Vec<Rect> {
    // One of two cells in the middle, as a label has blanks as well.
    let is_drawn = |row: &Rect| {
        [84, 85]
            .iter()
            .any(|x| overlay[(*x, row.y)].symbol() != " ")
    };
    let Some(row) = overlay.area.rows().rfind(is_drawn) else {
        return Vec::new();
    };
    let cells = |symbol| {
        row.positions()
            .filter(move |at| overlay[*at].symbol() == symbol)
    };
    let buttons = cells("[").zip(cells("]"));
    let buttons = buttons.map(|(from, to)| Rect::new(from.x, row.y, to.x - from.x + 1, 1));
    buttons.map(|it| it.outer(Margin::new(1, 1))).collect()
}

/// The cells of the button with this label.
fn button(buffer: &Buffer, label: &str) -> Rect {
    let area = buffer.area;
    let width = label.len() as u16;
    let places = area.positions().filter(|at| at.x + width <= area.right());
    let mut places = places.map(|at| Rect::new(at.x, at.y, width, 1));
    let found = places.find(|place| {
        let symbols = place.positions().map(|at| buffer[at].symbol());
        symbols.collect::<String>() == label
    });
    found.unwrap_or_else(|| panic!("no {label}"))
}

/// The Retrospective with the actions that a human can choose, and one that is a work item
/// already.
fn retro_with_actions(offset: u16, existing: Option<&str>) -> BoardView {
    let mut lists = selection_lists().into_iter();
    let list = lists.find(|list| list.modal == Modal::Retro);
    let mut view = list.expect("the retrospective").view;
    let retro = view.retro.as_mut().expect("the retrospective");
    retro.retro = quiet_retro().retro;
    retro.scroll.set(offset);
    retro.existing = existing.map(str::to_string);
    view
}

#[test]
fn clicks_on_nothing_change_nothing() {
    // Not an array: all views at once are more than the stack of a test holds.
    let views = MODALS.into_iter().map(|modal| (modal, opened(modal)));
    let mut views: Vec<_> = views.collect();
    // The one above has no actions. These show the data, all actions, and all of them while
    // the human is asked about the document.
    let document = Some("docs/retro/2.md");
    for (offset, existing, rows) in [(0, None, 0), (u16::MAX, None, 24), (u16::MAX, document, 3)] {
        let view = retro_with_actions(offset, existing);
        let desk = Desk::new(Modal::Retro, view, SCREEN);
        assert_eq!(reacting(&desk).len(), rows, "{offset} {existing:?}");
        let has_item = !entry(&desk.overlay(), "S-2 ").is_empty();
        assert_eq!(has_item, offset > 0, "{offset} {existing:?}");
        views.push((Modal::Retro, desk.app.view));
    }
    let mut view = retro_with_actions(u16::MAX, None);
    let retro = view.retro.as_mut().expect("the retrospective");
    retro.asks_to_discard_notes = true;
    views.push((Modal::Retro, view));
    let left = MouseEventKind::Down(MouseButton::Left);
    for (modal, view) in views {
        let mut desk = Desk::new(modal, view, SCREEN);
        // What the human has typed, and is asked about.
        desk.app.handle_paste("7");
        desk.app.view.info(status_text!("no item selected"));
        desk.app.view.asks_to_discard = true;
        desk.outcome();
        let reacting = reacting(&desk);
        let before = format!("{:?}", desk.app.view);
        // `hint_tests` has the last line.
        let overlay = Rect {
            height: SCREEN.height - 1,
            ..SCREEN
        };
        for at in overlay.positions() {
            if reacting.iter().any(|area| area.contains(at)) {
                continue;
            }
            desk.now += Duration::from_secs(1);
            for _ in 0..2 {
                let changed = turn_wheel(&mut desk.app, left, at.into(), desk.now);
                assert!(!changed, "{modal:?} {at}");
            }
        }
        assert_eq!(format!("{:?}", desk.app.view), before, "{modal:?}");
    }
}

/// Everything on the screen that reacts to a click, and where.
fn targets(desk: &Desk) -> Vec<(Target, Position)> {
    let Rect { width, height, .. } = desk.screen;
    screen_cells(width, height, |frame| draw(frame, &desk.app.view));
    let targets = desk.app.view.targets.borrow();
    let mut found: Vec<(Target, Position)> = Vec::new();
    for at in desk.screen.positions() {
        if let Some(target) = targets.at(at.x, at.y)
            && !found.iter().any(|(it, _)| *it == target)
        {
            found.push((target, at));
        }
    }
    found
}

/// One click and two on everything that reacts, on the board and in every overlay, and on the hints
/// for each field of a form. So a new way to the editor cannot be forgotten.
#[test]
fn no_click_opens_the_editor_without_a_question() {
    let mut places: Vec<(String, Option<Modal>, bool)> = MODALS
        .into_iter()
        // The answer to its question pushes.
        .filter(|modal| *modal != Modal::Push)
        .map(|modal| (format!("{modal:?}"), Some(modal), false))
        .collect();
    places.push(("Board".to_string(), None, false));
    places.push(("Retro with a draft".to_string(), Some(Modal::Retro), true));
    let mut asked = BTreeSet::new();
    for (name, modal, with_draft) in places {
        let open = || {
            let mut view = modal.map_or_else(sample_view, opened);
            // Where the sample has an item.
            view.selected_col = 1;
            if with_draft {
                let retro = view.retro.as_mut().expect("the retrospective");
                retro.work.unedited_draft = true;
            }
            Desk::new(modal.unwrap_or(Modal::Help), view, SCREEN)
        };
        let mut check = |mut desk: Desk, target: Target, at: Position, from: &str| {
            let case = format!("{name}{from}: {}", called(target));
            desk.click(at);
            assert_eq!(for_the_editor(&desk.app), None, "{case}");
            // A hint is done with the first click.
            if !matches!(target, Target::Key(..)) {
                desk.click_again(at);
                assert_eq!(for_the_editor(&desk.app), None, "{case}, twice");
            }
            let question = desk.app.view.click_question;
            let opens_editor = ["Edit", "Open in editor"];
            if question.is_some_and(|question| opens_editor.contains(&question.yes)) {
                asked.insert(case);
            }
        };
        for (target, at) in targets(&open()) {
            check(open(), target, at, "");
            let Target::Field(field) = target else {
                continue;
            };
            let focused = || {
                let mut desk = open();
                desk.click(at);
                desk
            };
            for (hint, at) in targets(&focused()) {
                if matches!(hint, Target::Key(..)) {
                    check(focused(), hint, at, &format!(" at {field:?}"));
                }
            }
        }
    }
    let asked: Vec<&str> = asked.iter().map(String::as_str).collect();
    let expected = [
        "Board: e",
        "EditConflict: e",
        "ItemDetail: e",
        // The line `e Edit`.
        "More: Entry(2)",
        "NewItem at NewItem(Acceptance): e",
        "NewItem at NewItem(Description): e",
        "ReworkForm at Rework(Reason): e",
        "TextBox: e",
    ];
    assert_eq!(asked, expected);
}

fn called(target: Target) -> String {
    match target {
        Target::Key(KeyCode::Char(key), _) => key.to_string(),
        Target::Key(key, _) => format!("{key:?}"),
        Target::Field(field) => format!("{field:?}"),
        other => format!("{other:?}"),
    }
}
