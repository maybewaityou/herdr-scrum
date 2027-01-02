//! What a click on a key asks first, if the key acts at once and `Ctrl-Z` cannot take it back, or
//! if it opens the human's editor.
//!
//! A finger easily comes down in the wrong place, and without a keyboard nobody can save in the
//! editor or leave it. Who presses the key has meant it, so the keyboard is asked nothing. Keys
//! that only show something, open a form or a question, or answer one do for a click what they
//! always do.

use crossterm::event::{KeyCode, KeyModifiers};

use super::App;
use super::away::is_away_key;
use super::forms::{
    LinkField, NewItemField, NoteAction, ReworkField, SprintEditField, SprintField, SprintMode,
    StartField, StartMode,
};
use super::items::note_action_for_move;
use super::keymap::KeyAction;
use super::machine_form::MachineField;
use super::machines::{MachineChoice, MachinePicker};
use super::view::{ChatRole, Modal};
use crate::domain::{Item, Status};
use crate::service::increment::review_doc_path;
use crate::service::retro::retro_doc_path;
use crate::service::{editor_name, scope_change};
use crate::tui::ui::{self, StatusText, status_text};

/// The answer that opens a form on the board instead of the editor.
pub const EDIT_ON_BOARD: KeyCode = KeyCode::Char('b');

/// The question before a click does what its key does.
#[derive(Debug, Clone, PartialEq)]
pub struct ClickQuestion {
    pub text: StatusText,
    /// What yes does, in the words of the footer.
    pub yes: &'static str,
    pub key: (KeyCode, KeyModifiers),
    /// The overlay that the click was in.
    pub over: Option<Modal>,
    /// Whether the key opens an item in the editor, which a form on the board can do as well.
    pub has_form: bool,
}

impl App {
    /// A click on something that stands for a key.
    pub(super) fn click_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        // What was on the screen may be gone; then the key does nothing either.
        if let Some(question) = self.question_before(code, modifiers)
            && !self.notice_deleted_boards()
        {
            self.view.clear_status();
            self.view.asks_to_discard = false;
            self.view.click_question = Some(question);
            self.let_go_of_scroll();
            return;
        }
        let quits = self.should_quit;
        self.handle_key(code, modifiers);
        // The board may have changed since the footer said what the key does. Without a keyboard,
        // nobody gets back to a board that is closed.
        self.should_quit = quits;
    }

    /// The second click of a double click, on what does the same as this key. Two clicks on the
    /// button of a form are not a slip. In the lists of the columns they ask all the same, because
    /// an accepted item does not come back, and so they do before the editor.
    pub(super) fn double_click_key(&mut self, code: KeyCode) {
        let modifiers = KeyModifiers::NONE;
        let is_list_of_columns = matches!(
            self.view.active_modal(),
            Some(Modal::MovePicker | Modal::BatchMove)
        );
        if is_list_of_columns || self.question_before_editing(code, modifiers).is_some() {
            self.click_key(code, modifiers);
        } else {
            self.handle_key(code, modifiers);
        }
    }

    pub(super) fn key_click_question(&mut self, code: KeyCode) {
        if self.view.keymap.is_quit(code) || matches!(code, KeyCode::Char('n' | 'N') | KeyCode::Esc)
        {
            self.view.click_question = None;
            return;
        }
        let asked = self.view.click_question.as_ref();
        let in_form = asked.is_some_and(|asked| asked.has_form) && code == EDIT_ON_BOARD;
        if !in_form && !matches!(code, KeyCode::Char('y' | 'Y')) {
            return;
        }
        let Some(asked) = self.view.click_question.take() else {
            return;
        };
        if self.view.active_modal() != asked.over {
            self.view.error(status_text!(
                "nothing was done: something else is open by now"
            ));
            return;
        }
        let (code, modifiers) = asked.key;
        match self.question_before(code, modifiers) {
            // The board has changed, and this is not what the human has agreed to.
            Some(now) if now.text != asked.text => self.view.click_question = Some(now),
            _ => self.dispatch_key(code, modifiers),
        }
        // The key has found out whether the item can be edited now, and only asks for the editor.
        if in_form && let Some(key) = self.take_edit_request() {
            self.open_edit_form(&key);
        }
    }

    /// What to ask before a click presses this key. `None` if it can do so at once.
    fn question_before(&self, code: KeyCode, modifiers: KeyModifiers) -> Option<ClickQuestion> {
        let over = self.view.active_modal();
        let asks = self.question_before_editing(code, modifiers);
        let (text, yes) = asks.or_else(|| match over {
            None => self.question_on_the_board(code, modifiers),
            Some(modal) => self.question_in(modal, code, modifiers),
        })?;
        Some(ClickQuestion {
            text,
            yes,
            key: (code, modifiers),
            over,
            has_form: self.item_for_editor(code, modifiers).is_some(),
        })
    }

    /// The item that this key opens in the human's editor.
    fn item_for_editor(&self, code: KeyCode, modifiers: KeyModifiers) -> Option<&str> {
        let view = &self.view;
        match (view.active_modal(), code) {
            (None | Some(Modal::ItemDetail), KeyCode::Char(character))
                if !view.filter_mode && modifiers.is_empty() =>
            {
                let is_edit = view.keymap.action_for(character) == Some(KeyAction::Edit);
                let can_edit = is_edit && !view.read_only() && view.offers(KeyAction::Edit);
                let detail = view.item_detail.as_ref().map(|detail| &detail.item);
                // The key says that one in the archive has to be restored first.
                let item = detail.or_else(|| view.selected_item());
                let item = item.filter(|_| can_edit)?;
                // If others have changed the same, it only shows that.
                let opens = item.archived_at.is_none() && !self.has_conflict(&item.key);
                opens.then_some(&item.key)
            }
            (Some(Modal::EditConflict), KeyCode::Char('e')) => {
                Some(&view.conflict.as_ref()?.item_key)
            }
            _ => None,
        }
    }

    /// Everything that opens the human's editor is here, also what two clicks do.
    fn question_before_editing(
        &self,
        code: KeyCode,
        modifiers: KeyModifiers,
    ) -> Option<(StatusText, &'static str)> {
        if let Some(key) = self.item_for_editor(code, modifiers) {
            let text = status_text!(
                "Edit {}? The editor is {}: without a keyboard you cannot save there or come back \
                 to the board.",
                key,
                editor_name()
            );
            return Some((text, "Open in editor"));
        }
        let view = &self.view;
        let what = match view.active_modal() {
            Some(modal) if view.form_waits(modal).is_some() => return None,
            None => {
                let KeyCode::Char(character) = code else {
                    return None;
                };
                if view.filter_mode || !modifiers.is_empty() {
                    return None;
                }
                match view.keymap.action_for(character)? {
                    KeyAction::EditConfig => status_text!("Edit {}?", "config.toml"),
                    _ => return None,
                }
            }
            // A click on the field or on the hint for Enter opens this one, and not the editor.
            Some(Modal::TextBox)
                if code == KeyCode::Char('e') && modifiers.contains(KeyModifiers::CONTROL) =>
            {
                status_text!("Edit this text?")
            }
            Some(Modal::Retro) => {
                let retro = view.retro.as_ref()?;
                match code {
                    _ if retro.existing.is_some() => return None,
                    KeyCode::Char('e') => status_text!("Edit the notes?"),
                    // A draft goes through the editor before it is written.
                    KeyCode::Char('w') if retro.work.unedited_draft => {
                        status_text!("Edit the draft first?")
                    }
                    _ => return None,
                }
            }
            _ => return None,
        };
        let text = status_text!(
            "{} This opens {}. Without a keyboard you cannot save there or come back to the board.",
            what,
            editor_name()
        );
        Some((text, "Edit"))
    }

    fn question_on_the_board(
        &self,
        code: KeyCode,
        modifiers: KeyModifiers,
    ) -> Option<(StatusText, &'static str)> {
        let KeyCode::Char(character) = code else {
            return None;
        };
        if self.view.filter_mode || !modifiers.is_empty() || self.view.read_only() {
            return None;
        }
        if self.is_joined() && self.view.marked.len() > 1 {
            // The key says that another Machine is not asked for this.
            return None;
        }
        match self.view.keymap.action_for(character)? {
            KeyAction::Archive => self.question_before_archiving(),
            KeyAction::Plan => self.question_before_planning(),
            _ => None,
        }
    }

    fn question_before_archiving(&self) -> Option<(StatusText, &'static str)> {
        let view = &self.view;
        let marked = view
            .items
            .iter()
            .filter(|item| view.marked.contains(&item.key));
        let (archived, others): (Vec<_>, Vec<_>) =
            marked.partition(|item| item.archived_at.is_some());
        if others.iter().any(|item| item.status.is_in_flight()) {
            // The key asks about these.
            return None;
        }
        let named = |items: &[&Item]| {
            let keys: Vec<&str> = items.iter().map(|item| item.key.as_str()).collect();
            named(&keys)
        };
        match (archived.is_empty(), others.is_empty()) {
            (true, true) => None,
            (true, false) => Some((status_text!("Archive {}?", named(&others)), "Archive")),
            (false, true) => Some((status_text!("Restore {}?", named(&archived)), "Restore")),
            (false, false) => Some((
                status_text!(
                    "Restore {} and archive {}?",
                    named(&archived),
                    named(&others)
                ),
                "Restore",
            )),
        }
    }

    fn question_before_planning(&self) -> Option<(StatusText, &'static str)> {
        let keys: Vec<String> = self.view.marked.iter().cloned().collect();
        let sprint = self.store.current_sprint(self.board.id).ok().flatten()?;
        let change = scope_change(&self.store, &self.board, &sprint, &keys).ok()?;
        if change.items.is_empty() || !change.in_flight_leaving().is_empty() {
            // The key says why not, or asks.
            return None;
        }
        let keys: Vec<&str> = change.items.iter().map(|item| item.key.as_str()).collect();
        Some(if change.to_sprint {
            let text = status_text!("Put {} into {}?", named(&keys), sprint.name);
            (text, "To sprint")
        } else {
            let text = status_text!("Return {} to the backlog?", named(&keys));
            (text, "To backlog")
        })
    }

    fn question_in(
        &self,
        modal: Modal,
        code: KeyCode,
        modifiers: KeyModifiers,
    ) -> Option<(StatusText, &'static str)> {
        let view = &self.view;
        let is_enter = code == KeyCode::Enter;
        match modal {
            _ if view.form_waits(modal).is_some() => None,
            Modal::EditConflict if code == KeyCode::Char('x') => {
                let key = &view.conflict.as_ref()?.item_key;
                let text = status_text!("Discard what you wrote about {}?", key);
                Some((text, "Discard mine"))
            }
            Modal::MovePicker if is_enter => self.question_before_moving(),
            Modal::BatchMove if is_enter => {
                let picker = view.batch_move.as_ref()?;
                let target = ui::status_label(*picker.options.get(picker.selected)?);
                let items = named(&picker.item_keys);
                Some((status_text!("Move {} to {}?", items, target), "Move"))
            }
            Modal::Machines if is_enter => self.question_before_assigning(),
            Modal::Machines if is_away_key(code, modifiers) => {
                let name = view
                    .machine_picker
                    .as_ref()
                    .and_then(MachinePicker::known)?;
                self.question_before_calling_back(name)
            }
            Modal::TakeBack if is_away_key(code, modifiers) => {
                let there = view.take_back.as_ref()?.there.as_ref()?;
                self.question_before_calling_back(&there.machine)
            }
            Modal::Dependencies if code == KeyCode::Char(' ') => {
                let picker = view.dependency_picker.as_ref()?;
                let blocker = *picker.shown().get(picker.selected)?;
                let (item, other) = (&picker.item_key, &blocker.key);
                Some(if view.depends_on(picker.item_id, blocker.id) {
                    let text = status_text!("Let {} no longer depend on {}?", item, other);
                    (text, "Remove")
                } else {
                    (status_text!("Let {} depend on {}?", item, other), "Add")
                })
            }
            Modal::FollowUps => {
                let selected = view.selected_follow_up()?;
                let follow_up = view.listed_follow_ups()[selected];
                let id = follow_up.id;
                match code {
                    // It is filed already, which the key says.
                    _ if follow_up.filed_as.is_some() => None,
                    KeyCode::Char('n') => Some((
                        status_text!("Make an item of follow-up #{}?", id),
                        "New item from it",
                    )),
                    KeyCode::Char('x') => {
                        Some((status_text!("Dismiss follow-up #{}?", id), "Dismiss"))
                    }
                    _ => None,
                }
            }
            Modal::Standup if code == KeyCode::Char('w') => Some((
                status_text!("Write the standup into a file?"),
                "Write Markdown",
            )),
            Modal::SprintReview => self.question_in_sprint_review(code),
            Modal::Retro => self.question_in_retro(code),
            Modal::Planner => self.question_in_planner(code),
            _ if is_enter => self.question_before_submitting(modal),
            _ => None,
        }
    }

    fn question_before_moving(&self) -> Option<(StatusText, &'static str)> {
        let picker = self.view.move_picker.as_ref()?;
        let target = *picker.options.get(picker.selected)?;
        let key = &picker.item_key;
        let item = self.store.get_item(self.board.id, key).ok().flatten()?;
        let asks_for_note = note_action_for_move(item.status, target).is_some();
        if asks_for_note || self.can_undo_move(&item, target) {
            return None;
        }
        Some(if target == Status::Done {
            (status_text!("Accept {} as Done?", key), "Accept")
        } else {
            let target = ui::status_label(target);
            (status_text!("Move {} to {}?", key, target), "Move")
        })
    }

    fn question_before_assigning(&self) -> Option<(StatusText, &'static str)> {
        let picker = self.view.machine_picker.as_ref()?;
        let items = named(&picker.item_keys);
        let choices = picker.choices();
        let text = match choices.get(picker.selected)? {
            MachineChoice::Known(name) | MachineChoice::New(name) => {
                status_text!("Assign {} to {}?", items, self.view.display_name(name))
            }
            MachineChoice::Nobody => status_text!("Cancel the assignment of {}?", items),
        };
        Some((text, "Assign"))
    }

    /// A Machine that is not away is asked about by the key.
    fn question_before_calling_back(&self, name: &str) -> Option<(StatusText, &'static str)> {
        let machine = self.view.hub.as_ref()?.machine(name)?;
        machine.away.as_ref()?;
        let shown = self.view.display_name(name);
        let text = status_text!("Is {} back? It gets items again then.", shown);
        Some((text, "It is back"))
    }

    fn question_in_sprint_review(&self, code: KeyCode) -> Option<(StatusText, &'static str)> {
        let review = self.view.sprint_review.as_ref()?;
        if let Some(feedback) = &review.feedback_input {
            let adds = code == KeyCode::Enter && !feedback.trim().is_empty();
            let text = status_text!("Add this feedback to the Product Backlog?");
            return adds.then_some((text, "Add"));
        }
        let path = review_doc_path(&self.board, &review.review.sprint)?;
        // The key asks what to do about a document that exists.
        let writes = code == KeyCode::Char('w') && path.symlink_metadata().is_err();
        let text = status_text!("Write the document of the Sprint Review?");
        (writes && review.existing.is_none()).then_some((text, "Write docs/review"))
    }

    fn question_in_retro(&self, code: KeyCode) -> Option<(StatusText, &'static str)> {
        let retro = self.view.retro.as_ref()?;
        if retro.existing.is_some() {
            return None;
        }
        match code {
            KeyCode::Char('d') if !retro.work.drafting => {
                Some((status_text!("Have the planner draft the notes?"), "Draft"))
            }
            KeyCode::Char('w') => {
                let path = retro_doc_path(&self.board, &retro.retro.sprint)?;
                let text = status_text!("Write the document of the Retrospective?");
                path.symlink_metadata().is_err().then_some((text, "Write"))
            }
            _ => None,
        }
    }

    fn question_in_planner(&self, code: KeyCode) -> Option<(StatusText, &'static str)> {
        let planner = &self.view.planner;
        match code {
            KeyCode::Enter if !planner.busy && !planner.input.trim().is_empty() => {
                Some((status_text!("Send this message to the planner?"), "Send"))
            }
            KeyCode::Char('g') if !planner.busy => {
                // Without these, the key says what is missing or in the way.
                let mut messages = planner.messages.iter();
                let has_begun = messages.any(|message| message.role == ChatRole::User);
                let text = status_text!("Have the planner write the plan?");
                (has_begun && self.view.sprint.is_none()).then_some((text, "Generate plan"))
            }
            KeyCode::Char('l') => Some((
                status_text!("Clear the chat with the planner, and what is not sent yet?"),
                "Clear chat",
            )),
            _ => None,
        }
    }

    /// Enter on the button of a form. In the fields, it does nothing that is saved.
    fn question_before_submitting(&self, modal: Modal) -> Option<(StatusText, &'static str)> {
        let view = &self.view;
        match modal {
            Modal::StartForm => {
                let form = view.start_form.as_ref()?;
                if form.field != StartField::Start || form.dry_run {
                    return None;
                }
                let items = named(&form.keys_to_start());
                Some(if form.mode == StartMode::Review {
                    (status_text!("Start the review of {}?", items), "Start")
                } else if form.only_queues() {
                    let text = status_text!("Put {} in the queue?", items);
                    (text, "Put in the queue")
                } else {
                    (status_text!("Start {}?", items), "Start")
                })
            }
            Modal::NewItem => {
                let form = view.new_item.as_ref()?;
                let submits = form.field == NewItemField::Create && !form.title.trim().is_empty();
                submits.then(|| match form.edited_key() {
                    Some(key) => (status_text!("Save the changes to {}?", key), "Save"),
                    None => (status_text!("Create this item?"), "Create item"),
                })
            }
            Modal::LinkForm => {
                let form = view.link_form.as_ref()?;
                let links = form.field == LinkField::Link;
                links.then(|| (status_text!("Link {}?", form.item_key), "Link"))
            }
            Modal::ReworkForm => {
                let form = view.rework_form.as_ref()?;
                let sends = form.field == ReworkField::Send && !form.text.trim().is_empty();
                let text = || status_text!("Return {} for rework?", form.item_key);
                sends.then(|| (text(), "Return for rework"))
            }
            Modal::PromptForm => {
                let form = view.prompt_form.as_ref()?;
                let text = || status_text!("Send this message to the agent of {}?", form.item_key);
                (!form.text.trim().is_empty()).then(|| (text(), "Send"))
            }
            Modal::NoteForm => {
                let form = view.note_form.as_ref()?;
                Some(match form.action {
                    NoteAction::Block => (status_text!("Block {}?", form.item_key), "Block"),
                    NoteAction::Unblock => (status_text!("Unblock {}?", form.item_key), "Unblock"),
                })
            }
            Modal::RenameForm => {
                let name = view.rename_form.as_ref()?.text.trim();
                let text = || status_text!("Rename the board to {}?", name);
                (!name.is_empty()).then(|| (text(), "Save"))
            }
            Modal::SprintForm => {
                let form = view.sprint_form.as_ref()?;
                (form.field == SprintField::Start).then(|| match form.mode {
                    SprintMode::StartNow => (status_text!("Start this sprint?"), "Start sprint"),
                    SprintMode::PlanOnly => (status_text!("Plan this sprint?"), "Plan sprint"),
                })
            }
            Modal::SprintEditForm => {
                let form = view.sprint_edit_form.as_ref()?;
                let saves = form.field == SprintEditField::Save;
                saves.then(|| (status_text!("Save the changes to this sprint?"), "Save"))
            }
            Modal::MachineForm => {
                let form = view.machine_form.as_ref()?;
                let saves = form.field == MachineField::Save && form.is_changed();
                let text = || status_text!("Save how {} looks?", form.machine);
                saves.then(|| (text(), "Save"))
            }
            _ => None,
        }
    }
}

/// The key of an item, or how many there are.
fn named<T: AsRef<str>>(keys: &[T]) -> StatusText {
    match keys {
        [key] => StatusText::verbatim(key.as_ref()),
        keys => status_text!("{} item(s)", keys.len()),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use ratatui::layout::{Position, Rect};

    use super::super::forms::{
        LinkForm, NewItemForm, NoteForm, PromptForm, RenameForm, ReworkForm, SprintEditForm,
        SprintForm,
    };
    use super::super::test_support::*;
    use super::*;
    use crate::service::Recipient;
    use crate::tui::app::{SpawnKind, Target, TextTarget};
    use crate::tui::ui::in_chinese;

    const SCREEN: Rect = Rect::new(0, 0, 200, 40);

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(code, KeyModifiers::NONE);
    }

    fn status_of(app: &App, key: &str) -> Status {
        let item = app.store.get_item(app.board.id, key).expect("read");
        item.expect("item").status
    }

    fn is_archived(app: &App, key: &str) -> bool {
        let item = app.store.get_item(app.board.id, key).expect("read");
        item.expect("item").archived_at.is_some()
    }

    /// S-1 in this status, and selected.
    fn with_item(way: &[Status]) -> App {
        let mut app = test_app();
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("work"), None);
        let key = item.expect("item").key;
        for status in way {
            app.store
                .move_item(app.board.id, &key, *status)
                .expect("move");
        }
        app.reload();
        app.select_item(&key);
        app
    }

    /// A finger on the board, which rests between two taps.
    struct Finger {
        app: App,
        now: Instant,
    }

    impl Finger {
        fn on(app: App) -> Self {
            let now = Instant::now();
            Self { app, now }
        }

        /// Tap on the hint that says this.
        fn tap(&mut self, does: &str) {
            let hints = hints_on(&self.app, SCREEN);
            let does = does.replace(' ', "");
            let hint = hints.iter().find(|hint| hint.does == does);
            let x = hint.unwrap_or_else(|| panic!("{does}: {hints:?}")).middle();
            self.tap_at(Position::new(x, SCREEN.height - 1));
        }

        /// Where this is above the last line.
        fn place_of(&self, target: Target) -> Position {
            let _ = hints_on(&self.app, SCREEN);
            let targets = self.app.view.targets.borrow();
            let above = Rect::new(0, 0, SCREEN.width, SCREEN.height - 1);
            let mut at = above.positions();
            let at = at.find(|at| targets.at(at.x, at.y) == Some(target));
            at.unwrap_or_else(|| panic!("no {target:?}"))
        }

        /// Tap on the button for this key.
        fn answer(&mut self, code: KeyCode) {
            self.tap_at(self.place_of(Target::Key(code, KeyModifiers::NONE)));
        }

        fn tap_at(&mut self, at: Position) {
            self.now += Duration::from_secs(1);
            click_on(&mut self.app, SCREEN, at.into(), self.now);
        }

        /// The second tap comes soon after the first one.
        fn tap_twice(&mut self, target: Target) {
            let at = self.place_of(target);
            self.tap_at(at);
            assert_eq!(self.asks(), None, "one tap only selects");
            assert!(self.tap_soon(at));
        }

        fn tap_soon(&mut self, at: Position) -> bool {
            self.now += Duration::from_millis(200);
            click_on(&mut self.app, SCREEN, at.into(), self.now)
        }

        /// However often the finger trembles, and wherever it comes down.
        fn assert_soon_is_no_answer(&mut self) {
            let asked = self.asks().expect("a question");
            for code in [KeyCode::Char('y'), KeyCode::Esc, KeyCode::Char('y')] {
                let at = self.place_of(Target::Key(code, KeyModifiers::NONE));
                assert!(!self.tap_soon(at), "{asked}");
                assert_eq!(self.asks().as_ref(), Some(&asked));
            }
        }

        fn asks(&self) -> Option<String> {
            let question = self.app.view.click_question.as_ref();
            question.map(|question| question.text.to_string())
        }
    }

    #[test]
    fn a_click_asks_before_it_archives_and_the_key_does_not() {
        let marked = || {
            let mut app = with_item(&[]);
            press(&mut app, KeyCode::Char(' '));
            app
        };
        let mut finger = Finger::on(marked());
        finger.tap("Archive");
        assert_eq!(finger.asks().as_deref(), Some("Archive S-1?"));
        assert!(!is_archived(&finger.app, "S-1"));

        finger.answer(KeyCode::Esc);
        assert_eq!(finger.asks(), None);
        assert!(!is_archived(&finger.app, "S-1"));
        assert_eq!(finger.app.view.marked.len(), 1, "the marks are still there");

        finger.tap("Archive");
        finger.answer(KeyCode::Char('y'));
        assert_eq!(finger.asks(), None);
        assert!(is_archived(&finger.app, "S-1"));

        let mut app = marked();
        press(&mut app, KeyCode::Char('A'));
        assert!(app.view.click_question.is_none());
        assert!(is_archived(&app, "S-1"));
    }

    #[test]
    fn the_question_about_a_click_is_answered_with_keys_as_well() {
        let mut app = with_item(&[]);
        press(&mut app, KeyCode::Char(' '));
        for (code, archives) in [
            (KeyCode::Char('n'), false),
            (KeyCode::Char('q'), false),
            (KeyCode::Esc, false),
            (KeyCode::Char('y'), true),
        ] {
            app.click_key(KeyCode::Char('A'), KeyModifiers::NONE);
            assert!(app.view.click_question.is_some());
            press(&mut app, KeyCode::Char('j'));
            assert!(app.view.click_question.is_some(), "no answer");
            press(&mut app, code);
            assert!(app.view.click_question.is_none(), "{code:?}");
            assert_eq!(is_archived(&app, "S-1"), archives, "{code:?}");
            assert!(!app.should_quit);
        }
    }

    /// In the list of the columns, Done is where the item is accepted.
    #[test]
    fn a_click_asks_before_it_accepts_and_the_key_does_not() {
        let at_done = || {
            let mut app = with_item(&[Status::Ready, Status::InProgress, Status::Review]);
            press(&mut app, KeyCode::Char('m'));
            let picker = app.view.move_picker.as_mut().expect("the list");
            let done = picker.options.iter().position(|it| *it == Status::Done);
            picker.selected = done.expect("Done");
            app
        };
        let mut finger = Finger::on(at_done());
        finger.tap("Move");
        assert_eq!(finger.asks().as_deref(), Some("Accept S-1 as Done?"));
        assert_eq!(status_of(&finger.app, "S-1"), Status::Review);
        finger.answer(KeyCode::Esc);
        assert!(finger.app.view.move_picker.is_some(), "back in the list");
        // The gate before Done works in the background, and this only waits for its start.
        let accepts = |app: &App| app.starting.get("S-1") == Some(&SpawnKind::Finalize);
        assert!(!accepts(&finger.app));
        finger.tap("Move");
        finger.assert_soon_is_no_answer();
        finger.answer(KeyCode::Char('y'));
        assert!(accepts(&finger.app), "{}", finger.app.view.status);

        // Two quick taps on the entry ask as well.
        let mut finger = Finger::on(at_done());
        let picker = finger.app.view.move_picker.as_mut().expect("the list");
        let done = Target::Entry(std::mem::take(&mut picker.selected));
        assert_ne!(done, Target::Entry(0));
        finger.tap_twice(done);
        assert_eq!(finger.asks().as_deref(), Some("Accept S-1 as Done?"));
        finger.assert_soon_is_no_answer();
        assert!(!accepts(&finger.app));
        finger.answer(KeyCode::Esc);
        assert!(finger.app.view.move_picker.is_some(), "back in the list");
        finger.tap_twice(done);
        finger.answer(KeyCode::Char('y'));
        assert!(accepts(&finger.app), "{}", finger.app.view.status);

        let mut app = at_done();
        press(&mut app, KeyCode::Enter);
        assert!(app.view.click_question.is_none());
        assert!(accepts(&app), "{}", app.view.status);
    }

    /// `Ctrl-Z` takes it back, so a question would only be in the way.
    #[test]
    fn a_click_does_not_ask_before_a_move_that_can_be_undone() {
        let mut app = with_item(&[]);
        press(&mut app, KeyCode::Char('m'));
        let picker = app.view.move_picker.as_mut().expect("the list");
        let ready = picker.options.iter().position(|it| *it == Status::Ready);
        picker.selected = ready.expect("Ready");
        let mut finger = Finger::on(app);
        finger.tap("Move");
        assert_eq!(finger.asks(), None);
        assert_eq!(status_of(&finger.app, "S-1"), Status::Ready);
        finger
            .app
            .handle_key(KeyCode::Char('z'), KeyModifiers::CONTROL);
        assert_eq!(status_of(&finger.app, "S-1"), Status::Backlog);
    }

    /// The other moves that the hint asks about: of an item with an agent, and of several at once.
    #[test]
    fn two_clicks_in_a_list_of_columns_ask_what_the_hint_there_does() {
        let with_agent = || {
            let mut app = with_item(&[Status::Ready, Status::InProgress]);
            let linked = app
                .store
                .link_item(app.board.id, "S-1", None, None, None, Some("dev"));
            linked.expect("link");
            app.reload();
            app.select_item("S-1");
            press(&mut app, KeyCode::Char('m'));
            app
        };
        let marked = || {
            let mut app = with_item(&[]);
            press(&mut app, KeyCode::Char(' '));
            press(&mut app, KeyCode::Char('m'));
            app
        };
        let list = |app: &App| {
            let view = &app.view;
            let several = view.batch_move.as_ref().map(|it| it.options.clone());
            several.or_else(|| view.move_picker.as_ref().map(|it| it.options.clone()))
        };
        let opens: [(&dyn Fn() -> App, _, _); 2] = [
            (&with_agent, Modal::MovePicker, Status::Ready),
            (&marked, Modal::BatchMove, Status::Ready),
        ];
        for (open, modal, target) in opens {
            let mut finger = Finger::on(open());
            assert_eq!(finger.app.view.active_modal(), Some(modal));
            let before = status_of(&finger.app, "S-1");
            let options = list(&finger.app).expect("the list");
            let row = options.iter().position(|it| *it == target);
            let entry = Target::Entry(row.expect("the column"));
            finger.tap_twice(entry);
            assert_eq!(finger.asks().as_deref(), Some("Move S-1 to Ready?"));
            finger.assert_soon_is_no_answer();
            finger.answer(KeyCode::Esc);
            assert_eq!(finger.app.view.active_modal(), Some(modal));
            assert_eq!(status_of(&finger.app, "S-1"), before);
            finger.tap_twice(entry);
            finger.answer(KeyCode::Char('y'));
            assert_eq!(status_of(&finger.app, "S-1"), target, "{modal:?}");

            let mut app = open();
            (0..row.expect("the column")).for_each(|_| press(&mut app, KeyCode::Down));
            press(&mut app, KeyCode::Enter);
            assert!(app.view.click_question.is_none());
            assert_eq!(status_of(&app, "S-1"), target, "{modal:?}");
        }
    }

    /// How a click opens the editor.
    enum Way {
        /// With the hint that says this, for this key.
        Hint(&'static str, KeyCode),
        /// With the hint that says this, for `Ctrl` and this key.
        Control(&'static str, char),
        /// With this key, which no hint is for so far.
        Key(char),
    }

    /// `no_click_opens_the_editor_without_a_question` finds all that can be clicked.
    #[test]
    fn a_click_asks_before_it_opens_the_editor_and_the_key_does_not() {
        let text_box = || {
            let mut app = with_item(&[Status::Ready]);
            app.view.new_item = Some(NewItemForm::default());
            app.open_text_box(TextTarget::NewItem(NewItemField::Description));
            app.handle_paste("重试");
            app
        };
        let retro = |unedited_draft| {
            let mut app = with_item(&[Status::Ready]);
            let started = app.store.start_sprint(app.board.id, "sprint-1", 14, None);
            app.open_retro(&started.expect("sprint"));
            let retro = app.view.retro.as_mut().expect("the retrospective");
            retro.work.unedited_draft = unedited_draft;
            app
        };
        type Place<'a> = (&'a dyn Fn() -> App, Way, &'a str);
        let places: [Place<'_>; 6] = [
            (
                &|| with_item(&[Status::Ready]),
                Way::Hint("Edit", KeyCode::Char('e')),
                "Edit S-1?",
            ),
            (&|| with_item(&[]), Way::Key(','), "Edit config.toml?"),
            (&test_app, Way::Key(','), "Edit config.toml?"),
            (
                &text_box,
                Way::Control("Open in editor", 'e'),
                "Edit this text?",
            ),
            (
                &|| retro(false),
                Way::Hint("Edit", KeyCode::Char('e')),
                "Edit the notes?",
            ),
            (
                &|| retro(true),
                Way::Hint("Write", KeyCode::Char('w')),
                "Edit the draft first?",
            ),
        ];
        for (open, way, what) in places {
            let mut app = open();
            match way {
                Way::Hint(_, code) => press(&mut app, code),
                Way::Control(_, key) => {
                    app.handle_key(KeyCode::Char(key), KeyModifiers::CONTROL);
                }
                Way::Key(key) => press(&mut app, KeyCode::Char(key)),
            }
            assert!(app.view.click_question.is_none(), "{what}");
            let by_key = for_the_editor(&app);
            assert!(by_key.is_some(), "{what}");

            let mut finger = Finger::on(open());
            let click = |finger: &mut Finger| match way {
                Way::Hint(does, _) | Way::Control(does, _) => finger.tap(does),
                Way::Key(key) => finger.app.click_key(KeyCode::Char(key), KeyModifiers::NONE),
            };
            let before = finger.app.view.active_modal();
            click(&mut finger);
            let asked = finger.asks().expect("a question");
            // For an item, the question has another answer besides the editor.
            let editor = match what {
                "Edit S-1?" => format!("The editor is {}: without a keyboard", editor_name()),
                _ => format!("This opens {}. Without a keyboard", editor_name()),
            };
            assert!(
                asked.starts_with(what) && asked.contains(&editor),
                "{asked}"
            );
            if !matches!(way, Way::Key(_)) {
                finger.assert_soon_is_no_answer();
            }
            finger.answer(KeyCode::Esc);
            assert_eq!(finger.asks(), None);
            assert_eq!(finger.app.view.active_modal(), before, "{asked}");
            assert_eq!(for_the_editor(&finger.app), None, "{asked}");
            click(&mut finger);
            assert_eq!(for_the_editor(&finger.app), None, "{asked}");
            finger.answer(KeyCode::Char('y'));
            assert_eq!(finger.asks(), None);
            assert_eq!(for_the_editor(&finger.app), by_key, "{asked}");
        }
    }

    /// Where the key only says why it does nothing, so does the click.
    #[test]
    fn a_click_does_not_ask_about_an_editor_that_does_not_open() {
        let edit = (KeyCode::Char('e'), KeyModifiers::NONE);
        let asks = |app: &App| app.question_before(edit.0, edit.1).is_some();
        assert!(asks(&with_item(&[])));
        assert!(!asks(&test_app()), "no item");

        let mut app = with_item(&[]);
        press(&mut app, KeyCode::Char('/'));
        assert!(!asks(&app), "it is a letter of the filter");

        let mut app = with_item(&[]);
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Char('A'));
        press(&mut app, KeyCode::Char('H'));
        app.reload();
        app.select_item("S-1");
        assert!(app.view.selected_item().is_some());
        assert!(!asks(&app), "it is in the archive");
        app.click_key(edit.0, edit.1);
        assert_eq!(for_the_editor(&app), None);
        assert!(app.view.status.contains("restore it first"));

        // The form on the board is no way around that, if it was archived after the question.
        let mut app = with_item(&[]);
        app.view.show_archived = true;
        app.click_key(edit.0, edit.1);
        assert!(app.view.click_question.is_some());
        let archived = app.store.archive_item(app.board.id, "S-1");
        archived.expect("archive");
        app.reload();
        app.select_item("S-1");
        press(&mut app, EDIT_ON_BOARD);
        assert_eq!(app.view.active_modal(), None);
        assert!(app.view.status.contains("restore it first"));
    }

    #[test]
    fn a_click_asks_before_it_starts_an_agent_and_the_key_does_not() {
        let at_the_button = || {
            let mut app = with_item(&[Status::Ready]);
            press(&mut app, KeyCode::Char('s'));
            let form = app.view.start_form.as_mut().expect("the form");
            form.field = StartField::Start;
            app
        };
        let mut app = at_the_button();
        let question = app.question_before(KeyCode::Enter, KeyModifiers::NONE);
        let question = question.expect("a question");
        assert_eq!(question.text.to_string(), "Start S-1?");
        assert_eq!(question.over, Some(Modal::StartForm));
        let form = app.view.start_form.as_mut().expect("the form");
        form.dry_run = true;
        let question = app.question_before(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(question, None, "a dry run starts nothing");

        // One that has to wait goes to the queue, so that no agent starts here.
        let waiting = || {
            let mut app = at_the_button();
            let board = app.board.id;
            let other = app
                .store
                .create_item(board, &sample_new_item("first"), None);
            let other = other.expect("item").key;
            let depends = app.store.add_dependency(board, "S-1", &other);
            depends.expect("dependency");
            app.reload();
            app.view.start_form = None;
            app.select_item("S-1");
            press(&mut app, KeyCode::Char('s'));
            let form = app.view.start_form.as_mut().expect("the form");
            form.agent_kind = "codex".to_string();
            form.field = StartField::Start;
            assert!(form.only_queues());
            app
        };
        let is_queued = |app: &App| {
            let queue = app.store.start_queue(app.board.id).expect("queue");
            queue.iter().any(|(key, _)| key == "S-1")
        };
        let mut finger = Finger::on(waiting());
        finger.tap("Put in the queue");
        assert_eq!(finger.asks().as_deref(), Some("Put S-1 in the queue?"));
        finger.answer(KeyCode::Esc);
        assert!(finger.app.view.start_form.is_some(), "nothing is lost");
        assert!(!is_queued(&finger.app));
        finger.tap("Put in the queue");
        finger.answer(KeyCode::Char('y'));
        assert!(is_queued(&finger.app), "{}", finger.app.view.status);

        let mut app = waiting();
        press(&mut app, KeyCode::Enter);
        assert!(app.view.click_question.is_none());
        assert!(is_queued(&app), "{}", app.view.status);
    }

    /// The board changes under the question. The human has not agreed to that.
    #[test]
    fn a_question_that_has_become_another_one_is_asked_again() {
        let mut app = with_item(&[]);
        press(&mut app, KeyCode::Char(' '));
        app.click_key(KeyCode::Char('A'), KeyModifiers::NONE);
        let other = app
            .store
            .create_item(app.board.id, &sample_new_item("more"), None);
        let other = other.expect("item").key;
        app.reload();
        app.view.marked.insert(other.clone());

        press(&mut app, KeyCode::Char('y'));
        let question = app.view.click_question.as_ref().expect("another question");
        assert_eq!(question.text.to_string(), "Archive 2 item(s)?");
        assert!(!is_archived(&app, "S-1"));
        press(&mut app, KeyCode::Char('y'));
        assert!(is_archived(&app, "S-1") && is_archived(&app, &other));
    }

    #[test]
    fn a_question_about_what_is_no_longer_open_does_nothing() {
        let mut app = with_item(&[]);
        press(&mut app, KeyCode::Char(' '));
        app.click_key(KeyCode::Char('A'), KeyModifiers::NONE);
        app.view.rename_form = Some(RenameForm::new("Demo"));
        press(&mut app, KeyCode::Char('y'));
        assert!(app.view.click_question.is_none());
        assert!(!is_archived(&app, "S-1"));
        let status = app.view.status.to_string();
        assert!(status.contains("nothing was done"), "{status}");
    }

    /// What is asked for the button of each form, and that no other field asks.
    #[test]
    fn a_click_on_the_button_of_a_form_asks_for_what_it_does() {
        let mut app = with_item(&[Status::Ready]);
        let asks = |app: &App| {
            let question = app.question_before(KeyCode::Enter, KeyModifiers::NONE);
            question.map(|question| (question.text.to_string(), question.yes))
        };
        let expected = |text: &str, yes| Some((text.to_string(), yes));

        app.view.new_item = Some(NewItemForm::default());
        assert_eq!(asks(&app), None, "only the next field");
        let form = app.view.new_item.as_mut().expect("form");
        form.field = NewItemField::Create;
        assert_eq!(asks(&app), None, "the form says that the title is missing");
        form_title(&mut app, "render");
        assert_eq!(asks(&app), expected("Create this item?", "Create item"));
        app.view.new_item = None;

        app.view.link_form = Some(LinkForm::new("S-1".to_string(), Default::default()));
        let form = app.view.link_form.as_mut().expect("form");
        form.field = LinkField::Link;
        assert_eq!(asks(&app), expected("Link S-1?", "Link"));
        app.view.link_form = None;

        app.view.rework_form = Some(ReworkForm::new(
            "S-1".to_string(),
            String::new(),
            String::new(),
            Recipient::New,
        ));
        let form = app.view.rework_form.as_mut().expect("form");
        form.field = ReworkField::Send;
        assert_eq!(asks(&app), None, "the form says what is missing");
        app.view.rework_form.as_mut().expect("form").text = "again".to_string();
        assert_eq!(
            asks(&app),
            expected("Return S-1 for rework?", "Return for rework")
        );
        app.view.rework_form = None;

        app.view.prompt_form = Some(PromptForm::new("S-1".to_string(), String::new()));
        assert_eq!(asks(&app), None);
        app.view.prompt_form.as_mut().expect("form").text = "hello".to_string();
        let text = "Send this message to the agent of S-1?";
        assert_eq!(asks(&app), expected(text, "Send"));
        app.view.prompt_form = None;

        for (action, text, yes) in [
            (NoteAction::Block, "Block S-1?", "Block"),
            (NoteAction::Unblock, "Unblock S-1?", "Unblock"),
        ] {
            app.view.note_form = Some(NoteForm {
                item_key: "S-1".to_string(),
                action,
                text: String::new(),
            });
            assert_eq!(asks(&app), expected(text, yes));
        }
        app.view.note_form = None;

        app.view.rename_form = Some(RenameForm::new("Two"));
        assert_eq!(asks(&app), expected("Rename the board to Two?", "Save"));
        app.view.rename_form = None;

        for (mode, text, yes) in [
            (SprintMode::StartNow, "Start this sprint?", "Start sprint"),
            (SprintMode::PlanOnly, "Plan this sprint?", "Plan sprint"),
        ] {
            let mut form = SprintForm::new(14, mode);
            form.field = SprintField::Goal;
            app.view.sprint_form = Some(form);
            assert_eq!(asks(&app), None);
            app.view.sprint_form.as_mut().expect("form").field = SprintField::Start;
            assert_eq!(asks(&app), expected(text, yes));
        }
        app.view.sprint_form = None;

        let started = app.store.start_sprint(app.board.id, "sprint-1", 14, None);
        let sprint = started.expect("sprint");
        let mut form = SprintEditForm::new(&sprint);
        form.field = SprintEditField::Save;
        app.view.sprint_edit_form = Some(form);
        let text = "Save the changes to this sprint?";
        assert_eq!(asks(&app), expected(text, "Save"));
    }

    fn form_title(app: &mut App, title: &str) {
        app.view.new_item.as_mut().expect("form").title = title.to_string();
    }

    #[test]
    fn what_is_typed_is_still_there_after_the_answer_no() {
        let mut app = with_item(&[]);
        app.view.new_item = Some(NewItemForm {
            field: NewItemField::Create,
            ..NewItemForm::default()
        });
        form_title(&mut app, "render");
        let mut finger = Finger::on(app);
        finger.tap("Create item");
        assert_eq!(finger.asks().as_deref(), Some("Create this item?"));
        finger.answer(KeyCode::Esc);
        let form = finger.app.view.new_item.as_ref().expect("still open");
        assert_eq!(form.title, "render");
        finger.tap("Create item");
        finger.answer(KeyCode::Char('y'));
        assert!(finger.app.view.new_item.is_none());
        let created = finger.app.store.get_item(finger.app.board.id, "S-2");
        assert_eq!(created.expect("read").expect("item").title, "render");
    }

    #[test]
    fn the_questions_are_in_chinese_on_a_chinese_board() {
        let mut app = with_item(&[]);
        press(&mut app, KeyCode::Char(' '));
        let ask = || app.question_before(KeyCode::Char('A'), KeyModifiers::NONE);
        let text = in_chinese(ask).expect("a question").text.to_string();
        assert!(text.contains("归档") && text.contains("S-1"), "{text}");
        let ask = || app.question_before(KeyCode::Char('e'), KeyModifiers::NONE);
        let text = in_chinese(ask).expect("a question").text.to_string();
        let opens = format!("编辑 S-1？编辑器是 {}：没有键盘", editor_name());
        assert!(text.starts_with(&opens), "{text}");
    }
}
