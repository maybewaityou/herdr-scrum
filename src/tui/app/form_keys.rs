//! Keys for the modal forms, pickers and confirmation dialogs.

use crossterm::event::KeyCode;

use super::App;
use super::forms::{
    DropdownTarget, LinkField, NewItemField, NoteAction, NoteForm, ReworkField, SprintEditField,
    SprintField, StartField,
};
use super::item_moves::UndoMove;
use super::items::note_action_for_move;
use crate::domain::Status;
use crate::herdr::Herdr;
use crate::service::{clear_item_badges, refresh_workspace_summary, release_managed_tab};
use crate::tui::ui;

impl App {
    pub(super) fn key_pending_done(&mut self, code: KeyCode) {
        let Some(key) = self.view.pending_done.clone() else {
            return;
        };
        match code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.view.pending_done = None;
                self.spawn_done_flow(key);
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                self.view.pending_done = None;
                self.view.info("done cancelled".to_string());
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.view.done_scroll = self.view.done_scroll.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.view.done_scroll = self.view.done_scroll.saturating_add(1);
            }
            KeyCode::PageUp => {
                self.view.done_scroll = self.view.done_scroll.saturating_sub(10);
            }
            KeyCode::PageDown => {
                self.view.done_scroll = self.view.done_scroll.saturating_add(10);
            }
            _ => {}
        }
    }

    pub(super) fn key_pending_archive(&mut self, code: KeyCode) {
        let Some(pending) = self.view.pending_archive.clone() else {
            return;
        };
        match code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.view.pending_archive = None;
                self.apply_archive(pending.keys);
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                self.view.pending_archive = None;
                self.view
                    .info(ui::tr("archive cancelled · marks kept").to_string());
            }
            _ => {}
        }
    }

    pub(super) fn key_pending_unlink(&mut self, code: KeyCode) {
        let Some(item_key) = self.view.pending_unlink.clone() else {
            return;
        };
        match code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.view.pending_unlink = None;
                let herdr = Herdr::new();
                let existing = self.store.get_item(self.board.id, &item_key).ok().flatten();
                if let Some(item) = existing.as_ref() {
                    clear_item_badges(&herdr, &self.store, item, self.workspace_mode());
                }
                match self.store.unlink_item(self.board.id, &item_key) {
                    Ok(item) => {
                        if let Some(existing) = existing.as_ref() {
                            release_managed_tab(
                                &herdr,
                                &self.store,
                                existing,
                                self.workspace_mode(),
                            );
                        }
                        refresh_workspace_summary(
                            &herdr,
                            &self.store,
                            &self.board,
                            self.workspace_mode(),
                        );
                        self.view.info(format!("{} unlinked", item.key));
                        self.pending_select = Some(item.key);
                        self.reload_requested = true;
                    }
                    Err(error) => self.view.error(format!("unlink: {error}")),
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                self.view.pending_unlink = None;
                self.view.info("unlink cancelled".to_string());
            }
            _ => {}
        }
    }

    pub(super) fn key_batch_move(&mut self, code: KeyCode) {
        let Some(picker) = self.view.batch_move.clone() else {
            return;
        };
        match code {
            KeyCode::Esc => {
                self.view.batch_move = None;
                self.view.info(ui::tr("batch move cancelled").to_string());
            }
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
        match code {
            KeyCode::Esc => {
                self.view.move_picker = None;
                self.view.info(ui::tr("move cancelled").to_string());
            }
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

                // Unblocking goes through the note prompt rather than the
                // move service, so check open dependencies before asking.
                if target == Status::InProgress {
                    match self.store.open_blockers(self.board.id, &picker.item_key) {
                        Ok(blockers) if !blockers.is_empty() => {
                            self.view.error(format!(
                                "{} is blocked by {}; finish those first",
                                picker.item_key,
                                blockers
                                    .iter()
                                    .map(|item| item.key.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ));
                            return;
                        }
                        Ok(_) => {}
                        Err(error) => {
                            self.view.error(format!("move: {error}"));
                            return;
                        }
                    }
                }

                if let Some(action) = note_action_for_move(picker.from, target) {
                    self.view.note_form = Some(NoteForm {
                        item_key: picker.item_key.clone(),
                        action,
                        text: String::new(),
                    });
                    self.view.info(match action {
                        NoteAction::Block => "block: type a reason (Enter to submit)".to_string(),
                        NoteAction::Unblock => "unblock: type a note (Enter to submit)".to_string(),
                    });
                    return;
                }

                if target == Status::Done && picker.from == Status::Review {
                    self.spawn_done_flow(picker.item_key.clone());
                    return;
                }

                match self.move_with_side_effects(&picker.item_key, target, false) {
                    Ok(outcome) => {
                        let Some(item) = outcome.items.into_iter().next() else {
                            self.reload_requested = true;
                            return;
                        };
                        self.last_move = Some(UndoMove {
                            key: item.key.clone(),
                            from: picker.from,
                            to: item.status,
                        });
                        let mut message =
                            format!("{} -> {}", item.key, ui::status_label(item.status));
                        for warning in &outcome.warnings {
                            message.push_str(&format!(" · {warning}"));
                        }
                        for notice in &outcome.review_notices {
                            message.push_str(&format!(" · {notice}"));
                        }
                        self.view.info(message);
                        self.pending_select = Some(item.key);
                        self.reload_requested = true;
                    }
                    Err(error) => self.view.error(format!("move: {error:#}")),
                }
            }
            _ => {}
        }
    }

    /// The dropdown sits above every form so its keys are captured while a
    /// form (new item or start) is open behind it.
    pub(super) fn key_dropdown(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc => self.view.dropdown = None,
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
                self.view.info("start cancelled".to_string());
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
                self.view.link_form = None;
                self.view.info("link cancelled".to_string());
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
        let Some(form) = &mut self.view.rework_form else {
            return;
        };
        match (code, form.field) {
            (KeyCode::Esc, _) => {
                self.view.rework_form = None;
                self.view.info(ui::tr("rework cancelled"));
            }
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
                self.view.prompt_form = None;
                self.view.info("prompt cancelled".to_string());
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
                self.view.note_form = None;
                self.view.info("note cancelled".to_string());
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
                self.view.info("rename cancelled".to_string());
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
            KeyCode::Esc => {
                self.view.new_item = None;
                self.view.dropdown = None;
                self.view.info("new item cancelled".to_string());
            }
            KeyCode::Enter => {
                let Some(field) = self.view.new_item.as_ref().map(|form| form.field) else {
                    return;
                };
                if field.is_select() {
                    self.open_dropdown();
                } else if field.is_long_text() {
                    self.request_long_text();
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
                self.view.info("start sprint cancelled".to_string());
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
                self.view.sprint_edit_form = None;
                self.view.info("sprint edit cancelled".to_string());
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
        match code {
            KeyCode::Char('y') | KeyCode::Char('Y') => self.confirm_close_sprint(),
            KeyCode::Char('g') | KeyCode::Char('G') => {
                if let Some(preview) = &mut self.view.pending_close_sprint {
                    preview.cycle_goal_met();
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                self.view.pending_close_sprint = None;
                self.view.info("close sprint cancelled".to_string());
            }
            _ => {}
        }
    }
}
