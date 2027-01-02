//! Item actions: creating, editing, renaming, linking and notes.

use super::drafts::{self, FormDraft};
use super::forms::{
    LinkField, LinkForm, NewItemField, NewItemForm, NoteAction, NoteForm, RenameForm, ReworkField,
    SprintChoice, TextEditRequest, TextTarget,
};
use super::joined::Joined;
use super::view::ChatRole;
use super::{App, FormField, KeyAction, Modal, SprintView, clean_option};
use crate::domain::{NewItem, Status, can_transition};
use crate::herdr::Herdr;
use crate::service::{
    EditedItem, EditedText, FocusError, Refusal, Unsaved, block_item, focus_item, link_item,
    refresh_item_badges, show_diff, unblock_item,
};
use crate::tui::ui::{self, StatusText, status_text};

/// Moves with blocking semantics reuse the block/unblock note prompts, so a
/// `m` into Blocked asks for a reason and `m` back to In Progress asks for a
/// note, matching the `b` / `u` keys.
pub(super) fn note_action_for_move(from: Status, to: Status) -> Option<NoteAction> {
    match (from, to) {
        (_, Status::Blocked) => Some(NoteAction::Block),
        (Status::Blocked, Status::InProgress) => Some(NoteAction::Unblock),
        _ => None,
    }
}

impl App {
    pub fn take_edit_request(&mut self) -> Option<String> {
        self.edit_requested.take()
    }

    pub fn take_long_text_request(&mut self) -> Option<TextEditRequest> {
        self.long_text_request.take()
    }

    /// Say that the item in the editor was saved, and what the human should know about it.
    pub fn edited(&mut self, edited: &EditedItem) {
        let mut message = status_text!("{} updated", edited.item.key);
        if let Some(warning) = &edited.warning {
            message.push(self.message(warning));
        }
        self.view.info(message);
    }

    /// Say why the item in the editor was not saved, and how to go on. The status line
    /// loses its end in a narrow pane, but the full details have room for all of it.
    pub fn edit_failed(&mut self, error: &anyhow::Error) {
        self.view.error(match error.downcast_ref::<Unsaved>() {
            Some(unsaved) => status_text!(
                "{} not saved ({} continues, Enter shows more): {} · {}",
                unsaved.what,
                self.view.keymap.label(KeyAction::Edit),
                unsaved.problem,
                unsaved.shown_path()
            ),
            None => status_text!("edit: {}", format_args!("{error:#}")),
        });
    }

    /// Put an edited text where it came from. If the editor failed, it goes there too:
    /// from there the next edit goes on.
    pub fn apply_long_text(&mut self, target: TextTarget, edited: EditedText) {
        let EditedText { text, failure } = edited;
        match target {
            TextTarget::NewItem(field) => {
                if let Some(form) = &mut self.view.new_item {
                    form.set_long_text(field, text);
                }
            }
            TextTarget::Rework => {
                if let Some(form) = &mut self.view.rework_form {
                    form.text = text;
                }
            }
            TextTarget::Retro => self.apply_retro_text(&text, failure.as_deref()),
            TextTarget::Prompt | TextTarget::Note | TextTarget::Planner => {
                if let Some(input) = self.view.only_text(target) {
                    *input = text;
                }
            }
        }
        let Some(why) = failure else {
            self.view.clear_form_problem(target.modal());
            self.view.info(status_text!("long text updated"));
            return;
        };
        let field = match target {
            TextTarget::NewItem(field) => FormField::NewItem(field),
            TextTarget::Rework => FormField::Rework(ReworkField::Reason),
            // The Retrospective has a message of its own.
            TextTarget::Retro => return,
            TextTarget::Prompt | TextTarget::Note | TextTarget::Planner => {
                // Enter would send it.
                let error = status_text!("your text is still here, a click on it goes on: {}", why);
                self.only_text_failed(target, error);
                return;
            }
        };
        let error = status_text!("your text is in the form, Enter goes on from it: {}", why);
        self.form_failed(target.modal(), error, Some(field));
    }

    /// Say that the editor failed before the human had changed the text in it.
    pub fn long_text_failed(&mut self, target: TextTarget, error: &anyhow::Error) {
        let error = status_text!("text edit: {}", format_args!("{error:#}"));
        match target {
            TextTarget::Prompt | TextTarget::Note | TextTarget::Planner => {
                self.only_text_failed(target, error);
            }
            TextTarget::NewItem(_) | TextTarget::Rework | TextTarget::Retro => {
                self.view.error(error);
            }
        }
    }

    /// Say what went wrong with the text of an overlay that has no other field. The planner covers
    /// the status line, so it is in the conversation there.
    fn only_text_failed(&mut self, target: TextTarget, error: StatusText) {
        if target == TextTarget::Planner {
            self.view.planner.note(ChatRole::Error, error);
        } else {
            self.form_failed(target.modal(), error, None);
        }
    }

    pub(super) fn request_new_item(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let form = match self.saved_draft(drafts::new_item_key()) {
            Some(FormDraft::NewItem(form)) => form,
            _ => NewItemForm::default(),
        };
        let was_sent = form.asked.is_some();
        self.view.new_item = Some(form);
        self.view.clear_form_problem(Modal::NewItem);
        self.view.dropdown = None;
        self.long_text_request = None;
        if was_sent {
            self.follow_new_item();
        } else {
            self.view.info(status_text!("new item: type a title"));
        }
    }

    pub(super) fn open_rename_form(&mut self) {
        let mut form = RenameForm::new(&self.board.name);
        if let Some(FormDraft::Rename { text }) = self.saved_draft(drafts::rename_key()) {
            form.text = text;
        }
        self.view.rename_form = Some(form);
        self.view.clear_form_problem(Modal::RenameForm);
        self.view.info(status_text!("rename board: type a name"));
    }

    pub(super) fn submit_rename(&mut self) {
        self.view.clear_form_problem(Modal::RenameForm);
        let Some(form) = self.view.rename_form.clone() else {
            return;
        };
        let name = form.text.trim().to_string();
        if name.is_empty() {
            self.form_failed(
                Modal::RenameForm,
                status_text!("rename: name is required"),
                None,
            );
            return;
        }

        match self.store.rename_board(self.board.id, &name) {
            Ok(board) => {
                self.board = board.clone();
                self.view.board_name = board.name.clone();
                self.view.rename_form = None;
                self.discard_draft(drafts::rename_key());
                self.view
                    .info(status_text!("board renamed to {}", board.name));
            }
            Err(error) => {
                self.form_failed(Modal::RenameForm, status_text!("rename: {}", error), None)
            }
        }
    }

    pub(super) fn open_dropdown(&mut self) {
        self.view.dropdown = self.view.new_item.as_ref().and_then(|form| form.dropdown());
    }

    pub(super) fn request_long_text(&mut self) {
        let Some(form) = &self.view.new_item else {
            return;
        };
        let field = form.field;
        if !field.is_long_text() {
            return;
        }
        let initial = form.long_text(field).unwrap_or("").to_string();
        let target = TextTarget::NewItem(field);
        self.long_text_request = Some(TextEditRequest { target, initial });
    }

    pub(super) fn create_item_from_form(&mut self) {
        self.view.clear_form_problem(Modal::NewItem);
        let Some(form) = self.view.new_item.clone() else {
            return;
        };
        if let Some((text, field)) = form.problem() {
            self.form_failed(Modal::NewItem, text, Some(FormField::NewItem(field)));
            return;
        }

        let current_sprint = self.store.current_sprint(self.board.id).ok().flatten();
        let sprint_id = match form.sprint {
            SprintChoice::Auto => current_sprint.map(|sprint| sprint.id),
            SprintChoice::Current => match current_sprint {
                Some(sprint) => Some(sprint.id),
                None => {
                    self.form_failed(
                        Modal::NewItem,
                        status_text!("new item: no active sprint"),
                        Some(FormField::NewItem(NewItemField::Sprint)),
                    );
                    return;
                }
            },
            SprintChoice::Backlog => None,
        };
        let fields = form.fields();
        let new = NewItem {
            kind: form.kind,
            title: fields.title.unwrap_or_default(),
            description: fields.description.flatten(),
            acceptance: fields.acceptance.flatten(),
            priority: form.priority,
            points: fields.points.flatten(),
            difficulty: form.difficulty,
            labels: fields.labels.unwrap_or_default(),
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
        };

        if self.is_joined() {
            self.create_elsewhere(new, sprint_id.is_some());
            return;
        }
        match self.store.create_item(self.board.id, &new, sprint_id) {
            Ok(item) => {
                self.view.new_item = None;
                self.discard_draft(drafts::new_item_key());
                self.view.clear_filter();
                self.view
                    .info(status_text!("created {} {}", item.key, item.title));
                self.pending_select = Some(item.key);
                self.reload_requested = true;
            }
            Err(error) => self.form_failed(Modal::NewItem, status_text!("create: {}", error), None),
        }
    }

    pub(super) fn select_item(&mut self, key: &str) {
        for column in 0..self.view.columns().len() {
            if let Some(row) = self
                .view
                .items_in_column(column)
                .iter()
                .position(|item| item.key == key)
            {
                self.view.select(column, row);
                return;
            }
        }
    }

    /// Select the next item that is the human's turn, see [`BoardView::next_turn`].
    /// Whatever keeps it off the board gives way.
    ///
    /// [`BoardView::next_turn`]: super::BoardView::next_turn
    pub(super) fn select_next_turn(&mut self) {
        let turns: Vec<&String> = self.view.turns().collect();
        if turns.is_empty() {
            self.view.info(status_text!("no item needs you now"));
            return;
        }
        let is_loaded = |key: &String| self.view.items.iter().any(|item| &item.key == key);
        let mut notes = Vec::new();
        // The view of a single sprint lacks what is not in it.
        if !turns.into_iter().all(is_loaded) {
            let selected = self.view.selected_item().map(|item| item.key.clone());
            self.view.sprint_view = SprintView::CurrentWork;
            if let Err(error) = self.load_items() {
                self.view.error(status_text!("view: {}", error));
                return;
            }
            if let Some(key) = selected {
                self.select_item(&key);
            }
            // The cards show more than the items.
            self.reload_requested = true;
            let label = ui::sprint_view_label(&self.view);
            notes.push(status_text!("viewing: {}", label));
        }

        let Some(item) = self.view.next_turn() else {
            // `[ui] columns` leaves out the columns of all of them.
            self.view.info(status_text!(
                "what needs you is in a column that is not shown"
            ));
            return;
        };
        let key = item.key.clone();
        if !self.view.matches_filter(item) {
            self.view.clear_filter();
            notes.push(status_text!("filter cleared to show {}", key));
        }
        self.select_item(&key);
        self.view.clamp_details_scroll();
        self.view.info(StatusText::joined(&notes, "  ·  "));
    }

    pub(super) fn request_edit(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some(key) = self.view.selected_item().map(|item| item.key.clone()) else {
            self.view.error(status_text!("no item selected"));
            return;
        };
        if self.is_joined() && self.open_conflict(&key) {
            return;
        }
        self.edit_requested = Some(key);
    }

    pub(super) fn open_link_form(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some(item) = self.view.selected_item() else {
            self.view.error(status_text!("no item selected"));
            return;
        };
        // The ids of another Herdr session are of no use here, where this links to.
        let is_here = self.store.is_in_this_session(item.id).unwrap_or(true);
        let link = [
            &item.workspace_id,
            &item.tab_id,
            &item.pane_id,
            &item.agent_name,
        ];
        let known = link.map(|id| id.clone().filter(|_| is_here));
        let mut form = LinkForm::new(item.key.clone(), known);
        if let Some(FormDraft::Link {
            item_key,
            workspace,
            tab,
            pane,
            agent,
            field,
        }) = self.saved_draft(&drafts::link_key(&item.key))
            && item_key == item.key
        {
            form.workspace = workspace;
            form.tab = tab;
            form.pane = pane;
            form.agent = agent;
            form.field = field;
        }
        self.view.link_form = Some(form);
        self.view.clear_form_problem(Modal::LinkForm);
    }

    pub(super) fn open_unlink(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some(item) = self.view.selected_item() else {
            self.view.error(status_text!("no item selected"));
            return;
        };
        let has_link = item.workspace_id.is_some()
            || item.tab_id.is_some()
            || item.pane_id.is_some()
            || item.agent_name.is_some();
        if !has_link {
            self.view
                .error(status_text!("{} has no link to clear", item.key));
            return;
        }
        self.view.pending_unlink = Some(item.key.clone());
    }

    pub(super) fn submit_link(&mut self) {
        self.view.clear_form_problem(Modal::LinkForm);
        let Some(form) = self.view.link_form.clone() else {
            return;
        };
        let workspace = clean_option(&form.workspace);
        let tab = clean_option(&form.tab);
        let pane = clean_option(&form.pane);
        let agent = clean_option(&form.agent);
        if workspace.is_none() && tab.is_none() && pane.is_none() && agent.is_none() {
            self.form_failed(
                Modal::LinkForm,
                status_text!("link: provide at least one field"),
                Some(FormField::Link(LinkField::Workspace)),
            );
            return;
        }

        let herdr = Herdr::new();
        match link_item(
            &mut self.store,
            &herdr,
            self.board.id,
            &form.item_key,
            workspace.as_deref(),
            pane.as_deref(),
            tab.as_deref(),
            agent.as_deref(),
        ) {
            Ok(item) => {
                let mode = self.workspace_mode_of(&item);
                refresh_item_badges(&herdr, &self.store, &item, mode);
                self.view.info(status_text!("{} link updated", item.key));
                self.view.link_form = None;
                self.discard_draft(&drafts::link_key(&item.key));
                self.pending_select = Some(item.key);
                self.reload_requested = true;
            }
            Err(error) => self.form_failed(Modal::LinkForm, status_text!("link: {}", error), None),
        }
    }

    pub(super) fn open_note_form(&mut self, action: NoteAction) {
        if self.guard_read_only() {
            return;
        }
        let selected = self.view.selected_item();
        let Some((key, status, wait)) =
            selected.map(|item| (item.key.clone(), item.status, item.agent_wait().cloned()))
        else {
            self.view.error(status_text!("no item selected"));
            return;
        };

        // Reject early instead of opening a prompt that can only fail on submit.
        let prompt = match action {
            NoteAction::Block => {
                if !can_transition(status, Status::Blocked) {
                    self.view.error(status_text!(
                        "{} is {}; only In Progress or Review can be blocked",
                        key,
                        ui::status_label(status)
                    ));
                    return;
                }
                status_text!("block: type a reason")
            }
            NoteAction::Unblock => {
                if let Some(wait) = wait {
                    self.view.error(status_text!(
                        "{} goes on once its {} has an answer; {} takes you there",
                        key,
                        ui::tr(wait.role.label()),
                        self.view.keymap.label(KeyAction::Focus)
                    ));
                    return;
                }
                if status != Status::Blocked {
                    self.view.error(status_text!(
                        "{} is {}; only Blocked items can be unblocked",
                        key,
                        ui::status_label(status)
                    ));
                    return;
                }
                status_text!("unblock: type a note")
            }
        };
        let mut form = NoteForm {
            item_key: key,
            action,
            text: String::new(),
        };
        if let Some(text) = self.unsent_note(&form.item_key, action) {
            form.text = text;
        } else if let Some(FormDraft::Note {
            item_key,
            action: saved,
            text,
        }) = self.saved_draft(&drafts::note_key(&form.item_key, action))
            && item_key == form.item_key
            && saved == form.action
        {
            form.text = text;
        }
        self.view.note_form = Some(form);
        self.view.clear_form_problem(Modal::NoteForm);
        self.view.info(prompt);
    }

    pub(super) fn submit_note(&mut self) {
        self.view.clear_form_problem(Modal::NoteForm);
        let Some(form) = self.view.note_form.clone() else {
            return;
        };
        let note = clean_option(&form.text);
        if self.is_joined() {
            self.submit_note_elsewhere(&form, note);
            return;
        }
        let key = form.item_key.as_str();
        let result = match form.action {
            NoteAction::Block => block_item(
                &mut self.store,
                &self.board,
                &self.config,
                key,
                note.as_deref(),
                None,
            )
            .map(|_| status_text!("{} blocked", key))
            .map_err(anyhow::Error::from),
            NoteAction::Unblock => unblock_item(
                &mut self.store,
                &self.board,
                &self.config,
                key,
                note.as_deref(),
                None,
            )
            .map(|outcome| {
                let mut message = status_text!("{} unblocked", key);
                for warning in &outcome.warnings {
                    message.push(StatusText::in_board(&self.view, warning));
                }
                message
            }),
        };

        match result {
            Ok(message) => {
                self.view.info(message);
                self.view.note_form = None;
                self.discard_draft(&drafts::note_key(&form.item_key, form.action));
                self.pending_select = Some(form.item_key);
                self.reload_requested = true;
            }
            Err(error) => {
                let error = match form.action {
                    NoteAction::Block => status_text!("block: {}", error),
                    NoteAction::Unblock => status_text!("unblock: {}", error),
                };
                self.form_failed(Modal::NoteForm, error, None);
            }
        }
    }

    pub(super) fn focus_selected_item(&mut self) {
        let Some(item) = self.view.selected_item() else {
            self.view.error(status_text!("no item selected"));
            return;
        };
        let key = item.key.clone();
        self.focus_item(&key);
    }

    /// Go to whoever works on an item, and say where that was or why it did not work.
    pub(super) fn focus_item(&mut self, key: &str) {
        let copy = self.joined.as_deref_mut().map(Joined::copy_here);
        let result = focus_item(&mut self.store, &Herdr::new(), &self.board, key, copy);
        match result {
            Ok(focused) => {
                let text = self.message(&focused.message());
                self.view.info(text);
            }
            Err(FocusError::Nowhere(reason)) if reason.is_elsewhere() => {
                self.focus_elsewhere(key, reason);
            }
            Err(FocusError::Nowhere(reason)) => {
                let text = self.message(&reason.message());
                self.view.error(text);
            }
            Err(error) => self.view.error(status_text!("focus: {}", error)),
        }
    }

    /// Looking at the changes alters nothing, so this also works on archived
    /// items and in a closed sprint.
    pub(super) fn show_selected_diff(&mut self) {
        let Some(item) = self.view.selected_item().cloned() else {
            self.view.error(status_text!("no item selected"));
            return;
        };
        match show_diff(&Herdr::new(), &self.store, &self.board, &item, &self.config) {
            Ok(()) => self
                .view
                .info(status_text!("{}: diff opened in a pane", item.key)),
            // It has not failed: there is nothing to show yet.
            Err(error) if matches!(error.downcast_ref(), Some(Refusal::CodeElsewhere { .. })) => {
                let why = self.explain(&error);
                self.view.error(StatusText::verbatim(why));
            }
            Err(error) => self
                .view
                .error(status_text!("diff: {}", format_args!("{error:#}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crossterm::event::{KeyCode, KeyModifiers};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use crate::domain::{AgentStatus, Difficulty, Status};
    use crate::service::{sync_agents, your_turns};
    use crate::store::AgentStateUpdate;
    use crate::tui::app::forms::{NoteAction, RenameForm};
    use crate::tui::app::test_support::*;
    use crate::tui::app::{NewItemField, SpawnKind};

    #[test]
    fn the_new_item_form_sets_changes_and_clears_the_difficulty() {
        let mut app = test_app();
        let mut create = |keys: &[KeyCode]| {
            app.request_new_item();
            let form = app.view.new_item.as_mut().expect("the form");
            form.title = "work".to_string();
            form.field = NewItemField::Points;
            app.key_new_item(KeyCode::Tab);
            for key in keys {
                if app.view.dropdown.is_some() {
                    app.key_dropdown(*key);
                } else {
                    app.key_new_item(*key);
                }
            }
            app.create_item_from_form();
            let key = app.pending_select.take().expect("a new item");
            let item = app.store.get_item(app.board.id, &key).expect("read");
            item.expect("the item").difficulty
        };
        const DOWN: KeyCode = KeyCode::Down;
        const ENTER: KeyCode = KeyCode::Enter;
        assert_eq!(create(&[]), None);
        // From the list, which has no difficulty on top and the hardest at the end.
        assert_eq!(create(&[ENTER, DOWN, ENTER]), Some(Difficulty::Easy));
        assert_eq!(
            create(&[ENTER, DOWN, DOWN, DOWN, ENTER]),
            Some(Difficulty::Hard)
        );
        // Changed again before it is created, and taken away.
        let changed = [ENTER, DOWN, ENTER, ENTER, DOWN, ENTER];
        assert_eq!(create(&changed), Some(Difficulty::Medium));
        assert_eq!(create(&[KeyCode::Right, KeyCode::Left]), None);
        assert_eq!(create(&[KeyCode::Left]), Some(Difficulty::Hard));
    }

    /// The status line is all that shows at first why an item was not saved.
    #[test]
    fn a_narrow_pane_shows_which_field_is_wrong_and_how_to_go_on() {
        let mut app = test_app();
        app.edit_failed(&anyhow::Error::new(Unsaved {
            what: "S-100".to_string(),
            problem: "priority must be a number from 1 to 5, not \"high\"".to_string(),
            path: "/home/me/.local/state/herdr/unsaved/demo-S-100/S-100.md".into(),
        }));
        for (width, expected) in [
            (
                80,
                "S-100 not saved (e continues, Enter shows more): priority must be a",
            ),
            (106, "priority must be a number from 1 to 5, not \"high\""),
        ] {
            let mut terminal = Terminal::new(TestBackend::new(width, 28)).expect("terminal");
            terminal
                .draw(|frame| ui::draw(frame, &app.view))
                .expect("draw");
            let cells = terminal.backend().buffer().content().iter();
            let shown: String = cells.map(|cell| cell.symbol()).collect();
            assert!(shown.contains(expected), "{width}: {shown}");
        }
    }

    #[test]
    fn renaming_the_board_updates_the_header() {
        let mut app = test_app();

        app.handle_key(KeyCode::Char('R'), KeyModifiers::NONE);
        assert_eq!(
            app.view.rename_form.as_ref().map(|form| form.text.as_str()),
            Some("Demo")
        );

        if let Some(form) = &mut app.view.rename_form {
            form.text = "  我的新项目  ".to_string();
        }
        app.submit_rename();

        assert_eq!(app.view.board_name, "我的新项目");
        assert_eq!(app.board.name, "我的新项目");
        assert!(app.view.rename_form.is_none());
    }

    #[test]
    fn renaming_rejects_blank_names() {
        let mut app = test_app();
        app.view.rename_form = Some(RenameForm::new("   "));

        app.submit_rename();

        assert_eq!(app.board.name, "Demo");
        assert!(app.view.rename_form.is_some());
    }

    /// None of these get as far as Herdr.
    #[test]
    fn the_diff_key_says_why_there_is_nothing_to_show() {
        let mut app = test_app();
        app.handle_key(KeyCode::Char('D'), KeyModifiers::SHIFT);
        assert!(app.view.status_is_error);
        assert_eq!(app.view.status, "no item selected");

        app.view = blocked_view();
        app.handle_key(KeyCode::Char('D'), KeyModifiers::SHIFT);
        assert!(app.view.status_is_error);
        assert_eq!(app.view.status, "diff: board demo has no repository");
    }

    #[test]
    fn blocking_moves_use_the_block_and_unblock_prompts() {
        assert_eq!(
            note_action_for_move(Status::InProgress, Status::Blocked),
            Some(NoteAction::Block)
        );
        assert_eq!(
            note_action_for_move(Status::Review, Status::Blocked),
            Some(NoteAction::Block)
        );
        assert_eq!(
            note_action_for_move(Status::Blocked, Status::InProgress),
            Some(NoteAction::Unblock)
        );
        assert_eq!(
            note_action_for_move(Status::InProgress, Status::Review),
            None
        );
    }

    /// S-1 to S-6: three reported by their agents, in Review with one that the human
    /// moved there, one that its agent has blocked, and one in progress.
    fn app_with_turns() -> App {
        let mut app = test_app();
        let board = app.board.id;
        for (number, last) in [
            (1, "reported"),
            (2, "moved"),
            (3, "reported"),
            (4, "blocked"),
            (5, "in progress"),
            (6, "reported"),
        ] {
            let new = sample_new_item(&format!("{last} item"));
            let key = app.store.create_item(board, &new, None).unwrap().key;
            let pane = format!("w{number}:p1");
            let caller = Some(pane.as_str());
            app.store.move_item(board, &key, Status::Ready).unwrap();
            app.store
                .start_item_link(board, &key, &format!("w{number}"), &pane, None, "dev")
                .unwrap();
            match last {
                "reported" => app.store.report_completion(board, &key, "done", caller),
                "moved" => app.store.move_item(board, &key, Status::Review),
                "blocked" => app.store.block_item(board, &key, None, caller),
                _ => continue,
            }
            .unwrap();
        }
        app.load_items().unwrap();
        app.view.your_turns = your_turns(&app.store, &app.board, &app.config).unwrap();
        app.prepare_frame();
        app
    }

    /// The item that is selected after `y`.
    fn next_turn(app: &mut App) -> String {
        app.prepare_frame();
        app.handle_key(KeyCode::Char('y'), KeyModifiers::NONE);
        let selected = app.view.selected_item().expect("a selected item");
        selected.key.clone()
    }

    #[test]
    fn y_goes_around_the_items_that_wait_for_the_human() {
        let mut app = app_with_turns();
        assert_eq!(app.view.turns().count(), 4);
        // From an empty column, then on to the next one and back to the start.
        for expected in ["S-4", "S-1", "S-3", "S-6", "S-4", "S-1"] {
            assert_eq!(next_turn(&mut app), expected);
            assert_eq!(app.view.status, "");
        }
        // On from an item that is not one of them. S-2 is below those in Review that are.
        app.select_item("S-2");
        assert_eq!(next_turn(&mut app), "S-4");
        app.select_item("S-5");
        assert_eq!(next_turn(&mut app), "S-4");

        // The human is at two of them.
        for key in ["S-1", "S-3"] {
            app.view
                .pending
                .insert(key.to_string(), SpawnKind::Finalize.into());
        }
        for expected in ["S-6", "S-4"] {
            assert_eq!(next_turn(&mut app), expected);
        }
        app.view.your_turns.remove("S-6");
        assert_eq!(next_turn(&mut app), "S-4", "there is no other");
    }

    #[test]
    fn y_says_so_when_nothing_waits_for_the_human() {
        let mut app = app_with_turns();
        app.select_item("S-5");
        app.view.filter = "progress".to_string();
        app.view.clamp_selection();
        app.view.your_turns.clear();
        assert_eq!(next_turn(&mut app), "S-5");
        assert_eq!(app.view.status, "no item needs you now");
        assert!(!app.view.status_is_error);
        assert_eq!(app.view.filter, "progress");
    }

    #[test]
    fn y_clears_a_filter_only_if_it_hides_the_next_item() {
        let mut app = app_with_turns();
        app.view.filter = "reported".to_string();
        app.select_item("S-1");
        assert_eq!(next_turn(&mut app), "S-3");
        assert_eq!(next_turn(&mut app), "S-6");
        assert_eq!(app.view.filter, "reported");
        assert_eq!(app.view.status, "");
        assert_eq!(next_turn(&mut app), "S-4");
        assert_eq!(app.view.filter, "");
        assert_eq!(app.view.status, "filter cleared to show S-4");

        // Nothing is selected, because nothing matches.
        app.view.filter = "nomatch".to_string();
        app.view.clamp_selection();
        assert!(app.view.selected_item().is_none());
        assert_eq!(next_turn(&mut app), "S-4");
        assert_eq!(app.view.filter, "");
    }

    #[test]
    fn y_leaves_the_view_of_a_sprint_that_lacks_an_item() {
        let mut app = app_with_turns();
        let board = app.board.id;
        let sprint = app.store.start_sprint(board, "s1", 7, None).unwrap();
        app.view.sprint_view = SprintView::Sprint(sprint.id);
        app.load_items().unwrap();
        assert!(app.view.items.is_empty());

        assert_eq!(next_turn(&mut app), "S-4");
        assert_eq!(app.view.sprint_view, SprintView::CurrentWork);
        assert_eq!(app.view.status, "viewing: Current work");
        assert!(app.reload_requested, "the cards need more than the items");

        // Not every column has to be on the board.
        app.view.columns = vec![Status::Ready, Status::Review];
        app.view.selected_col = 0;
        assert_eq!(next_turn(&mut app), "S-1");
        app.view.columns = vec![Status::InProgress];
        app.view.selected_col = 0;
        assert_eq!(next_turn(&mut app), "S-5");
        let hidden = "what needs you is in a column that is not shown";
        assert_eq!(app.view.status, hidden);
    }

    /// Its agent has to have an answer, and there is a key that leads there.
    #[test]
    fn unblocking_an_item_in_review_whose_agent_waits_leads_to_the_agent() {
        let mut app = app_with_turns();
        let board = app.board.id;
        let waits = [AgentStateUpdate {
            pane_id: Some("w2:p1".to_string()),
            agent_name: None,
            status: AgentStatus::Blocked,
        }];
        app.store.apply_agent_states(board, &waits).unwrap();
        app.load_items().unwrap();
        app.view.your_turns = your_turns(&app.store, &app.board, &app.config).unwrap();
        // It needs the human now, and is with the others that are blocked.
        for expected in ["S-2", "S-4", "S-1"] {
            assert_eq!(next_turn(&mut app), expected);
        }

        app.select_item("S-2");
        app.open_note_form(NoteAction::Unblock);
        assert!(app.view.note_form.is_none());
        assert!(app.view.status_is_error);
        let why = "S-2 goes on once its Developer Agent has an answer; f takes you there";
        assert_eq!(app.view.status, why);
        let item = app.store.get_item(board, "S-2").unwrap().unwrap();
        assert_eq!(item.status, Status::Review);
    }

    #[test]
    fn unblock_rejects_items_that_are_not_blocked() {
        let mut app = test_app();
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("work"), None)
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::Ready)
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::InProgress)
            .unwrap();
        app.load_items().unwrap();
        app.select_item(&item.key);

        app.open_note_form(NoteAction::Unblock);

        // No prompt to fill in: the error shows up immediately.
        assert!(app.view.note_form.is_none());
        assert!(app.view.status_is_error);
        assert!(app.view.status.contains("only Blocked items"));
    }

    /// The event hook does not run again for an agent that is already at work,
    /// so the wait for it has to be over when `u` is done, not a reload later.
    #[test]
    fn unblocking_notices_that_the_agent_is_already_at_work() {
        for (agent, status, waits) in [
            ("working", Status::InProgress, false),
            ("done", Status::InProgress, true),
            ("blocked", Status::Blocked, false),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let herdr = herdr_listing(temp.path(), "w9:p1", agent);
            let mut app = test_app();
            let key = app
                .store
                .create_item(app.board.id, &sample_new_item("work"), None)
                .unwrap()
                .key;
            app.store
                .move_item(app.board.id, &key, Status::Ready)
                .unwrap();
            app.store
                .start_item_link(app.board.id, &key, "w9", "w9:p1", None, "dev")
                .unwrap();
            app.store
                .block_item(app.board.id, &key, Some("which key?"), None)
                .unwrap();
            app.load_items().unwrap();
            app.select_item(&key);

            app.open_note_form(NoteAction::Unblock);
            app.submit_note();

            assert!(!app.view.status_is_error, "{}", app.view.status);
            let item = app.store.get_item(app.board.id, &key).unwrap().unwrap();
            assert_eq!(item.status, status, "agent is {agent}");
            assert_eq!(item.awaiting_agent_work, waits, "agent is {agent}");
            assert_eq!(
                app.view.status.contains("Waiting for Approval"),
                agent == "blocked",
                "{}",
                app.view.status
            );

            // What the hook does when the agent stops.
            herdr_listing(temp.path(), "w9:p1", "done");
            let boards = std::slice::from_ref(&app.board);
            sync_agents(&mut app.store, &herdr, &app.config, boards).unwrap();
            let item = app.store.get_item(app.board.id, &key).unwrap().unwrap();
            let stopped = if waits {
                Status::InProgress
            } else {
                Status::Review
            };
            assert_eq!(item.status, stopped, "agent was {agent}");
        }
    }

    #[test]
    fn an_unblock_warning_is_in_chinese() {
        let temp = tempfile::tempdir().unwrap();
        let run = || {
            let _herdr = herdr_listing(temp.path(), "w9:p1", "blocked");
            let mut app = test_app();
            let key = app
                .store
                .create_item(app.board.id, &sample_new_item("work"), None)
                .unwrap()
                .key;
            app.store
                .move_item(app.board.id, &key, Status::Ready)
                .unwrap();
            app.store
                .start_item_link(app.board.id, &key, "w9", "w9:p1", None, "dev")
                .unwrap();
            app.store
                .block_item(app.board.id, &key, Some("which key?"), None)
                .unwrap();
            app.load_items().unwrap();
            app.select_item(&key);
            app.open_note_form(NoteAction::Unblock);
            app.submit_note();
            app.view.status.to_string()
        };
        assert_eq!(
            run(),
            "S-1 unblocked · S-1 is Blocked: its agent is Waiting for Approval"
        );
        assert_eq!(
            ui::in_chinese(run),
            "已解除 S-1 的阻塞 · S-1 已阻塞：它的 Agent 正在等待你确认"
        );
    }

    #[test]
    fn block_rejects_statuses_that_cannot_be_blocked() {
        let mut app = test_app();
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("work"), None)
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::Ready)
            .unwrap();
        app.load_items().unwrap();
        app.select_item(&item.key);

        app.open_note_form(NoteAction::Block);
        assert!(app.view.note_form.is_none());
        assert!(app.view.status_is_error);
        assert!(app.view.status.contains("can be blocked"));

        // In Progress is workable, so the prompt opens as before.
        app.store
            .move_item(app.board.id, &item.key, Status::InProgress)
            .unwrap();
        app.load_items().unwrap();
        app.select_item(&item.key);
        app.open_note_form(NoteAction::Block);
        assert!(app.view.note_form.is_some());
        assert!(!app.view.status_is_error);
    }

    #[test]
    fn focus_says_why_there_is_nothing_to_jump_to() {
        let mut app = test_app();

        app.handle_key(KeyCode::Char('f'), KeyModifiers::NONE);
        assert!(app.view.status_is_error);
        assert_eq!(app.view.status, "no item selected");

        app.store
            .create_item(app.board.id, &sample_new_item("work"), None)
            .unwrap();
        app.load_items().unwrap();
        app.handle_key(KeyCode::Char('f'), KeyModifiers::NONE);
        assert!(app.view.status_is_error);
        assert_eq!(app.view.status, "S-1 has not been started yet");
    }

    #[test]
    fn unlink_without_a_link_reports_immediately() {
        let mut app = test_app();
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("work"), None)
            .unwrap();
        app.load_items().unwrap();
        app.select_item(&item.key);

        app.open_unlink();

        assert!(app.view.pending_unlink.is_none());
        assert!(app.view.status_is_error);
        assert!(app.view.status.contains("no link"));
    }
}
