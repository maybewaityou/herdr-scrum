//! Keys for the modal forms, pickers and confirmation dialogs.

use crossterm::event::KeyCode;

use super::App;
use super::drafts::{self, FormDraft};
use super::forms::{
    DropdownTarget, LinkField, NewItemField, NoteAction, NoteForm, ReworkField, SprintEditField,
    SprintField, StartField,
};
use super::item_moves::UndoMove;
use super::items::note_action_for_move;
use super::view::scroll_by;
use crate::domain::{ChangeAction, Status};
use crate::herdr::Herdr;
use crate::service::moves::guard_blockers;
use crate::service::{MoveOptions, refresh_workspace_summary, release_items};
use crate::tui::ui::{self, restore_first, status_text};

impl App {
    pub(super) fn key_pending_done(&mut self, code: KeyCode) {
        let Some(key) = self.view.pending_done.clone() else {
            return;
        };
        let quit = self.view.keymap.is_quit(code);
        if quit || code == KeyCode::Esc {
            self.view.pending_done = None;
            self.view.info(status_text!("done cancelled"));
            return;
        }
        match code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.view.pending_done = None;
                self.spawn_done_flow(key);
            }
            KeyCode::Char('n') | KeyCode::Char('N') => {
                self.view.pending_done = None;
                self.view.info(status_text!("done cancelled"));
            }
            KeyCode::Up | KeyCode::Char('k') => scroll_by(&self.view.done_scroll, -1),
            KeyCode::Down | KeyCode::Char('j') => scroll_by(&self.view.done_scroll, 1),
            KeyCode::PageUp => scroll_by(&self.view.done_scroll, -10),
            KeyCode::PageDown => scroll_by(&self.view.done_scroll, 10),
            _ => {}
        }
    }

    pub(super) fn key_pending_archive(&mut self, code: KeyCode) {
        let Some(pending) = self.view.pending_archive.clone() else {
            return;
        };
        let quit = self.view.keymap.is_quit(code);
        if quit || code == KeyCode::Esc {
            self.view.pending_archive = None;
            self.view
                .info(status_text!("archive cancelled · marks kept"));
            return;
        }
        match code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.view.pending_archive = None;
                self.apply_archive(pending.keys, pending.restoring);
            }
            KeyCode::Char('n') | KeyCode::Char('N') => {
                self.view.pending_archive = None;
                self.view
                    .info(status_text!("archive cancelled · marks kept"));
            }
            _ => {}
        }
    }

    pub(super) fn key_pending_unplan(&mut self, code: KeyCode) {
        let quit = self.view.keymap.is_quit(code);
        if quit || code == KeyCode::Esc {
            self.view.pending_unplan = None;
            self.view
                .info(status_text!("return to the backlog cancelled · marks kept"));
            return;
        }
        match code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                if let Some(pending) = self.view.pending_unplan.take() {
                    self.confirm_scope_change(&pending.sprint, &pending.change);
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') => {
                self.view.pending_unplan = None;
                self.view
                    .info(status_text!("return to the backlog cancelled · marks kept"));
            }
            _ => {}
        }
    }

    pub(super) fn key_pending_unlink(&mut self, code: KeyCode) {
        let Some(item_key) = self.view.pending_unlink.clone() else {
            return;
        };
        let quit = self.view.keymap.is_quit(code);
        if quit || code == KeyCode::Esc {
            self.view.pending_unlink = None;
            self.view.info(status_text!("unlink cancelled"));
            return;
        }
        match code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.view.pending_unlink = None;
                let herdr = Herdr::new();
                let existing = self.store.get_item(self.board.id, &item_key).ok().flatten();
                match self.store.unlink_item(self.board.id, &item_key) {
                    Ok(item) => {
                        let released = existing.as_slice();
                        let left_open =
                            release_items(&herdr, &self.store, &self.board, released, &self.config);
                        refresh_workspace_summary(
                            &herdr,
                            &self.store,
                            &self.board,
                            self.workspace_mode(),
                        );
                        let mut message = status_text!("{} unlinked", item.key);
                        message.push_left_open(&left_open);
                        self.view.info(message);
                        self.pending_select = Some(item.key);
                        self.reload_requested = true;
                    }
                    Err(error) => self.view.error(status_text!("unlink: {}", error)),
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') => {
                self.view.pending_unlink = None;
                self.view.info(status_text!("unlink cancelled"));
            }
            _ => {}
        }
    }

    pub(super) fn key_batch_move(&mut self, code: KeyCode) {
        let Some(picker) = self.view.batch_move.clone() else {
            return;
        };
        let quit = self.view.keymap.is_quit(code);
        if quit || code == KeyCode::Esc {
            self.view.batch_move = None;
            self.view.info(status_text!("batch move cancelled"));
            return;
        }
        match code {
            KeyCode::Up | KeyCode::Char('k') => {
                if let Some(picker) = &mut self.view.batch_move {
                    let len = picker.options.len();
                    picker.selected = (picker.selected + len - 1) % len;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if let Some(picker) = &mut self.view.batch_move {
                    let len = picker.options.len();
                    picker.selected = (picker.selected + 1) % len;
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                let target = picker.options.get(picker.selected).copied();
                self.view.batch_move = None;
                if let Some(target) = target {
                    self.submit_batch_move(picker.item_keys, target);
                }
            }
            _ => {}
        }
    }

    pub(super) fn key_move_picker(&mut self, code: KeyCode) {
        let Some(picker) = self.view.move_picker.clone() else {
            return;
        };
        let quit = self.view.keymap.is_quit(code);
        if quit || code == KeyCode::Esc {
            self.view.move_picker = None;
            self.view.info(status_text!("move cancelled"));
            return;
        }
        match code {
            KeyCode::Up | KeyCode::Char('k') => {
                if let Some(picker) = &mut self.view.move_picker {
                    let len = picker.options.len();
                    picker.selected = (picker.selected + len - 1) % len;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if let Some(picker) = &mut self.view.move_picker {
                    let len = picker.options.len();
                    picker.selected = (picker.selected + 1) % len;
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                let target = picker.options.get(picker.selected).copied();
                self.view.move_picker = None;
                let Some(target) = target else {
                    return;
                };

                // The item may have changed while the picker was open.
                let current = self
                    .store
                    .get_item(self.board.id, &picker.item_key)
                    .ok()
                    .flatten();
                if let Some(item) = &current
                    && item.archived_at.is_some()
                {
                    self.view.error(restore_first(&item.key, &self.view.keymap));
                    return;
                }
                let from = current.as_ref().map_or(picker.from, |item| item.status);

                // Unblocking goes through the note prompt rather than the
                // move service, so check open dependencies before asking.
                let key = &picker.item_key;
                if let Err(error) = guard_blockers(&self.store, &self.board, key, target, false) {
                    let why = self.explain(&error);
                    self.view.error(status_text!("move: {}", why));
                    return;
                }

                if let Some(action) = note_action_for_move(from, target) {
                    let key = picker.item_key.clone();
                    let mut form = NoteForm {
                        item_key: key.clone(),
                        action,
                        text: String::new(),
                    };
                    if let Some(text) = self.unsent_note(&key, action) {
                        form.text = text;
                    } else if let Some(FormDraft::Note {
                        item_key,
                        action: saved,
                        text,
                    }) = self.saved_draft(&drafts::note_key(&key, action))
                        && item_key == key
                        && saved == action
                    {
                        form.text = text;
                    }
                    self.view.note_form = Some(form);
                    self.view.info(match action {
                        NoteAction::Block => status_text!("block: type a reason"),
                        NoteAction::Unblock => status_text!("unblock: type a note"),
                    });
                    return;
                }

                if target == Status::Done && picker.from == Status::Review {
                    self.spawn_done_flow(picker.item_key.clone());
                    return;
                }
                if self.is_joined() {
                    self.change_elsewhere(&picker.item_key, |seen| ChangeAction::Move {
                        to: target,
                        seen: seen.status,
                    });
                    return;
                }

                let options = MoveOptions::default();
                match self.move_with_side_effects(&picker.item_key, target, options) {
                    Ok(outcome) => {
                        let Some(item) = outcome.items.into_iter().next() else {
                            self.reload_requested = true;
                            return;
                        };
                        self.last_move = Some(UndoMove {
                            key: item.key.clone(),
                            from,
                            to: item.status,
                        });
                        let mut message =
                            status_text!("{} -> {}", item.key, ui::status_label(item.column()));
                        for warning in &outcome.warnings {
                            message.push(self.message(warning));
                        }
                        message.push_left_open(&outcome.left_open);
                        for notice in &outcome.review_notices {
                            message.push(self.notice(notice));
                        }
                        self.view.info(message);
                        self.pending_select = Some(item.key);
                        self.reload_requested = true;
                    }
                    Err(error) => {
                        let why = self.explain(&error);
                        self.view.error(status_text!("move: {}", why));
                    }
                }
            }
            _ => {}
        }
    }

    /// The dropdown sits above every form so its keys are captured while a
    /// form (new item or start) is open behind it.
    pub(super) fn key_dropdown(&mut self, code: KeyCode) {
        let quit = self.view.keymap.is_quit(code);
        if quit || code == KeyCode::Esc {
            self.view.dropdown = None;
            return;
        }
        match code {
            KeyCode::Up | KeyCode::Char('k') => {
                if let Some(dropdown) = &mut self.view.dropdown {
                    let len = dropdown.options.len().max(1);
                    dropdown.selected = (dropdown.selected + len - 1) % len;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if let Some(dropdown) = &mut self.view.dropdown {
                    let len = dropdown.options.len().max(1);
                    dropdown.selected = (dropdown.selected + 1) % len;
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                let Some(dropdown) = self.view.dropdown.take() else {
                    return;
                };
                let choice = dropdown.options.get(dropdown.selected).cloned();
                let Some(choice) = choice else {
                    return;
                };
                match dropdown.target {
                    DropdownTarget::NewItem(field) => {
                        if let Some(form) = &mut self.view.new_item {
                            form.apply_choice(field, dropdown.selected);
                        }
                    }
                    DropdownTarget::AgentKind => {
                        if let Some(form) = &mut self.view.start_form {
                            form.agent_kind = choice;
                            form.fallback = None;
                        }
                    }
                    DropdownTarget::MachineColor => {
                        if let Some(form) = &mut self.view.machine_form {
                            form.choose_color(dropdown.selected);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn key_start_form(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc => {
                self.view.start_form = None;
                self.view.info(status_text!("start cancelled"));
            }
            KeyCode::Tab | KeyCode::Down => {
                if let Some(form) = &mut self.view.start_form {
                    form.next_field();
                }
            }
            KeyCode::BackTab | KeyCode::Up => {
                if let Some(form) = &mut self.view.start_form {
                    form.prev_field();
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                let Some(field) = self.view.start_form.as_ref().map(|form| form.field) else {
                    return;
                };
                match field {
                    StartField::Agent => self.open_agent_dropdown(),
                    StartField::DryRun => {
                        if let Some(form) = &mut self.view.start_form {
                            form.dry_run = !form.dry_run;
                        }
                    }
                    StartField::Start => self.run_start(),
                }
            }
            _ => {}
        }
    }

    pub(super) fn key_link_form(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc => {
                let key = self
                    .view
                    .link_form
                    .as_ref()
                    .map(|form| drafts::link_key(&form.item_key));
                self.view.link_form = None;
                if let Some(key) = key {
                    self.discard_draft(&key);
                }
                self.view.info(status_text!("link cancelled"));
            }
            KeyCode::Tab | KeyCode::Down => {
                if let Some(form) = &mut self.view.link_form {
                    form.next_field();
                }
            }
            KeyCode::BackTab | KeyCode::Up => {
                if let Some(form) = &mut self.view.link_form {
                    form.prev_field();
                }
            }
            KeyCode::Enter => {
                let Some(field) = self.view.link_form.as_ref().map(|form| form.field) else {
                    return;
                };
                match field {
                    LinkField::Workspace | LinkField::Tab | LinkField::Pane | LinkField::Agent => {
                        if let Some(form) = &mut self.view.link_form {
                            form.next_field();
                        }
                    }
                    LinkField::Link => self.submit_link(),
                }
            }
            KeyCode::Backspace => {
                if let Some(form) = &mut self.view.link_form {
                    form.backspace();
                }
            }
            KeyCode::Char(character) => {
                if let Some(form) = &mut self.view.link_form {
                    form.input_char(character);
                }
            }
            _ => {}
        }
    }

    pub(super) fn key_rework_form(&mut self, code: KeyCode) {
        if code == KeyCode::Esc {
            let key = self
                .view
                .rework_form
                .as_ref()
                .map(|form| drafts::rework_key(&form.item_key));
            self.view.rework_form = None;
            if let Some(key) = key {
                self.discard_draft(&key);
            }
            self.view.info(status_text!("rework cancelled"));
            return;
        }
        let Some(form) = &mut self.view.rework_form else {
            return;
        };
        match (code, form.field) {
            (KeyCode::Tab | KeyCode::BackTab, _) => form.switch_field(),
            (KeyCode::Up, _) => form.scroll_by(-1),
            (KeyCode::Down, _) => form.scroll_by(1),
            (KeyCode::PageUp, _) => form.scroll_by(-10),
            (KeyCode::PageDown, _) => form.scroll_by(10),
            (KeyCode::Enter, ReworkField::Reason) => self.request_rework_text(),
            (KeyCode::Enter, ReworkField::Send) => self.submit_rework(),
            (KeyCode::Backspace, ReworkField::Reason) => form.backspace(),
            (KeyCode::Char(character), ReworkField::Reason) => form.input_char(character),
            _ => {}
        }
    }

    pub(super) fn key_prompt_form(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc => {
                let key = self
                    .view
                    .prompt_form
                    .as_ref()
                    .map(|form| drafts::prompt_key(&form.item_key));
                self.view.prompt_form = None;
                if let Some(key) = key {
                    self.discard_draft(&key);
                }
                self.view.info(status_text!("prompt cancelled"));
            }
            KeyCode::Enter => self.submit_prompt(),
            KeyCode::Backspace => {
                if let Some(form) = &mut self.view.prompt_form {
                    form.text.pop();
                }
            }
            KeyCode::Char(character) => {
                if let Some(form) = &mut self.view.prompt_form {
                    form.text.push(character);
                }
            }
            _ => {}
        }
    }

    pub(super) fn key_note_form(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc => {
                let key = self
                    .view
                    .note_form
                    .as_ref()
                    .map(|form| drafts::note_key(&form.item_key, form.action));
                self.view.note_form = None;
                if let Some(key) = key {
                    self.discard_draft(&key);
                    self.forget_unsent_note(&key);
                }
                self.view.info(status_text!("note cancelled"));
            }
            KeyCode::Enter => self.submit_note(),
            KeyCode::Backspace => {
                if let Some(form) = &mut self.view.note_form {
                    form.text.pop();
                }
            }
            KeyCode::Char(character) => {
                if let Some(form) = &mut self.view.note_form {
                    form.text.push(character);
                }
            }
            _ => {}
        }
    }

    pub(super) fn key_rename_form(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc => {
                self.view.rename_form = None;
                self.discard_draft(drafts::rename_key());
                self.view.info(status_text!("rename cancelled"));
            }
            KeyCode::Enter => self.submit_rename(),
            KeyCode::Backspace => {
                if let Some(form) = &mut self.view.rename_form {
                    form.text.pop();
                }
            }
            KeyCode::Char(character) => {
                if let Some(form) = &mut self.view.rename_form {
                    form.text.push(character);
                }
            }
            _ => {}
        }
    }

    pub(super) fn key_new_item(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc if self.view.is_editing() => self.close_edit_form(),
            KeyCode::Esc => {
                self.view.new_item = None;
                self.view.dropdown = None;
                self.discard_draft(drafts::new_item_key());
                self.view.info(status_text!("new item cancelled"));
            }
            KeyCode::Enter => {
                let Some(field) = self.view.new_item.as_ref().map(|form| form.field) else {
                    return;
                };
                if field.is_select() {
                    self.open_dropdown();
                } else if field.is_long_text() {
                    self.request_long_text();
                } else if field == NewItemField::Create && self.view.is_editing() {
                    self.save_edit_form();
                } else if field == NewItemField::Create {
                    self.create_item_from_form();
                } else if let Some(form) = &mut self.view.new_item {
                    form.next_field();
                }
            }
            KeyCode::Char(' ') => {
                if self
                    .view
                    .new_item
                    .as_ref()
                    .is_some_and(|form| form.field.is_select())
                {
                    self.open_dropdown();
                } else if let Some(form) = &mut self.view.new_item {
                    form.input_char(' ');
                }
            }
            KeyCode::Tab | KeyCode::Down => {
                if let Some(form) = &mut self.view.new_item {
                    form.next_field();
                }
            }
            KeyCode::BackTab | KeyCode::Up => {
                if let Some(form) = &mut self.view.new_item {
                    form.prev_field();
                }
            }
            KeyCode::Left => {
                if let Some(form) = &mut self.view.new_item {
                    form.adjust(-1);
                }
            }
            KeyCode::Right => {
                if let Some(form) = &mut self.view.new_item {
                    form.adjust(1);
                }
            }
            KeyCode::Backspace => {
                if let Some(form) = &mut self.view.new_item {
                    form.backspace();
                }
            }
            KeyCode::Char(character) => {
                if let Some(form) = &mut self.view.new_item {
                    form.input_char(character);
                }
            }
            _ => {}
        }
    }

    pub(super) fn key_sprint_form(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc => {
                self.view.sprint_form = None;
                self.discard_draft(drafts::sprint_key());
                self.view.info(status_text!("start sprint cancelled"));
            }
            KeyCode::Enter => {
                let Some(field) = self.view.sprint_form.as_ref().map(|form| form.field) else {
                    return;
                };
                if field == SprintField::Start {
                    self.submit_sprint_form();
                } else if field == SprintField::Mode {
                    if let Some(form) = &mut self.view.sprint_form {
                        form.toggle_mode();
                    }
                } else if let Some(form) = &mut self.view.sprint_form {
                    form.next_field();
                }
            }
            KeyCode::Left | KeyCode::Right
                if self.view.sprint_form.as_ref().map(|form| form.field)
                    == Some(SprintField::Mode) =>
            {
                if let Some(form) = &mut self.view.sprint_form {
                    form.toggle_mode();
                }
            }
            KeyCode::Char(' ')
                if self.view.sprint_form.as_ref().map(|form| form.field)
                    == Some(SprintField::Mode) =>
            {
                if let Some(form) = &mut self.view.sprint_form {
                    form.toggle_mode();
                }
            }
            KeyCode::Tab | KeyCode::Down => {
                if let Some(form) = &mut self.view.sprint_form {
                    form.next_field();
                }
            }
            KeyCode::BackTab | KeyCode::Up => {
                if let Some(form) = &mut self.view.sprint_form {
                    form.prev_field();
                }
            }
            KeyCode::Backspace => {
                if let Some(form) = &mut self.view.sprint_form {
                    form.backspace();
                }
            }
            KeyCode::Char(character) => {
                if let Some(form) = &mut self.view.sprint_form {
                    form.input_char(character);
                }
            }
            _ => {}
        }
    }

    pub(super) fn key_sprint_edit_form(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc => {
                let key = self
                    .view
                    .sprint_edit_form
                    .as_ref()
                    .map(|form| drafts::sprint_edit_key(form.sprint_id));
                self.view.sprint_edit_form = None;
                if let Some(key) = key {
                    self.discard_draft(&key);
                }
                self.view.info(status_text!("sprint edit cancelled"));
            }
            KeyCode::Enter => {
                let Some(field) = self.view.sprint_edit_form.as_ref().map(|form| form.field) else {
                    return;
                };
                if field == SprintEditField::Save {
                    self.submit_sprint_edit_form();
                } else if let Some(form) = &mut self.view.sprint_edit_form {
                    form.next_field();
                }
            }
            KeyCode::Tab | KeyCode::Down => {
                if let Some(form) = &mut self.view.sprint_edit_form {
                    form.next_field();
                }
            }
            KeyCode::BackTab | KeyCode::Up => {
                if let Some(form) = &mut self.view.sprint_edit_form {
                    form.prev_field();
                }
            }
            KeyCode::Backspace => {
                if let Some(form) = &mut self.view.sprint_edit_form {
                    form.backspace();
                }
            }
            KeyCode::Char(character) => {
                if let Some(form) = &mut self.view.sprint_edit_form {
                    form.input_char(character);
                }
            }
            _ => {}
        }
    }

    pub(super) fn key_pending_close_sprint(&mut self, code: KeyCode) {
        let quit = self.view.keymap.is_quit(code);
        if quit || code == KeyCode::Esc {
            self.view.pending_close_sprint = None;
            self.view.info(status_text!("close sprint cancelled"));
            return;
        }
        match code {
            KeyCode::Char('y') | KeyCode::Char('Y') => self.confirm_close_sprint(),
            KeyCode::Char('g') | KeyCode::Char('G') => {
                if let Some(preview) = &mut self.view.pending_close_sprint {
                    preview.cycle_goal_met();
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') => {
                self.view.pending_close_sprint = None;
                self.view.info(status_text!("close sprint cancelled"));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};

    use crate::domain::Status;
    use crate::tui::app::App;
    use crate::tui::app::forms::{SprintField, SprintMode};
    use crate::tui::app::test_support::*;
    use crate::tui::app::view::Modal;

    /// Press `keys` and then Esc once. Whether the overlay on top is still open.
    #[track_caller]
    fn asks_after(app: &mut App, keys: &[KeyCode]) -> bool {
        for key in keys {
            app.handle_key(*key, KeyModifiers::NONE);
        }
        let open = app.view.active_modal();
        assert!(open.is_some());
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(!app.should_quit);
        let asks = app.view.active_modal() == open;
        assert_eq!(app.view.asks_to_discard, asks);
        asks
    }

    #[test]
    fn a_new_item_asks_about_everything_that_was_chosen_or_written() {
        use KeyCode::{Backspace, Char, Right, Tab};
        for (keys, asks) in [
            (&[Char('n')][..], false),
            (&[Char('n'), Tab, Tab], false),
            (&[Char('n'), Char('a')], true),
            // Also from another field than the one with the text.
            (&[Char('n'), Char('a'), Tab, Tab], true),
            (&[Char('n'), Char('a'), Backspace], false),
            (&[Char('n'), Tab, Right], true),
            (&[Char('n'), Tab, Right, KeyCode::Left], false),
        ] {
            assert_eq!(asks_after(&mut test_app(), keys), asks, "{keys:?}");
        }
    }

    #[test]
    fn text_from_the_editor_is_asked_about_as_well() {
        let mut app = test_app();
        app.handle_key(KeyCode::Char('n'), KeyModifiers::NONE);
        for _ in 0..7 {
            app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
        }
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        let request = app.take_long_text_request().expect("editor");
        app.apply_long_text(request.target, edited("a long\ndescription"));

        assert!(asks_after(&mut app, &[]));
        let form = app.view.new_item.as_ref().expect("form");
        assert_eq!(form.description, "a long\ndescription");
        assert!(!asks_after(&mut app, &[]));
    }

    #[test]
    fn esc_in_a_list_only_closes_the_list() {
        use KeyCode::{Char, Enter, Tab};
        let mut app = test_app();
        assert!(!asks_after(&mut app, &[Char('n'), Char('a'), Tab, Enter]));
        assert_eq!(app.view.active_modal(), Some(Modal::NewItem));
        assert!(asks_after(&mut app, &[]));
    }

    #[test]
    fn a_sprint_asks_only_when_it_is_not_as_proposed() {
        use KeyCode::{Backspace, Char, Right, Tab};
        for active in [false, true] {
            for (keys, asks) in [
                (&[Char('S')][..], false),
                (&[Char('S'), Tab, Tab, Tab], false),
                (&[Char('S'), Char('7')], true),
                (&[Char('S'), Char('7'), Backspace], false),
                (&[Char('S'), Tab, Char('g')], true),
                (&[Char('S'), Tab, Tab, Right], true),
                (&[Char('S'), Tab, Tab, Right, Right], false),
            ] {
                let mut app = test_app();
                if active {
                    app.store
                        .start_sprint(app.board.id, "s1", 7, Some("ship"))
                        .expect("sprint");
                    app.reload();
                }
                assert_eq!(asks_after(&mut app, keys), asks, "{active} {keys:?}");
                if let Some(form) = &app.view.sprint_form {
                    let start = form.proposed.1 == SprintMode::StartNow;
                    assert_eq!(start, !active);
                    assert_ne!(form.field, SprintField::Start);
                }
            }
        }
    }

    #[test]
    fn a_form_with_the_present_values_asks_only_when_they_differ() {
        use KeyCode::{Backspace, Char, Tab};
        let mut app = test_app();
        app.store
            .start_sprint(app.board.id, "s1", 7, Some("ship"))
            .expect("sprint");
        let item = sample_new_item("first");
        app.store
            .create_item(app.board.id, &item, None)
            .expect("item");
        app.store
            .move_item(app.board.id, "S-1", Status::Ready)
            .expect("move");
        app.store
            .start_item_link(app.board.id, "S-1", "w1", "w1:p1", None, "dev")
            .expect("link");
        app.reload();
        app.select_item("S-1");
        for key in ['R', 'E', 'L'] {
            assert!(!asks_after(&mut app, &[Char(key), Tab]), "{key}");
            assert!(asks_after(&mut app, &[Char(key), Char('x')]), "{key}");
            assert!(!asks_after(&mut app, &[Backspace]), "{key}");
            assert!(asks_after(&mut app, &[Char(key), Backspace]), "{key}");
            assert!(!asks_after(&mut app, &[]), "{key}");
        }
        assert_eq!(app.board.name, "Demo");
    }
}
