//! The text inputs: which one has the keyboard, and what it takes.
//!
//! Pasted text goes into that input as a whole and never through
//! [`App::handle_key`], where a line break would submit the form and the rest
//! would be shortcuts.

use super::App;
use super::view::Modal;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Accepts {
    /// Text of several lines.
    Lines,
    /// Text of one line.
    Line,
    /// A number of at most this many digits.
    Digits(usize),
    /// A colour as `#rrggbb`. Its first character takes the place of a name that was chosen.
    Color,
}

/// The text of an input. Typing and pasting follow the same rules.
#[derive(Debug)]
pub(super) struct Input<'a> {
    text: &'a mut String,
    accepts: Accepts,
}

impl<'a> Input<'a> {
    pub(super) fn lines(text: &'a mut String) -> Self {
        let accepts = Accepts::Lines;
        Self { text, accepts }
    }

    pub(super) fn line(text: &'a mut String) -> Self {
        let accepts = Accepts::Line;
        Self { text, accepts }
    }

    pub(super) fn digits(text: &'a mut String, at_most: usize) -> Self {
        let accepts = Accepts::Digits(at_most);
        Self { text, accepts }
    }

    pub(super) fn color(text: &'a mut String) -> Self {
        let accepts = Accepts::Color;
        Self { text, accepts }
    }

    pub(super) fn push(&mut self, character: char) {
        let fits = match self.accepts {
            Accepts::Lines | Accepts::Line => true,
            Accepts::Digits(at_most) => character.is_ascii_digit() && self.text.len() < at_most,
            Accepts::Color if character == '#' => {
                self.text.clear();
                true
            }
            Accepts::Color => {
                let is_number = self.text.starts_with('#') && self.text.len() < "#rrggbb".len();
                is_number && character.is_ascii_hexdigit()
            }
        };
        if fits {
            self.text.push(character);
        }
    }

    pub(super) fn pop(&mut self) {
        if self.accepts == Accepts::Color && !self.text.starts_with('#') {
            // A name goes as a whole.
            self.text.clear();
        }
        self.text.pop();
    }

    pub(super) fn paste(&mut self, pasted: &str) {
        // Many terminals send the line breaks of a paste as Enter would.
        let pasted = pasted.replace("\r\n", "\n").replace('\r', "\n");
        for character in pasted.chars() {
            match (character, self.accepts) {
                ('\n' | '\t', Accepts::Lines) => self.push(character),
                ('\n' | '\t', Accepts::Line) => self.push(' '),
                _ if character.is_control() => {}
                _ => self.push(character),
            }
        }
    }
}

impl App {
    /// Put pasted text into the input that has the keyboard. Without one, nothing
    /// happens.
    pub fn handle_paste(&mut self, pasted: &str) {
        if self.view.filter_mode && !self.has_modal() {
            self.view
                .edit_filter(|filter| Input::line(filter).paste(pasted));
        } else if self.view.active_modal() == Some(Modal::TextBox)
            && let Some(text_box) = &mut self.view.text_box
        {
            text_box.paste(pasted);
        } else if let Some(mut input) = self.focused_input() {
            input.paste(pasted);
        } else {
            return;
        }

        // The rest is what a typed character does, too.
        self.view.clear_status();
        self.view.asks_to_discard = false;
        match self.view.active_modal() {
            Some(Modal::ReworkForm) => {
                if let Some(form) = &self.view.rework_form {
                    form.show_end();
                }
            }
            Some(Modal::Dependencies) => {
                if let Some(picker) = &mut self.view.dependency_picker {
                    picker.filter_changed();
                }
            }
            Some(Modal::Machines) => {
                if let Some(picker) = &mut self.view.machine_picker {
                    picker.input_changed();
                }
            }
            _ => {}
        }
        self.view.prune_form_problems();
    }

    /// The input that typed characters go to; see [`App::handle_key`]. The filter of
    /// the board is not among them, because [`BoardView::edit_filter`] has to change it, and
    /// neither is the Text Box, which has a cursor.
    ///
    /// [`BoardView::edit_filter`]: super::BoardView::edit_filter
    fn focused_input(&mut self) -> Option<Input<'_>> {
        let view = &mut self.view;
        match view.active_modal() {
            Some(modal) if view.form_waits(modal).is_some() => None,
            Some(Modal::Planner) => Some(Input::lines(&mut view.planner.input)),
            Some(Modal::SprintReview) => {
                let feedback = &mut view.sprint_review.as_mut()?.feedback_input;
                feedback.as_mut().map(Input::line)
            }
            Some(Modal::LinkForm) => view.link_form.as_mut()?.input(),
            Some(Modal::ReworkForm) => view.rework_form.as_mut()?.input(),
            Some(Modal::PromptForm) => Some(Input::lines(&mut view.prompt_form.as_mut()?.text)),
            Some(Modal::NoteForm) => Some(Input::lines(&mut view.note_form.as_mut()?.text)),
            Some(Modal::RenameForm) => Some(Input::line(&mut view.rename_form.as_mut()?.text)),
            Some(Modal::NewItem) => view.new_item.as_mut()?.input(),
            Some(Modal::SprintForm) => view.sprint_form.as_mut()?.input(),
            Some(Modal::SprintEditForm) => view.sprint_edit_form.as_mut()?.input(),
            Some(Modal::Dependencies) => {
                Some(Input::line(&mut view.dependency_picker.as_mut()?.filter))
            }
            Some(Modal::Machines) => Some(Input::line(&mut view.machine_picker.as_mut()?.input)),
            Some(Modal::MachineForm) => view.machine_form.as_mut()?.input(),
            None => None,
            // Named one by one, so that a new overlay has to decide.
            Some(
                Modal::PlannerPreview
                | Modal::More
                | Modal::ClickQuestion
                | Modal::TextBox
                | Modal::Help
                | Modal::Burndown
                | Modal::Cfd
                | Modal::Flow
                | Modal::Swimlane
                | Modal::Retro
                | Modal::FollowUps
                | Modal::Standup
                | Modal::ItemDetail
                | Modal::PendingDone
                | Modal::Round
                | Modal::PendingArchive
                | Modal::PendingUnplan
                | Modal::PromptPreview
                | Modal::PendingUnlink
                | Modal::EditConflict
                | Modal::BatchMove
                | Modal::MovePicker
                | Modal::Away
                | Modal::TakeBack
                | Modal::Dropdown
                | Modal::StartForm
                | Modal::PendingCloseSprint
                | Modal::SprintHistory
                | Modal::Boards
                | Modal::Push
                | Modal::EventPrompt
                | Modal::Deleted,
            ) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};

    use super::*;
    use crate::domain::{ScrumEvent, Status};
    use crate::service::parse_plan;
    use crate::tui::app::forms::{
        DependencyPicker, LinkField, LinkForm, MovePicker, NewItemField, NewItemForm, NoteAction,
        NoteForm, PromptForm, RenameForm, ReworkField, ReworkForm, SprintEditField, SprintEditForm,
        SprintField, SprintForm, SprintMode, StartField, StartForm, StartMode,
    };
    use crate::tui::app::test_support::*;
    use crate::tui::app::view::{BoardView, PlannerPreview};
    use crate::tui::ui::StatusText;

    /// Two lines as a terminal sends them, full of shortcuts: `X` closes the
    /// sprint, `y` confirms, `q` quits.
    const PASTED: &str = "Xy 12\r\nq\t3?\r";
    const LINES: &str = "Xy 12\nq\t3?\n";
    const LINE: &str = "Xy 12 q 3? ";

    /// A board with an active sprint and S-1 in Ready.
    fn app() -> App {
        let mut app = test_app();
        app.store
            .start_sprint(app.board.id, "s1", 7, Some("ship"))
            .expect("sprint");
        app.store
            .create_item(app.board.id, &sample_new_item("first"), None)
            .expect("item");
        app.store
            .move_item(app.board.id, "S-1", Status::Ready)
            .expect("move");
        app.reload();
        app.select_item("S-1");
        app
    }

    /// All that a key could change.
    fn state(app: &App) -> String {
        let requests = (
            app.should_quit,
            app.reload_requested,
            &app.edit_requested,
            &app.long_text_request,
            &app.pending_select,
        );
        let sprints = app.store.list_sprints(app.board.id).expect("sprints");
        format!("{:?} {requests:?} {sprints:?}", app.view)
    }

    fn new_item(field: NewItemField) -> NewItemForm {
        NewItemForm {
            field,
            ..NewItemForm::default()
        }
    }

    fn link(field: LinkField) -> LinkForm {
        LinkForm {
            item_key: "S-1".to_string(),
            workspace: String::new(),
            tab: String::new(),
            pane: String::new(),
            agent: String::new(),
            field,
            opened_with: Default::default(),
        }
    }

    fn rework(field: ReworkField) -> ReworkForm {
        ReworkForm {
            field,
            ..ReworkForm::new(
                "S-1".to_string(),
                String::new(),
                String::new(),
                crate::service::Recipient::New,
            )
        }
    }

    fn sprint(field: SprintField) -> SprintForm {
        SprintForm {
            days: String::new(),
            field,
            ..SprintForm::new(7, SprintMode::StartNow)
        }
    }

    fn sprint_edit(field: SprintEditField) -> SprintEditForm {
        SprintEditForm {
            sprint_id: 1,
            name: String::new(),
            days: String::new(),
            goal: String::new(),
            field,
            opened_with: Default::default(),
        }
    }

    fn note(action: NoteAction) -> NoteForm {
        NoteForm {
            item_key: "S-1".to_string(),
            action,
            text: String::new(),
        }
    }

    /// Open an input, paste into it and check what it holds. Nothing else may have
    /// changed, which emptying the input again shows.
    #[track_caller]
    fn check(open: impl Fn(&mut BoardView), text: fn(&mut BoardView) -> &mut String, holds: &str) {
        let mut app = app();
        open(&mut app.view);
        app.view.clear_status();
        assert_eq!(text(&mut app.view), "");
        let before = state(&app);

        app.handle_paste(PASTED);
        assert_eq!(text(&mut app.view), holds);
        // A second paste goes behind the first, like typing.
        app.handle_paste("4");
        assert_eq!(*text(&mut app.view), format!("{holds}4"));

        text(&mut app.view).clear();
        if let Some(form) = &app.view.rework_form {
            assert_eq!(form.scroll.replace(0), u16::MAX, "the end is visible");
        }
        assert_eq!(state(&app), before);
    }

    #[test]
    fn a_paste_keeps_its_lines_where_text_has_several() {
        check(
            |view| view.planner_open = true,
            |view| &mut view.planner.input,
            LINES,
        );
        check(
            |view| {
                view.prompt_form = Some(PromptForm::new("S-1".to_string(), String::new()));
            },
            |view| &mut view.prompt_form.as_mut().unwrap().text,
            LINES,
        );
        for action in [NoteAction::Block, NoteAction::Unblock] {
            check(
                |view| view.note_form = Some(note(action)),
                |view| &mut view.note_form.as_mut().unwrap().text,
                LINES,
            );
        }
        check(
            |view| view.rework_form = Some(rework(ReworkField::Reason)),
            |view| &mut view.rework_form.as_mut().unwrap().text,
            LINES,
        );
        check(
            |view| view.new_item = Some(new_item(NewItemField::Description)),
            |view| &mut view.new_item.as_mut().unwrap().description,
            LINES,
        );
        check(
            |view| view.new_item = Some(new_item(NewItemField::Acceptance)),
            |view| &mut view.new_item.as_mut().unwrap().acceptance,
            LINES,
        );
    }

    #[test]
    fn a_paste_becomes_one_line_where_text_has_one() {
        check(
            |view| view.new_item = Some(new_item(NewItemField::Title)),
            |view| &mut view.new_item.as_mut().unwrap().title,
            LINE,
        );
        check(
            |view| view.new_item = Some(new_item(NewItemField::Labels)),
            |view| &mut view.new_item.as_mut().unwrap().labels,
            LINE,
        );
        check(
            |view| view.rename_form = Some(RenameForm::new("")),
            |view| &mut view.rename_form.as_mut().unwrap().text,
            LINE,
        );
        check(
            |view| view.sprint_form = Some(sprint(SprintField::Goal)),
            |view| &mut view.sprint_form.as_mut().unwrap().goal,
            LINE,
        );
        check(
            |view| view.sprint_edit_form = Some(sprint_edit(SprintEditField::Name)),
            |view| &mut view.sprint_edit_form.as_mut().unwrap().name,
            LINE,
        );
        check(
            |view| view.sprint_edit_form = Some(sprint_edit(SprintEditField::Goal)),
            |view| &mut view.sprint_edit_form.as_mut().unwrap().goal,
            LINE,
        );
        check(
            |view| {
                let item = view.items[0].clone();
                view.dependency_picker = Some(DependencyPicker::new(&item, vec![item.clone()]));
            },
            |view| &mut view.dependency_picker.as_mut().unwrap().filter,
            LINE,
        );
        check(
            |view| view.link_form = Some(link(LinkField::Workspace)),
            |view| &mut view.link_form.as_mut().unwrap().workspace,
            LINE,
        );
        check(
            |view| view.link_form = Some(link(LinkField::Tab)),
            |view| &mut view.link_form.as_mut().unwrap().tab,
            LINE,
        );
        check(
            |view| view.link_form = Some(link(LinkField::Pane)),
            |view| &mut view.link_form.as_mut().unwrap().pane,
            LINE,
        );
        check(
            |view| view.link_form = Some(link(LinkField::Agent)),
            |view| &mut view.link_form.as_mut().unwrap().agent,
            LINE,
        );
    }

    #[test]
    fn a_number_only_takes_the_digits_of_a_paste() {
        check(
            |view| view.sprint_form = Some(sprint(SprintField::Days)),
            |view| &mut view.sprint_form.as_mut().unwrap().days,
            "123",
        );
        check(
            |view| view.sprint_edit_form = Some(sprint_edit(SprintEditField::Days)),
            |view| &mut view.sprint_edit_form.as_mut().unwrap().days,
            "123",
        );
        // Points have at most three digits, pasted or typed.
        let mut app = app();
        app.view.new_item = Some(new_item(NewItemField::Points));
        app.handle_paste("a1\n2\n");
        assert_eq!(app.view.new_item.as_ref().unwrap().points, "12");
        app.handle_paste("345");
        app.handle_key(KeyCode::Char('6'), KeyModifiers::NONE);
        assert_eq!(app.view.new_item.as_ref().unwrap().points, "123");
    }

    #[test]
    fn a_paste_into_the_feedback_does_not_add_it() {
        let mut app = app();
        app.handle_key(KeyCode::Char('I'), KeyModifiers::NONE);
        let feedback = |app: &App| app.view.sprint_review.as_ref()?.feedback_input.clone();
        let before = state(&app);
        app.handle_paste(PASTED);
        assert_eq!(state(&app), before, "nobody is typing feedback");

        app.handle_key(KeyCode::Char('a'), KeyModifiers::NONE);
        app.handle_paste(PASTED);
        assert_eq!(feedback(&app).as_deref(), Some(LINE));
        let items = app.store.list_items(app.board.id, Default::default());
        assert_eq!(items.expect("items").len(), 1);
    }

    #[test]
    fn a_paste_into_the_filter_selects_what_it_finds() {
        let mut app = app();
        app.store
            .create_item(app.board.id, &sample_new_item("second"), None)
            .expect("item");
        app.store
            .move_item(app.board.id, "S-2", Status::Ready)
            .expect("move");
        app.reload();
        app.select_item("S-2");
        assert_eq!(app.view.selected_row, 1);

        app.view.filter_mode = true;
        app.handle_paste("first\n");
        assert_eq!(app.view.filter, "first ");
        assert!(app.view.filter_mode, "still typing");
        // The blank of the line break does not keep it from matching.
        assert_eq!(app.view.selected_item().expect("a match").key, "S-1");

        app.view.filter.clear();
        app.handle_paste("one\ntwo");
        assert_eq!(app.view.filter, "one two");
        assert!(app.view.selected_item().is_none());
    }

    #[test]
    fn a_paste_without_an_input_changes_nothing() {
        type Open = fn(&mut App);
        let places: Vec<(&str, Open)> = vec![
            ("the board", |_| {}),
            ("help", |app| app.view.help_open = true),
            ("the details", |app| {
                app.handle_key(KeyCode::Enter, KeyModifiers::NONE)
            }),
            ("the standup", |app| {
                app.handle_key(KeyCode::Char('t'), KeyModifiers::NONE)
            }),
            ("the retrospective", |app| {
                app.handle_key(KeyCode::Char('T'), KeyModifiers::NONE)
            }),
            ("the sprints", |app| {
                app.handle_key(KeyCode::Char('V'), KeyModifiers::NONE)
            }),
            ("closing the sprint", |app| {
                app.handle_key(KeyCode::Char('X'), KeyModifiers::NONE)
            }),
            ("the question about the events", |app| {
                let sprint = app.view.sprint.clone().expect("a sprint");
                app.ask_about(&sprint, ScrumEvent::SprintReview, None);
            }),
            ("the Done dialog", |app| {
                app.view.pending_done = Some("S-1".to_string())
            }),
            ("unlinking", |app| {
                app.view.pending_unlink = Some("S-1".to_string())
            }),
            ("moving", |app| {
                app.view.move_picker = Some(MovePicker {
                    item_key: "S-1".to_string(),
                    from: Status::Ready,
                    options: vec![Status::Backlog, Status::Cancelled],
                    selected: 0,
                });
            }),
            ("the plan over the planner", |app| {
                let plan = r#"{"goal":"g","days":7,"items":[{"title":"t"}]}"#;
                app.view.planner_open = true;
                app.view.planner_preview = Some(PlannerPreview {
                    plan: parse_plan(plan, 14).expect("plan"),
                    warnings: Vec::new(),
                    scroll: Default::default(),
                });
            }),
            ("a list over a form", |app| {
                app.view.new_item = Some(new_item(NewItemField::Kind));
                app.open_dropdown();
            }),
            ("starting an agent", |app| {
                app.view.start_form = Some(StartForm {
                    item_keys: vec!["S-1".to_string()],
                    agent_kind: "claude".to_string(),
                    fallback: None,
                    dry_run: false,
                    field: StartField::Start,
                    mode: StartMode::Start,
                    plan: Vec::new(),
                });
            }),
            ("the kind of an item", |app| {
                app.view.new_item = Some(new_item(NewItemField::Kind))
            }),
            ("the button of an item", |app| {
                app.view.new_item = Some(new_item(NewItemField::Create))
            }),
            ("the button of a link", |app| {
                app.view.link_form = Some(link(LinkField::Link))
            }),
            ("the button of a Rework", |app| {
                app.view.rework_form = Some(rework(ReworkField::Send))
            }),
            ("the mode of a sprint", |app| {
                app.view.sprint_form = Some(sprint(SprintField::Mode))
            }),
            ("the button of a sprint", |app| {
                app.view.sprint_edit_form = Some(sprint_edit(SprintEditField::Save));
            }),
        ];
        for (place, open) in places {
            let mut app = app();
            open(&mut app);
            app.view
                .info(StatusText::verbatim("what the last action came to"));
            let before = state(&app);
            app.handle_paste(PASTED);
            assert_eq!(state(&app), before, "{place}");
        }
    }

    #[test]
    fn a_paste_brings_no_control_characters_along() {
        let mut app = app();
        app.view.prompt_form = Some(PromptForm::new("S-1".to_string(), String::new()));
        app.handle_paste("\x1b[31m红\x1b[0m\x07\n\x7f好");
        assert_eq!(app.view.prompt_form.unwrap().text, "[31m红[0m\n好");
    }

    #[test]
    fn enter_still_submits_after_a_paste() {
        let mut app = app();
        app.view.rename_form = Some(RenameForm::new(""));
        app.handle_paste("new\nname\n");
        assert!(app.view.rename_form.is_some());
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.view.rename_form.is_none());
        assert_eq!(app.board.name, "new name");
    }
}
