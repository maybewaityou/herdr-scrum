//! The Text Box, with its buttons and the cursor of the terminal.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

use super::answers::Answers;
use super::i18n::tr;
use super::{centered_rect_fixed, clear_popup, discard_question, fit_line};
use crate::tui::app::{BoardView, Modal, NewItemField, Target, TextBox, TextTarget};

/// From this height on, a blank line keeps the text and the buttons apart, for a finger that comes
/// down between them.
const ROOMY: u16 = 16;

pub(super) fn draw_text_box(
    frame: &mut Frame,
    view: &BoardView,
    text_box: &TextBox,
    asks: bool,
    area: Rect,
) {
    // It stays as large as it is, however long the text gets, so that no button moves while
    // somebody writes.
    let (width, height) = (area.width.min(100), area.height.min(30));
    let popup = centered_rect_fixed(width, height, area);
    clear_popup(frame, popup);
    let title = if asks {
        // The buttons are where other forms ask this.
        discard_question(true)
    } else {
        Line::from(format!(" {} ", title(view, text_box.target)))
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(fit_line(title, usize::from(width.saturating_sub(2))));
    let answers = Answers::of(view, Modal::TextBox, width);
    let mut place = answers.above(block.inner(popup));
    if height >= ROOMY {
        place.height -= 1;
    }
    frame.render_widget(block, popup);

    let (rows, cursor) = text_box.show_in(place);
    let rows: Vec<Line<'_>> = rows.into_iter().map(Line::raw).collect();
    frame.render_widget(Paragraph::new(rows), place);
    // Input methods show what is being typed there. With a question over it, nobody types.
    if view.active_modal() == Some(Modal::TextBox) && !place.is_empty() {
        frame.set_cursor_position(cursor);
    }
    // Before the buttons, which also take clicks in the row above them.
    view.targets.borrow_mut().add(place, Target::Text);
    answers.draw(frame, view, popup, area);
}

/// What is being written.
fn title(view: &BoardView, target: TextTarget) -> String {
    match target {
        TextTarget::NewItem(NewItemField::Acceptance) => tr("Acceptance").to_string(),
        TextTarget::NewItem(_) => tr("Description").to_string(),
        TextTarget::Rework => {
            let form = view.rework_form.as_ref();
            let key = form.map_or("", |form| form.item_key.as_str());
            format!("{} {key}", tr("Rework"))
        }
        // Also for who wanted to write the document.
        TextTarget::Retro if view.has_unedited_draft() => tr("Edit the draft first").to_string(),
        TextTarget::Retro => {
            let retro = view.retro.as_ref();
            let sprint = retro.map_or("", |retro| retro.retro.sprint.name.as_str());
            format!("{} · {sprint}", tr("Retrospective"))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use crossterm::event::{KeyCode, KeyModifiers, MouseEventKind};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use crate::tui::app::test_support::{app_in_review, test_app, turn_wheel};
    use crate::tui::app::{App, Modal};
    use crate::tui::ui::draw;
    use crate::tui::ui::forms::tests::{
        at, double_tap, place, screen, screen_text, scroll_to, show, tap, type_text,
    };
    use crate::tui::ui::i18n::{Locale, TEST_LOCALE};
    use crate::tui::ui::test_support::terminal_cells;
    use crate::tui::ui::theme::in_every_theme;

    /// The buttons and the names of the two fields of a new item.
    const TEXTS: [(Locale, [&str; 3], [&str; 2]); 2] = [
        (
            Locale::En,
            ["[ Done ]", "[ Open in editor ]", "[ Discard ]"],
            ["Description", "Acceptance"],
        ),
        (
            Locale::Zh,
            ["[ 完成 ]", "[ 在编辑器中打开 ]", "[ 放弃 ]"],
            ["描述", "验收标准"],
        ),
    ];

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(code, KeyModifiers::NONE);
    }

    /// The screen, and the cursor of the terminal if the frame shows one.
    fn drawn(app: &App, width: u16, height: u16) -> (Vec<Vec<String>>, Option<(u16, u16)>) {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let drawn = terminal.draw(|frame| draw(frame, &app.view));
        drawn.expect("draw");
        let backend = terminal.backend();
        let at = backend.cursor_position();
        let cursor = backend.cursor_visible().then_some((at.x, at.y));
        (terminal_cells(&terminal), cursor)
    }

    fn cursor(app: &App, width: u16, height: u16) -> Option<(u16, u16)> {
        drawn(app, width, height).1
    }

    fn reason(app: &App) -> &str {
        let form = app.view.rework_form.as_ref();
        &form.expect("the form").text
    }

    /// A finger on the screen, and a keyboard on it with letters, Enter and Backspace.
    #[test]
    fn the_reason_of_a_rework_can_be_written_and_changed_with_taps_alone() {
        for (locale, [done, ..], _) in TEXTS {
            TEST_LOCALE.set(Some(locale));
            for (width, height) in [(34, 12), (40, 12), (120, 40)] {
                let mut app = app_in_review("demo");
                let (area, now) = (screen(width, height), &mut Instant::now());
                press(&mut app, KeyCode::Char('w'));
                let empty = match locale {
                    Locale::En => "(empty",
                    Locale::Zh => "（空",
                };
                let cells = show(&app, width, height);
                tap(&mut app, area, at(&cells, empty), now);
                assert_eq!(app.view.active_modal(), Some(Modal::TextBox));
                type_text(&mut app, "没有有测试");
                press(&mut app, KeyCode::Enter);
                type_text(&mut app, "看日志。");

                // One character too many in the first row.
                let cells = show(&app, width, height);
                tap(&mut app, area, at(&cells, "测"), now);
                press(&mut app, KeyCode::Backspace);
                let cells = show(&app, width, height);
                tap(&mut app, area, at(&cells, "。"), now);
                press(&mut app, KeyCode::Enter);
                type_text(&mut app, "!");
                let cells = show(&app, width, height);
                tap(&mut app, area, at(&cells, done), now);
                let case = format!("{width}x{height}");
                assert_eq!(reason(&app), "没有测试\n看日志\n!。", "{case}");
                assert_eq!(app.view.active_modal(), Some(Modal::ReworkForm));
            }
        }
        TEST_LOCALE.set(None);
    }

    /// From the board to the document, also in the smallest windows.
    #[test]
    fn the_notes_of_a_retrospective_can_be_written_and_saved_with_taps_alone() {
        for (locale, edit, write, yes) in [
            (Locale::En, "Edit", "Write", "[ Write ]"),
            (Locale::Zh, "编辑", "写入", "[ 写入 ]"),
        ] {
            let done = TEXTS.iter().find(|texts| texts.0 == locale);
            let [done, ..] = done.expect("its buttons").1;
            TEST_LOCALE.set(Some(locale));
            for (width, height) in [(34, 12), (40, 12), (120, 40)] {
                let case = format!("{width}x{height}");
                let repo = tempfile::tempdir().expect("tempdir");
                let mut app = test_app();
                app.board.repo_root = Some(repo.path().display().to_string());
                let sprint = app.store.start_sprint(app.board.id, "s1", 7, None);
                sprint.expect("sprint");
                let (area, now) = (screen(width, height), &mut Instant::now());
                press(&mut app, KeyCode::Char('T'));
                let hint = |app: &App, what: &str| {
                    let cells = show(app, width, height);
                    let (x, _) = at(&cells[usize::from(height) - 1..], what);
                    (x, height - 1)
                };
                let there = hint(&app, edit);
                tap(&mut app, area, there, now);
                assert_eq!(app.view.active_modal(), Some(Modal::TextBox), "{case}");

                // The first entry is waiting, and a tap behind the bullet of another one is enough.
                type_text(&mut app, "发布了");
                press(&mut app, KeyCode::Enter);
                type_text(&mut app, "- x");
                press(&mut app, KeyCode::Backspace);
                type_text(&mut app, "测试快了");
                for (heading, text) in [
                    ("## What to improve", "评审慢"),
                    ("## Action items", "拆小"),
                ] {
                    scroll_to(&mut app, width, height, heading, now);
                    *now += Duration::from_secs(1);
                    // The entry is two rows below its heading.
                    turn_wheel(&mut app, MouseEventKind::ScrollDown, (9, 5), *now);
                    turn_wheel(&mut app, MouseEventKind::ScrollDown, (9, 5), *now);
                    let cells = show(&app, width, height);
                    let (x, y) = at(&cells, heading);
                    tap(&mut app, area, (x + 20, y + 2), now);
                    type_text(&mut app, text);
                }
                let cells = show(&app, width, height);
                tap(&mut app, area, at(&cells, done), now);
                assert_eq!(app.view.active_modal(), Some(Modal::Retro), "{case}");

                let there = hint(&app, write);
                tap(&mut app, area, there, now);
                let cells = show(&app, width, height);
                tap(&mut app, area, at(&cells, yes), now);
                let document = std::fs::read_to_string(repo.path().join("docs/retro/s1.md"));
                let document = document.expect("the document");
                for part in [
                    "## What went well\n\n- 发布了\n- 测试快了\n",
                    "## What to improve\n\n- 评审慢\n",
                    "## Action items\n\n- 拆小\n",
                ] {
                    assert!(document.contains(part), "{case}:\n{document}");
                }
            }
        }
        TEST_LOCALE.set(None);
    }

    /// A finger gets back to the document, and the way to it is not where the other hints were.
    #[test]
    fn notes_that_are_not_written_can_be_discarded_with_taps_alone() {
        for (locale, hints, [discard, no], question) in [
            (
                Locale::En,
                ["Edit", "Write"],
                ["[ Discard notes ]", "[ No ]"],
                "Discard these notes?",
            ),
            (
                Locale::Zh,
                ["编辑", "写入"],
                ["[ 放弃笔记 ]", "[ 否 ]"],
                "放弃这些笔记？",
            ),
        ] {
            TEST_LOCALE.set(Some(locale));
            for (width, height) in [(34, 12), (40, 12), (120, 40)] {
                let case = format!("{width}x{height}");
                let repo = tempfile::tempdir().expect("tempdir");
                let document = repo.path().join("docs/retro/s1.md");
                std::fs::create_dir_all(document.parent().expect("a directory")).expect("docs");
                let text = "# Retrospective · s1\n\n## What went well\n\n- by hand\n";
                std::fs::write(&document, text).expect("the document");
                let mut app = test_app();
                app.board.repo_root = Some(repo.path().display().to_string());
                let sprint = app.store.start_sprint(app.board.id, "s1", 7, None);
                sprint.expect("sprint");
                press(&mut app, KeyCode::Char('T'));
                let (area, now) = (screen(width, height), &mut Instant::now());
                let went_well = |app: &App| {
                    let retro = app.view.retro.as_ref().expect("the retrospective");
                    retro.work.notes.went_well.clone()
                };
                let assert_hints = |app: &App| {
                    let cells = show(app, width, height);
                    for hint in hints {
                        let line = &cells[usize::from(height) - 1..];
                        let shown = screen_text(&cells);
                        assert!(place(line, hint).is_some(), "{case}, {hint}:\n{shown}");
                    }
                };
                // These are from the document.
                assert_eq!(went_well(&app), "- by hand", "{case}");
                assert_eq!(place(&show(&app, width, height), discard), None, "{case}");
                assert_hints(&app);

                let retro = app.view.retro.as_mut().expect("the retrospective");
                retro.work.notes.went_well = "- mine".to_string();
                retro.work.changed = true;
                // Also while the planner is at work.
                for drafting in [true, false] {
                    let retro = app.view.retro.as_mut().expect("the retrospective");
                    retro.work.drafting = drafting;
                    assert_hints(&app);
                    for answer in [no, discard] {
                        if drafting && answer == discard {
                            continue;
                        }
                        // A finger that trembles has only tapped once.
                        let button = at(&show(&app, width, height), discard);
                        double_tap(&mut app, area, button, now);
                        let cells = show(&app, width, height);
                        let shown = screen_text(&cells);
                        assert!(place(&cells, question).is_some(), "{case}:\n{shown}");
                        assert_eq!(went_well(&app), "- mine", "{case}");
                        tap(&mut app, area, at(&cells, answer), now);
                        let cells = show(&app, width, height);
                        assert_eq!(place(&cells, question), None, "{case}");
                        let left = if answer == no { "- mine" } else { "- by hand" };
                        assert_eq!(went_well(&app), left, "{case}");
                    }
                }
                assert_eq!(place(&show(&app, width, height), discard), None, "{case}");
                assert_hints(&app);
            }
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn the_title_says_that_a_draft_has_to_be_edited_first() {
        for (locale, titles) in [
            (
                Locale::En,
                [" Retrospective · s1 ", " Edit the draft first "],
            ),
            (Locale::Zh, [" 回顾 · s1 ", " 先编辑草稿 "]),
        ] {
            TEST_LOCALE.set(Some(locale));
            for (unedited_draft, title) in [false, true].into_iter().zip(titles) {
                let mut app = test_app();
                let sprint = app.store.start_sprint(app.board.id, "s1", 7, None);
                sprint.expect("sprint");
                press(&mut app, KeyCode::Char('T'));
                let retro = app.view.retro.as_mut().expect("the retrospective");
                retro.work.unedited_draft = unedited_draft;
                let (area, now) = (screen(34, 12), &mut Instant::now());
                let edit = if locale == Locale::En {
                    "Edit"
                } else {
                    "编辑"
                };
                let cells = show(&app, 34, 12);
                let (x, _) = at(&cells[11..], edit);
                tap(&mut app, area, (x, 11), now);
                let cells = show(&app, 34, 12);
                assert!(place(&cells, title).is_some(), "{}", screen_text(&cells));
            }
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn discard_asks_first_if_there_is_something_to_lose() {
        for (locale, [done, _, discard], _) in TEXTS {
            TEST_LOCALE.set(Some(locale));
            let (width, height) = (40, 12);
            let mut app = app_in_review("demo");
            let (area, now) = (screen(width, height), &mut Instant::now());
            let tap_on = |app: &mut App, what: &str, now: &mut Instant| {
                let cells = show(app, width, height);
                tap(app, area, at(&cells, what), now);
            };
            // In the last line.
            let hint = match locale {
                Locale::En => "Edit text",
                Locale::Zh => "编辑文字",
            };
            press(&mut app, KeyCode::Char('w'));
            tap_on(&mut app, hint, now);
            tap_on(&mut app, discard, now);
            assert_eq!(app.view.active_modal(), Some(Modal::ReworkForm));

            tap_on(&mut app, hint, now);
            type_text(&mut app, "no tests");
            tap_on(&mut app, done, now);
            tap_on(&mut app, hint, now);
            type_text(&mut app, " at all");
            tap_on(&mut app, discard, now);
            assert!(app.view.asks_to_discard);
            assert_eq!(app.view.active_modal(), Some(Modal::TextBox));
            // Whoever goes on with the text has not meant it.
            type_text(&mut app, "!");
            assert!(!app.view.asks_to_discard);
            tap_on(&mut app, discard, now);
            tap_on(&mut app, discard, now);
            assert_eq!(app.view.active_modal(), Some(Modal::ReworkForm));
            assert_eq!(reason(&app), "no tests", "as it was before");
        }
        TEST_LOCALE.set(None);
    }

    /// An input method shows there what it is given.
    #[test]
    fn the_cursor_of_the_terminal_is_where_the_next_character_goes() {
        TEST_LOCALE.set(Some(Locale::En));
        let (width, height) = (40, 12);
        let mut app = app_in_review("demo");
        let (area, now) = (screen(width, height), &mut Instant::now());
        press(&mut app, KeyCode::Char('w'));
        assert_eq!(cursor(&app, width, height), None, "the form has none");
        let cells = show(&app, width, height);
        tap(&mut app, area, at(&cells, "(empty"), now);
        let (left, top) = cursor(&app, width, height).expect("a cursor");
        for (text, expected) in [
            ("a", (1, 0)),
            ("，汉", (5, 0)),
            ("👨\u{200d}👩\u{200d}👧", (7, 0)),
            ("\n", (0, 1)),
            // More than fits into a row.
            (&"字".repeat(20), (4, 2)),
        ] {
            app.handle_paste(text);
            let at = cursor(&app, width, height).expect("a cursor");
            assert_eq!((at.0 - left, at.1 - top), expected, "{text}");
        }
        press(&mut app, KeyCode::Up);
        assert_eq!(cursor(&app, width, height), Some((left + 4, top + 1)));
        let cells = show(&app, width, height);
        let comma = at(&cells, "，");
        tap(&mut app, area, comma, now);
        assert_eq!(cursor(&app, width, height), Some(comma));

        // With a question on top, nobody writes.
        let cells = show(&app, width, height);
        tap(&mut app, area, at(&cells, "[ Open in editor ]"), now);
        assert_eq!(app.view.active_modal(), Some(Modal::ClickQuestion));
        assert_eq!(cursor(&app, width, height), None);
        TEST_LOCALE.set(None);
    }

    /// The smallest windows that the board is used in, with a text that is far too long for them.
    #[test]
    fn the_buttons_and_the_row_of_the_cursor_are_visible_in_small_windows() {
        for (locale, buttons, fields) in TEXTS {
            TEST_LOCALE.set(Some(locale));
            in_every_theme(|theme| {
                for ((width, height), field) in [(40, 12), (34, 12)]
                    .into_iter()
                    .flat_map(|size| fields.map(|field| (size, field)))
                {
                    let case = format!("{field} in {width}x{height}, {theme}");
                    let mut app = test_app();
                    let (area, now) = (screen(width, height), &mut Instant::now());
                    press(&mut app, KeyCode::Char('n'));
                    for _ in 0..20 {
                        if place(&show(&app, width, height), field).is_some() {
                            break;
                        }
                        press(&mut app, KeyCode::Tab);
                    }
                    let cells = show(&app, width, height);
                    tap(&mut app, area, at(&cells, field), now);
                    assert_eq!(app.view.active_modal(), Some(Modal::TextBox), "{case}");

                    let assert_visible = |app: &App, mark: &str| {
                        let (cells, cursor) = drawn(app, width, height);
                        let shown = screen_text(&cells);
                        for button in buttons {
                            assert!(place(&cells, button).is_some(), "{case}:\n{shown}");
                        }
                        assert!(place(&cells, field).is_some(), "{case}:\n{shown}");
                        let (x, y) = cursor.expect("a cursor");
                        let row = cells[usize::from(y)][..usize::from(x)].concat();
                        assert!(row.ends_with(mark), "{case}, {mark:?} in {row:?}:\n{shown}");
                    };
                    for line in 1..=9 {
                        let line = format!("第 {line} 行，reason〕{line}〕");
                        app.handle_paste(&line);
                        let mark = line.rsplit('，').next().expect("its end");
                        assert_visible(&app, &mark[mark.len() - 3..]);
                        press(&mut app, KeyCode::Enter);
                    }
                    for _ in 0..10 {
                        press(&mut app, KeyCode::Up);
                        assert_visible(&app, "");
                    }
                    *now += Duration::from_secs(1);
                    assert!(turn_wheel(
                        &mut app,
                        MouseEventKind::ScrollDown,
                        (9, 5),
                        *now
                    ));
                    assert_visible(&app, "");
                }
            });
        }
        TEST_LOCALE.set(None);
    }
}
