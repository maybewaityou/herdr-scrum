//! The Text Box, with its buttons and the cursor of the terminal, and the button that opens it where
//! no key does.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

use super::answers::Answers;
use super::forms::{note_title, prompt_title};
use super::i18n::tr;
use super::modal_hints::EDIT_TEXT;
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

/// Say on the lower side of an `input` that a click on it opens the Text Box. The footer cannot do
/// that: Enter sends this text, so there is no key to name. `asks` is whether that side has the
/// question whether to discard the text.
pub(super) fn draw_edit_button(
    frame: &mut Frame,
    view: &BoardView,
    asks: bool,
    input: Rect,
    area: Rect,
) {
    if !asks {
        let edit = Answers::button(EDIT_TEXT, Target::Input);
        edit.draw(frame, view, input, area);
    }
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
        TextTarget::Prompt => view
            .prompt_form
            .as_ref()
            .map_or_else(String::new, prompt_title),
        TextTarget::Note => view.note_form.as_ref().map_or_else(String::new, note_title),
        TextTarget::Planner => tr("Message").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use crossterm::event::{KeyCode, KeyModifiers, MouseEventKind};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use crate::tui::app::test_support::{app_in_review, test_app, turn_wheel};
    use crate::tui::app::{App, Modal, TextTarget};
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
                write_and_correct(&mut app, width, height, now);
                let cells = show(&app, width, height);
                tap(&mut app, area, at(&cells, done), now);
                let case = format!("{width}x{height}");
                assert_eq!(reason(&app), CORRECTED, "{case}");
                assert_eq!(app.view.active_modal(), Some(Modal::ReworkForm));
            }
        }
        TEST_LOCALE.set(None);
    }

    /// Two lines with a character too many in the first one and one too few in the second, put right
    /// with taps, letters, Enter and Backspace.
    fn write_and_correct(app: &mut App, width: u16, height: u16, now: &mut Instant) {
        let area = screen(width, height);
        type_text(app, "没有有测试");
        press(app, KeyCode::Enter);
        type_text(app, "看日志※");
        let cells = show(app, width, height);
        tap(app, area, at(&cells, "测"), now);
        press(app, KeyCode::Backspace);
        let cells = show(app, width, height);
        tap(app, area, at(&cells, "※"), now);
        press(app, KeyCode::Enter);
        type_text(app, "!");
    }

    const CORRECTED: &str = "没有测试\n看日志\n!※";

    /// The overlays that have nothing but this one text: a message to an agent, the reason of
    /// Blocked, the note that goes with the end of that, and a message to the planner.
    #[test]
    fn messages_and_notes_can_be_changed_in_the_middle_and_sent_with_taps_alone() {
        // It answers with what it has got.
        let planner = r#"
            [sprint_planner]
            command = "sh"
            args = ["-c", "printf '%s' \"$1\"", "_"]
            skills = "off"
        "#;
        let inputs = [
            ('p', Modal::PromptForm, ["Send", "发送"]),
            ('b', Modal::NoteForm, ["Block", "阻塞"]),
            ('u', Modal::NoteForm, ["Unblock", "解除阻塞"]),
            ('G', Modal::Planner, ["Send", "发送"]),
        ];
        for (index, (locale, [done, ..], _)) in TEXTS.into_iter().enumerate() {
            TEST_LOCALE.set(Some(locale));
            for (width, height) in [(34, 12), (40, 12), (120, 40)] {
                let (area, now) = (screen(width, height), &mut Instant::now());
                let mut app = app_in_review("s411-taps");
                app.config = toml::from_str(planner).expect("config");
                app.view.items[0].agent_name = Some("dev".to_string());
                for (key, modal, sends) in inputs {
                    let (sends, case) = (sends[index], format!("{key} in {width}x{height}"));
                    press(&mut app, KeyCode::Char(key));
                    let cells = show(&app, width, height);
                    // Behind the text, where the next character goes.
                    tap(&mut app, area, at(&cells, "_"), now);
                    assert_eq!(app.view.active_modal(), Some(Modal::TextBox), "{case}");
                    write_and_correct(&mut app, width, height, now);
                    let cells = show(&app, width, height);
                    tap(&mut app, area, at(&cells, done), now);
                    assert_eq!(app.view.active_modal(), Some(modal), "{case}");

                    let cells = show(&app, width, height);
                    let (x, _) = at(&cells[usize::from(height) - 1..], sends);
                    tap(&mut app, area, (x, height - 1), now);
                    let cells = show(&app, width, height);
                    let yes = at(&cells, &format!("[ {sends} ]"));
                    if key == 'p' {
                        // It would go to the board of whoever runs this. A test in a real terminal
                        // has the rest.
                        let form = app.view.prompt_form.take().expect("the form");
                        assert_eq!(form.text, CORRECTED, "{case}");
                        app.view.click_question = None;
                        continue;
                    }
                    tap(&mut app, area, yes, now);
                    if key == 'G' {
                        let begun = Instant::now();
                        while app.view.planner.busy {
                            assert!(begun.elapsed() < Duration::from_secs(20), "no answer");
                            std::thread::sleep(Duration::from_millis(1));
                            app.poll_planner_results();
                        }
                        let messages = app.view.planner.messages.iter().rev().take(2);
                        let messages: Vec<&str> = messages.map(|it| it.text.as_str()).collect();
                        assert_eq!(messages, [CORRECTED; 2], "{case}");
                        continue;
                    }
                    assert_eq!(app.view.active_modal(), None, "{case}");
                    let events = app.store.events_for_item(app.view.items[0].id);
                    let kind = if key == 'b' { "blocked" } else { "unblocked" };
                    let events = events.expect("events").into_iter();
                    let noted = events.filter(|it| it.kind == kind).map(|it| it.note);
                    let noted: Vec<_> = noted.collect();
                    assert_eq!(noted, [Some(CORRECTED.to_string())], "{case}");
                    app.reload();
                }
            }
        }
        TEST_LOCALE.set(None);
    }

    /// Who does not know that a click on the text opens the box has to see it, whatever else the
    /// window shows, and Enter has to stay what sends the text.
    #[test]
    fn a_button_below_messages_and_notes_opens_the_text_box() {
        let inputs = [
            ('p', TextTarget::Prompt, ["⏎ Send", "⏎ 发送"]),
            ('b', TextTarget::Note, ["⏎ Block", "⏎ 阻塞"]),
            ('u', TextTarget::Note, ["⏎ Unblock", "⏎ 解除阻塞"]),
            ('G', TextTarget::Planner, ["⏎ Send", "⏎ 发送"]),
        ];
        let words = [
            (
                Locale::En,
                "[ Edit text ]",
                ["Esc Cancel", "Esc Close", "Esc Esc Discard"],
            ),
            (
                Locale::Zh,
                "[ 编辑文字 ]",
                ["Esc 取消", "Esc 关闭", "Esc Esc 放弃"],
            ),
        ];
        // Nothing, a few words and more than any of the windows has room for.
        let long = "第一行，重试\n".repeat(40);
        let texts = ["", "重试 upload", long.as_str()];
        let cases = inputs
            .into_iter()
            .flat_map(|input| texts.map(|text| (input, text)));
        for (index, (locale, edit, [cancel, close, discard])) in words.into_iter().enumerate() {
            TEST_LOCALE.set(Some(locale));
            for (width, height) in [(34, 12), (40, 12), (80, 24)] {
                let (area, now) = (screen(width, height), &mut Instant::now());
                for ((key, target, sends), text) in cases.clone() {
                    let mut app = app_in_review("s413-button");
                    if key == 'u' {
                        press(&mut app, KeyCode::Char('b'));
                        app.handle_paste("no access");
                        press(&mut app, KeyCode::Enter);
                        app.reload();
                    }
                    app.view.items[0].agent_name = Some("dev".to_string());
                    press(&mut app, KeyCode::Char(key));
                    app.handle_paste(text);
                    let cells = show(&app, width, height);
                    let case = format!("{key} {locale:?}\n{}", screen_text(&cells));
                    let there = place(&cells, edit).expect(&case);
                    let footer = &cells[usize::from(height) - 1..];
                    let leave = if key == 'G' { close } else { cancel };
                    // What was entered has to be discarded first.
                    let leave = if text.is_empty() { leave } else { discard };
                    for hint in [sends[index], leave] {
                        assert!(place(footer, hint).is_some(), "no {hint}: {case}");
                    }
                    // While the planner thinks, nobody has to wait to go on with the next message.
                    app.view.planner.busy = true;
                    assert_eq!(place(&show(&app, width, height), edit), Some(there));

                    tap(&mut app, area, there, now);
                    let text_box = app.view.text_box.as_ref().expect(&case);
                    assert_eq!((text_box.target, text_box.text()), (target, text));
                    press(&mut app, KeyCode::Esc);
                    assert!(app.view.text_box.is_none(), "{case}");
                    if !text.is_empty() {
                        // The question whether to discard it is on that side.
                        press(&mut app, KeyCode::Esc);
                        assert!(app.view.asks_to_discard, "{case}");
                        assert_eq!(place(&show(&app, width, height), edit), None, "{case}");
                    }
                }
            }
        }
        TEST_LOCALE.set(None);
    }

    #[test]
    fn the_title_says_what_is_being_written() {
        let titles = [
            ('p', [" Prompt S-1 ", " 消息 S-1 "], TextTarget::Prompt),
            ('b', [" Block S-1 ", " 阻塞 S-1 "], TextTarget::Note),
            ('G', [" Message ", " 消息 "], TextTarget::Planner),
        ];
        for (index, locale) in [Locale::En, Locale::Zh].into_iter().enumerate() {
            TEST_LOCALE.set(Some(locale));
            for (key, title, target) in titles {
                let mut app = app_in_review("s411-titles");
                app.view.items[0].agent_name = Some("dev".to_string());
                press(&mut app, KeyCode::Char(key));
                let (area, now) = (screen(34, 12), &mut Instant::now());
                let cells = show(&app, 34, 12);
                tap(&mut app, area, at(&cells, "_"), now);
                let text_box = app.view.text_box.as_ref().expect("the text box");
                assert_eq!(text_box.target, target);
                let cells = show(&app, 34, 12);
                let found = place(&cells[..1], title[index]);
                assert!(found.is_some(), "{}", screen_text(&cells));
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

        // The planner has a cursor of its own, which is not there for what is over it.
        let mut app = test_app();
        press(&mut app, KeyCode::Char('G'));
        let cells = show(&app, width, height);
        let input = at(&cells, "_");
        assert_eq!(cursor(&app, width, height), Some(input));
        tap(&mut app, area, input, now);
        let in_box = cursor(&app, width, height);
        assert!(in_box.is_some_and(|at| at != input), "{in_box:?}");
        let cells = show(&app, width, height);
        tap(&mut app, area, at(&cells, "[ Open in editor ]"), now);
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
