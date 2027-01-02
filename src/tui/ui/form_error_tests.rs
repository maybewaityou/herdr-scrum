//! Every form shows inside itself why it was not submitted, also in short windows.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers, MouseEventKind};
use ratatui::layout::Rect;

use super::edit_form_tests::open_form;
use super::test_support::*;
use super::{draw, theme::red};
use crate::domain::{ItemKind, NewItem, Status};
use crate::service::{EditedText, Recipient};
use crate::store::{ItemFilter, SprintFilter};
use crate::tui::app::test_support::{app_in_review, test_app, turn_wheel};
use crate::tui::app::{
    App, BoardColumn, LinkField, LinkForm, MachineForm, Modal, NewItemField, NewItemForm,
    NoteAction, NoteForm, PromptForm, RenameForm, ReworkField, ReworkForm, SprintChoice,
    SprintEditField, SprintEditForm, SprintField, SprintForm, SprintMode, StartField, StartForm,
    StartMode, TextTarget,
};
use crate::tui::ui::StatusText;
use crate::tui::ui::i18n::{Locale, TEST_LOCALE};

/// The sizes from the board: short, partly short, and tall.
const SIZES: [(u16, u16); 3] = [(60, 8), (40, 12), (60, 40)];

fn press(app: &mut App, keys: &[KeyCode]) {
    for key in keys {
        app.handle_key(*key, KeyModifiers::NONE);
    }
}

fn type_text(app: &mut App, text: &str) {
    for character in text.chars() {
        app.handle_key(KeyCode::Char(character), KeyModifiers::NONE);
    }
}

fn shown(app: &App, width: u16, height: u16) -> String {
    let cells = screen_cells(width, height, |frame| draw(frame, &app.view));
    let rows: Vec<String> = cells.iter().map(|row| row.concat()).collect();
    rows.join("\n")
}

/// What is inside the rounded popup of the form on top, without the board behind it.
fn shown_popup(app: &App, width: u16, height: u16) -> String {
    popup_rows(app, width, height).join("\n")
}

/// The same, row by row.
pub(super) fn popup_rows(app: &App, width: u16, height: u16) -> Vec<String> {
    let cells = screen_cells(width, height, |frame| draw(frame, &app.view));
    let Some(top) = cells.iter().position(|row| row.contains(&"╭".to_string())) else {
        return Vec::new();
    };
    let left = cells[top]
        .iter()
        .position(|cell| cell == "╭")
        .expect("left corner");
    let right = cells[top]
        .iter()
        .position(|cell| cell == "╮")
        .expect("right corner");
    let bottom = (top + 1..cells.len())
        .find(|&row| cells[row].get(left).is_some_and(|cell| cell == "╰"))
        .unwrap_or(cells.len().saturating_sub(1));
    cells[top + 1..bottom]
        .iter()
        .map(|row| {
            row.iter()
                .skip(left + 1)
                .take(right.saturating_sub(left + 1))
                .cloned()
                .collect::<String>()
        })
        .collect()
}

/// `text` without blanks and frames, so that a reason wrapped over several rows is
/// still found as one piece.
pub(super) fn packed(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_whitespace() && !"│─╭╮╰╯┌┐└┘".contains(*character))
        .collect()
}

fn assert_reason(app: &App, error: &str, what: &str) {
    for (width, height) in SIZES {
        let inside = shown_popup(app, width, height);
        assert!(
            packed(&inside).contains(&packed(error)),
            "{what} at {width}x{height}: {error:?} is not in the form:\n{}",
            shown(app, width, height)
        );
    }
    assert!(
        app.view.status_is_error,
        "{what}: the status line is unchanged"
    );
    assert_eq!(app.view.status, error, "{what}: the status line says why");
}

fn item(title: &str, agent: Option<&str>) -> NewItem {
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
        agent_name: agent.map(str::to_string),
        due_on: None,
        estimate_minutes: None,
        spent_minutes: None,
        goal_item: false,
        machine: None,
    }
}

fn app_with(status: Status) -> App {
    let mut app = test_app();
    app.store
        .create_item(app.board.id, &item("work", None), None)
        .expect("item");
    let before = match status {
        Status::Backlog => &[][..],
        Status::Ready => &[Status::Ready][..],
        Status::InProgress => &[Status::Ready, Status::InProgress][..],
        Status::Review => &[Status::Ready, Status::InProgress, Status::Review][..],
        _ => &[][..],
    };
    for step in before {
        app.store
            .move_item(app.board.id, "S-1", *step)
            .expect("move");
    }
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
    let column = app
        .view
        .columns()
        .iter()
        .position(|column| *column == BoardColumn::Status(status))
        .expect("column");
    app.view.select(column, 0);
    app
}

fn machine_with_problem(app: &mut App, reason: &str) {
    app.view.machine_form = Some(MachineForm::new("air", None, None));
    app.view
        .set_form_problem(Modal::MachineForm, StatusText::verbatim(reason), None);
}

fn table_row(app: &App, width: u16, height: u16, needle: &str) -> bool {
    let buffer = frame_buffer(Rect::new(0, 0, width, height), |frame| {
        draw(frame, &app.view)
    });
    let wanted = red();
    buffer.area.rows().any(|row| {
        let positions: Vec<_> = row.positions().collect();
        let text: String = positions.iter().map(|at| buffer[*at].symbol()).collect();
        let Some(byte_start) = text.find(needle) else {
            return false;
        };
        let start = text[..byte_start].chars().count();
        let length = needle.chars().count();
        let mut cells = positions.iter().skip(start).take(length);
        cells.all(|at| {
            let symbol = buffer[*at].symbol();
            symbol == " " || buffer[*at].fg == wanted
        }) && positions.len() > start
    })
}

#[test]
fn a_new_item_form_shows_why_it_was_not_submitted() {
    let mut app = test_app();
    press(&mut app, &[KeyCode::Char('n')]);
    for _ in 0..9 {
        press(&mut app, &[KeyCode::Tab]);
    }
    assert_eq!(
        app.view.new_item.as_ref().expect("form").field,
        NewItemField::Create
    );
    press(&mut app, &[KeyCode::Enter]);
    assert!(app.view.new_item.is_some(), "the form stays open");
    assert_reason(&app, "new item: title is required", "new item");
    assert_eq!(
        app.view.new_item.as_ref().expect("form").field,
        NewItemField::Title,
        "the keys go to the field that has to change"
    );
}

#[test]
fn a_rename_form_shows_why_it_was_not_submitted() {
    let mut app = test_app();
    app.view.rename_form = Some(RenameForm::new("Demo"));
    app.view.rename_form.as_mut().expect("form").text.clear();
    press(&mut app, &[KeyCode::Enter]);
    assert!(app.view.rename_form.is_some());
    assert_reason(&app, "rename: name is required", "rename");
}

#[test]
fn a_start_form_shows_why_it_was_not_submitted() {
    let mut app = test_app();
    app.view.start_form = Some(StartForm {
        item_keys: vec!["S-1".to_string()],
        agent_kind: String::new(),
        fallback: None,
        dry_run: false,
        field: StartField::Start,
        mode: StartMode::Start,
        plan: Vec::new(),
    });
    press(&mut app, &[KeyCode::Enter]);
    assert!(app.view.start_form.is_some());
    assert_reason(&app, "start: agent kind is required", "start");
    assert_eq!(
        app.view.start_form.as_ref().expect("form").field,
        StartField::Agent
    );
}

#[test]
fn a_link_form_shows_why_it_was_not_submitted() {
    let mut app = test_app();
    let mut form = LinkForm::new("S-1".to_string(), Default::default());
    form.field = LinkField::Link;
    app.view.link_form = Some(form);
    press(&mut app, &[KeyCode::Enter]);
    assert!(app.view.link_form.is_some());
    assert_reason(&app, "link: provide at least one field", "link");
    assert_eq!(
        app.view.link_form.as_ref().expect("form").field,
        LinkField::Workspace
    );
}

#[test]
fn a_rework_form_shows_why_it_was_not_submitted() {
    let mut app = test_app();
    let mut form = ReworkForm::new(
        "S-1".to_string(),
        String::new(),
        String::new(),
        Recipient::New,
    );
    form.field = ReworkField::Send;
    app.view.rework_form = Some(form);
    press(&mut app, &[KeyCode::Enter]);
    assert!(app.view.rework_form.is_some());
    assert_reason(&app, "rework: a reason is required", "rework");
    assert_eq!(
        app.view.rework_form.as_ref().expect("form").field,
        ReworkField::Reason
    );
}

#[test]
fn a_sprint_form_shows_why_it_was_not_submitted() {
    let mut app = test_app();
    app.view.sprint_form = Some(SprintForm {
        field: SprintField::Start,
        ..SprintForm::new(0, SprintMode::StartNow)
    });
    press(&mut app, &[KeyCode::Enter]);
    assert!(app.view.sprint_form.is_some());
    assert_reason(&app, "start sprint: days must be 1..=31", "start sprint");
    assert_eq!(
        app.view.sprint_form.as_ref().expect("form").field,
        SprintField::Days
    );
}

#[test]
fn a_sprint_edit_form_shows_why_it_was_not_submitted() {
    let mut app = app_with(Status::Backlog);
    let sprint = app
        .store
        .start_sprint(app.board.id, "base", 10, None)
        .expect("sprint");
    let mut form = SprintEditForm::new(&sprint);
    form.days = "0".to_string();
    form.field = SprintEditField::Save;
    app.view.sprint_edit_form = Some(form);
    press(&mut app, &[KeyCode::Enter]);
    assert!(app.view.sprint_edit_form.is_some());
    assert_reason(&app, "edit sprint: days must be 1..=31", "edit sprint");
    assert_eq!(
        app.view.sprint_edit_form.as_ref().expect("form").field,
        SprintEditField::Days
    );

    let mut form = SprintEditForm::new(&sprint);
    form.name.clear();
    form.field = SprintEditField::Save;
    app.view.sprint_edit_form = Some(form);
    press(&mut app, &[KeyCode::Enter]);
    assert_reason(
        &app,
        "edit sprint: name must not be empty",
        "edit sprint name",
    );
    assert_eq!(
        app.view.sprint_edit_form.as_ref().expect("form").field,
        SprintEditField::Name
    );
}

#[test]
fn a_prompt_form_shows_why_it_was_not_submitted() {
    let mut app = test_app();
    app.view.prompt_form = Some(PromptForm::new("S-1".to_string(), String::new()));
    press(&mut app, &[KeyCode::Enter]);
    assert!(app.view.prompt_form.is_some());
    assert_reason(&app, "prompt: a message is required", "prompt");
}

#[test]
fn a_note_form_shows_why_it_was_not_submitted() {
    let mut app = test_app();
    app.view.note_form = Some(NoteForm {
        item_key: "S-99".to_string(),
        action: NoteAction::Block,
        text: String::new(),
    });
    press(&mut app, &[KeyCode::Enter]);
    assert!(app.view.note_form.is_some());
    let error = app.view.status.to_string();
    assert!(!error.is_empty() && app.view.status_is_error, "{error}");
    assert_reason(&app, &error, "note");
}

#[test]
fn a_machine_form_shows_a_long_reason_in_short_and_tall_windows() {
    let reason = "M4 is already the alias of mini; choose another alias, or clear the alias of \
                  mini first";
    for (width, height) in SIZES {
        let mut app = test_app();
        machine_with_problem(&mut app, reason);
        let screen = shown(&app, width, height);
        assert!(
            packed(&screen).contains(&packed(reason)),
            "{width}x{height}: the long reason is not on the screen:\n{screen}"
        );
    }
}

#[test]
fn a_long_reason_wraps_and_scrolls_in_both_languages() {
    let english = "The new item was not saved, because the database refused it: the title is \
                   already used by another item on this board, choose a different title and try \
                   again";
    let chinese = "新建工作项没有保存，因为这台电脑上的数据库拒绝了它：这个标题已经被看板上的\
                   另一个工作项占用了，请换一个标题，然后再点一次新建工作项。如果还是不行，请检查\
                   数据库文件是否还能写入，以及磁盘是否还有足够的空间";
    for reason in [english, chinese] {
        for (width, height) in [(40, 12), (60, 40)] {
            let mut app = test_app();
            machine_with_problem(&mut app, reason);
            let screen = shown(&app, width, height);
            assert!(
                packed(&screen).contains(&packed(reason)),
                "{width}x{height}: the reason is not complete:\n{screen}\npacked: {}",
                packed(&screen)
            );
        }

        // In eight rows the reason has more lines than fit; the wheel scrolls them.
        let mut app = test_app();
        machine_with_problem(&mut app, reason);
        let now = Instant::now();
        let first = shown(&app, 60, 8);
        assert!(
            !packed(&first).contains(&packed(reason)),
            "the test needs a reason longer than 60x8:\n{first}"
        );
        let mut frames = vec![packed(&first)];
        for step in 1..=20 {
            let scrolled = turn_wheel(
                &mut app,
                MouseEventKind::ScrollDown,
                (2, 2),
                now + Duration::from_secs(step),
            );
            frames.push(packed(&shown(&app, 60, 8)));
            if !scrolled {
                break;
            }
        }
        assert!(
            frames.len() > 1,
            "the wheel did not scroll the reason:\n{first}"
        );
        let chars: Vec<char> = reason.chars().collect();
        for (index, chunk) in chars.chunks(8).enumerate() {
            let chunk: String = chunk.iter().collect();
            assert!(
                frames.iter().any(|frame| frame.contains(&packed(&chunk))),
                "chunk {index} ({chunk:?}) never came into sight:\n{}",
                frames.join("\n---\n")
            );
        }
    }
}

#[test]
fn the_reason_is_drawn_in_the_error_colour_next_to_the_button() {
    let mut app = test_app();
    press(&mut app, &[KeyCode::Char('n')]);
    for _ in 0..9 {
        press(&mut app, &[KeyCode::Tab]);
    }
    press(&mut app, &[KeyCode::Enter]);
    for (width, height) in SIZES {
        assert!(
            table_row(&app, width, height, "title is required"),
            "{width}x{height}: the reason is not in the error colour:\n{}",
            shown(&app, width, height)
        );
    }
}

#[test]
fn changing_a_field_takes_the_reason_away() {
    let reason_gone = |app: &App, what: &str, error: &str| {
        let inside = shown_popup(app, 60, 8);
        assert!(
            !packed(&inside).contains(&packed(error)),
            "{what}: the reason is still there:\n{}",
            shown(app, 60, 8)
        );
    };

    // New item: the title.
    let mut app = test_app();
    app.view.new_item = Some(NewItemForm {
        field: NewItemField::Create,
        ..NewItemForm::default()
    });
    press(&mut app, &[KeyCode::Enter]);
    assert_eq!(
        app.view.new_item.as_ref().expect("form").field,
        NewItemField::Title
    );
    type_text(&mut app, "x");
    reason_gone(&app, "new item title", "new item: title is required");

    // New item: points.
    let mut app = test_app();
    app.view.new_item = Some(NewItemForm {
        title: "x".to_string(),
        points: "999".to_string(),
        field: NewItemField::Create,
        ..NewItemForm::default()
    });
    press(&mut app, &[KeyCode::Enter]);
    assert_eq!(
        app.view.new_item.as_ref().expect("form").field,
        NewItemField::Points
    );
    assert!(
        shown(&app, 60, 8).contains("Points"),
        "the field with the error is in sight:\n{}",
        shown(&app, 60, 8)
    );
    press(&mut app, &[KeyCode::Backspace]);
    reason_gone(&app, "new item points", "new item: points must be 0..=100");

    // New item: sprint without an active sprint.
    let mut app = test_app();
    app.view.new_item = Some(NewItemForm {
        title: "x".to_string(),
        sprint: SprintChoice::Current,
        field: NewItemField::Create,
        ..NewItemForm::default()
    });
    press(&mut app, &[KeyCode::Enter]);
    assert_eq!(
        app.view.new_item.as_ref().expect("form").field,
        NewItemField::Sprint
    );
    app.view.new_item.as_mut().expect("form").sprint = SprintChoice::Backlog;
    assert!(!packed(&shown_popup(&app, 60, 8)).contains(&packed("new item: no active sprint")));

    // Start: an agent kind is chosen.
    let mut app = test_app();
    app.view.start_form = Some(StartForm {
        item_keys: vec!["S-1".to_string()],
        agent_kind: String::new(),
        fallback: None,
        dry_run: false,
        field: StartField::Start,
        mode: StartMode::Start,
        plan: Vec::new(),
    });
    press(&mut app, &[KeyCode::Enter]);
    assert_eq!(
        app.view.start_form.as_ref().expect("form").field,
        StartField::Agent
    );
    press(&mut app, &[KeyCode::Enter, KeyCode::Enter]);
    assert!(
        !app.view
            .start_form
            .as_ref()
            .is_some_and(|form| form.agent_kind.is_empty())
    );
    assert!(!packed(&shown_popup(&app, 60, 8)).contains(&packed("start: agent kind is required")));

    // Link: a field is typed.
    let mut app = test_app();
    let mut form = LinkForm::new("S-1".to_string(), Default::default());
    form.field = LinkField::Link;
    app.view.link_form = Some(form);
    press(&mut app, &[KeyCode::Enter]);
    assert_eq!(
        app.view.link_form.as_ref().expect("form").field,
        LinkField::Workspace
    );
    type_text(&mut app, "w1");
    reason_gone(&app, "link", "link: provide at least one field");

    // Rework: the reason is written.
    let mut app = test_app();
    let mut form = ReworkForm::new(
        "S-1".to_string(),
        String::new(),
        String::new(),
        Recipient::New,
    );
    form.field = ReworkField::Send;
    app.view.rework_form = Some(form);
    press(&mut app, &[KeyCode::Enter]);
    assert_eq!(
        app.view.rework_form.as_ref().expect("form").field,
        ReworkField::Reason
    );
    type_text(&mut app, "why");
    reason_gone(&app, "rework", "rework: a reason is required");

    // Sprint: the days are changed.
    let mut app = test_app();
    app.view.sprint_form = Some(SprintForm {
        field: SprintField::Start,
        ..SprintForm::new(0, SprintMode::StartNow)
    });
    press(&mut app, &[KeyCode::Enter]);
    assert_eq!(
        app.view.sprint_form.as_ref().expect("form").field,
        SprintField::Days
    );
    press(&mut app, &[KeyCode::Char('7')]);
    reason_gone(&app, "sprint", "start sprint: days must be 1..=31");

    // Edit sprint: the days and then the name are changed.
    let mut app = test_app();
    let sprint = app
        .store
        .start_sprint(app.board.id, "base", 10, None)
        .expect("sprint");
    let mut form = SprintEditForm::new(&sprint);
    form.days = "0".to_string();
    form.field = SprintEditField::Save;
    app.view.sprint_edit_form = Some(form);
    press(&mut app, &[KeyCode::Enter]);
    assert_eq!(
        app.view.sprint_edit_form.as_ref().expect("form").field,
        SprintEditField::Days
    );
    press(&mut app, &[KeyCode::Char('7')]);
    reason_gone(&app, "edit sprint days", "edit sprint: days must be 1..=31");

    let mut form = SprintEditForm::new(&sprint);
    form.name.clear();
    form.field = SprintEditField::Save;
    app.view.sprint_edit_form = Some(form);
    press(&mut app, &[KeyCode::Enter]);
    assert_eq!(
        app.view.sprint_edit_form.as_ref().expect("form").field,
        SprintEditField::Name
    );
    type_text(&mut app, "x");
    reason_gone(
        &app,
        "edit sprint name",
        "edit sprint: name must not be empty",
    );

    // Prompt: a message is written.
    let mut app = test_app();
    app.view.prompt_form = Some(PromptForm::new("S-1".to_string(), String::new()));
    press(&mut app, &[KeyCode::Enter]);
    type_text(&mut app, "hello");
    reason_gone(&app, "prompt", "prompt: a message is required");

    // Rename board: a name is written.
    let mut app = test_app();
    app.view.rename_form = Some(RenameForm::new(""));
    press(&mut app, &[KeyCode::Enter]);
    type_text(&mut app, "x");
    reason_gone(&app, "rename", "rename: name is required");

    // Blocked: the note is written.
    let mut app = test_app();
    app.view.note_form = Some(NoteForm {
        item_key: "S-99".to_string(),
        action: NoteAction::Block,
        text: String::new(),
    });
    press(&mut app, &[KeyCode::Enter]);
    type_text(&mut app, "note");
    reason_gone(&app, "note", "block: item not found: S-99");
}

#[test]
fn resubmitting_an_unchanged_form_shows_the_reason_again() {
    let mut app = test_app();
    app.view.new_item = Some(NewItemForm {
        field: NewItemField::Create,
        ..NewItemForm::default()
    });
    press(&mut app, &[KeyCode::Enter]);
    assert!(
        shown_popup(&app, 60, 8).contains("title is required"),
        "{}",
        shown(&app, 60, 8)
    );

    app.view.new_item.as_mut().expect("form").field = NewItemField::Create;
    press(&mut app, &[KeyCode::Enter]);
    assert!(
        shown_popup(&app, 60, 8).contains("title is required"),
        "{}",
        shown(&app, 60, 8)
    );
    assert_eq!(
        app.view.new_item.as_ref().expect("form").field,
        NewItemField::Title
    );
}

#[test]
fn the_reason_is_in_the_language_of_the_board() {
    for (locale, expected) in [
        (Locale::En, "new item: title is required"),
        (Locale::Zh, "新建工作项：必须填写标题"),
    ] {
        TEST_LOCALE.set(Some(locale));
        let mut app = test_app();
        app.view.new_item = Some(NewItemForm {
            field: NewItemField::Create,
            ..NewItemForm::default()
        });
        press(&mut app, &[KeyCode::Enter]);
        for (width, height) in SIZES {
            let screen = shown(&app, width, height);
            assert!(
                packed(&screen).contains(&packed(expected)),
                "{locale:?} at {width}x{height}: {expected:?} is not on the screen:\n{screen}"
            );
        }
    }
    TEST_LOCALE.set(None);
}

#[test]
fn page_down_scrolls_a_long_reason() {
    let reason = "The new item was not saved, because the database refused it: the title is \
                  already used by another item on this board, choose a different title and try \
                  again";
    let mut app = test_app();
    machine_with_problem(&mut app, reason);
    let first = shown(&app, 60, 8);
    let mut tail: Vec<char> = reason.chars().rev().take(12).collect();
    tail.reverse();
    let tail: String = tail.into_iter().collect();
    assert!(
        !packed(&first).contains(&packed(&tail)),
        "the test needs a reason longer than 60x8:\n{first}"
    );
    press(&mut app, &[KeyCode::PageDown]);
    let after = shown(&app, 60, 8);
    assert!(
        packed(&after).contains(&packed(&tail)),
        "PgDn did not bring the end into sight:\n{after}"
    );
    press(&mut app, &[KeyCode::PageUp]);
    let back = shown(&app, 60, 8);
    assert!(
        packed(&back).contains(&packed("The new item was not saved")),
        "PgUp did not bring the start back:\n{back}"
    );
}

#[test]
fn an_editor_that_failed_says_so_inside_the_form_and_takes_it_back() {
    let mut app = test_app();
    app.view.new_item = Some(NewItemForm {
        field: NewItemField::Description,
        ..NewItemForm::default()
    });
    let target = TextTarget::NewItem(NewItemField::Description);
    app.apply_long_text(
        target,
        EditedText {
            text: "a long description".to_string(),
            failure: Some("editor exited with signal: 9".to_string()),
        },
    );
    assert_eq!(
        app.view.new_item.as_ref().expect("form").field,
        NewItemField::Description
    );
    let error = "your text is in the form, Enter goes on from it: editor exited with signal: 9";
    assert_reason(&app, error, "editor in form");
    assert!(
        shown(&app, 60, 8).contains("Description"),
        "the field with the keys is in sight:\n{}",
        shown(&app, 60, 8)
    );
    app.apply_long_text(
        target,
        EditedText {
            text: "a long description".to_string(),
            failure: None,
        },
    );
    assert!(
        !packed(&shown_popup(&app, 60, 8)).contains(&packed(error)),
        "the reason goes when the editor works again"
    );
}

/// A wrong `$EDITOR` leaves the text as it was. A narrow form covers the status line, and so does
/// the Retrospective.
#[test]
fn an_editor_that_did_not_open_says_so_inside_the_form() {
    let new_item = TextTarget::NewItem(NewItemField::Description);
    let acceptance = TextTarget::NewItem(NewItemField::Acceptance);
    let cases = [
        ('n', new_item, Modal::NewItem),
        ('e', acceptance, Modal::NewItem),
        ('w', TextTarget::Rework, Modal::ReworkForm),
        ('T', TextTarget::Retro, Modal::Retro),
    ];
    for (locale, said) in [(Locale::En, "text edit: "), (Locale::Zh, "编辑长文本：")] {
        TEST_LOCALE.set(Some(locale));
        for (key, target, modal) in cases {
            // A name of its own, because all tests keep what is edited in the same place.
            let mut app = app_in_review(&format!("s413-no-editor-{}", std::process::id()));
            let sprint = app.store.start_sprint(app.board.id, "s1", 7, None);
            sprint.expect("sprint");
            match key {
                'e' => open_form(&mut app),
                _ => press(&mut app, &[KeyCode::Char(key)]),
            }
            assert_eq!(app.view.active_modal(), Some(modal), "{key}");
            let why = "editor exited with exit status: 127";
            app.long_text_failed(target, &anyhow::anyhow!(why));
            let error = packed(&format!("{said}{why}"));
            for (width, height) in [(34, 12), (40, 12), (80, 24)] {
                let inside = shown_popup(&app, width, height);
                assert!(
                    packed(&inside).contains(&error),
                    "{key} at {width}x{height}:\n{}",
                    shown(&app, width, height)
                );
            }
            // The next Enter tries it again with the same text.
            if modal != Modal::Retro {
                press(&mut app, &[KeyCode::Enter]);
                let again = app.take_long_text_request().expect("the editor");
                assert_eq!(again.target, target, "{key}");
            }
            let text = EditedText {
                text: "- done".to_string(),
                failure: None,
            };
            app.apply_long_text(target, text);
            let inside = shown_popup(&app, 80, 24);
            assert!(!packed(&inside).contains(&error), "{key}:\n{inside}");
        }
    }
    TEST_LOCALE.set(None);
}

/// In these, Enter sends the text and does not open the editor again.
#[test]
fn an_editor_that_failed_says_so_where_a_message_or_a_note_is_written() {
    let mut prompt = test_app();
    prompt.view.prompt_form = Some(PromptForm::new("S-1".to_string(), String::new()));
    let mut note = test_app();
    note.view.note_form = Some(NoteForm {
        item_key: "S-1".to_string(),
        action: NoteAction::Block,
        text: String::new(),
    });
    let mut planner = test_app();
    planner.view.planner_open = true;
    for (mut app, target) in [
        (prompt, TextTarget::Prompt),
        (note, TextTarget::Note),
        (planner, TextTarget::Planner),
    ] {
        let case = format!("{target:?}");
        let failed = EditedText {
            text: "two\nlines".to_string(),
            failure: Some("editor exited with signal: 9".to_string()),
        };
        app.apply_long_text(target, failed);
        let screen = shown(&app, 60, 12);
        let error = "your text is still here, a click on it goes on: editor exited with signal: 9";
        assert!(
            packed(&screen).contains(&packed(error)),
            "{case}:\n{screen}"
        );
        assert!(
            screen.contains("two") && screen.contains("lines_"),
            "{case}:\n{screen}"
        );

        // It was not even there, so nothing was written.
        app.long_text_failed(target, &anyhow::anyhow!("no vi"));
        let screen = shown(&app, 60, 12);
        assert!(
            packed(&screen).contains(&packed("text edit: no vi")),
            "{case}:\n{screen}"
        );
        assert!(screen.contains("lines_"), "{case}:\n{screen}");
    }
}

#[test]
fn the_acceptance_question_shows_its_reason_at_every_size() {
    let reason = "S-1 cannot be checked";
    for (width, height) in SIZES {
        let mut view = sample_view();
        let criteria: Vec<String> = (1..=8).map(|n| format!("- criterion {n}")).collect();
        view.items[0].acceptance = Some(criteria.join("\n"));
        view.pending_done = Some("S-1".to_string());
        view.done_obstacle = Some(reason.to_string());
        let cells = screen_cells(width, height, |frame| draw(frame, &view));
        let rows: Vec<String> = cells.iter().map(|row| row.concat()).collect();
        let screen = rows.join("\n");
        assert!(
            packed(&screen).contains(&packed(reason)),
            "{width}x{height}: the reason is not on the screen:\n{screen}"
        );
    }
}
