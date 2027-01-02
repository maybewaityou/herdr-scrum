//! Key dispatch: the board keys and the read-only overlays.
//!
//! [`App::handle_key`] routes each key to the topmost open overlay first.

use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyModifiers};

use super::App;
use super::drafts;
use super::forms::NoteAction;
use super::keymap::KeyAction;
use super::retro::ExistingDocument;
use super::view::{ChatRole, Modal, SprintView, scroll_by};
use crate::tui::ui::{restore_first, status_text};

impl App {
    pub(super) fn has_modal(&self) -> bool {
        self.view.active_modal().is_some()
    }

    fn run_key_action(&mut self, action: KeyAction) {
        let is_refused = match action {
            // The changes are on the other Machine. Focus asks that one to show the agent.
            KeyAction::Diff => self.guard_work_is_here(),
            // On a Board Copy, `service::focus` jumps here only to what this computer has.
            KeyAction::Focus => false,
            // It has more to say about this.
            KeyAction::Assign => self.guard_machines_are_here(),
            action => self.guard_changes_elsewhere(action),
        };
        if is_refused {
            return;
        }
        // With marks this is about the marked items, whatever is selected.
        let is_for_marked = matches!(
            action,
            KeyAction::Plan | KeyAction::Assign | KeyAction::Move | KeyAction::Start
        ) && !self.view.marked.is_empty();
        // Only viewing, marking, toggling columns and the archive/restore
        // toggle are meaningful on an archived card.
        if matches!(
            action,
            KeyAction::Edit
                | KeyAction::Move
                | KeyAction::Start
                | KeyAction::Review
                | KeyAction::Rework
                | KeyAction::Prompt
                | KeyAction::Done
                | KeyAction::Block
                | KeyAction::Unblock
                | KeyAction::Rename
                | KeyAction::Link
                | KeyAction::Unlink
                | KeyAction::Focus
                | KeyAction::Plan
                | KeyAction::RankUp
                | KeyAction::RankDown
                | KeyAction::Depend
                | KeyAction::Assign
        ) && !is_for_marked
            && self.guard_archived_selection()
        {
            return;
        }
        match action {
            KeyAction::NewItem => self.request_new_item(),
            KeyAction::Edit => self.request_edit(),
            KeyAction::Move => self.open_move_picker(),
            KeyAction::Start => self.open_start_form(),
            KeyAction::Review => self.open_review_form(),
            KeyAction::Diff => self.show_selected_diff(),
            KeyAction::Rework => self.open_rework_form(),
            KeyAction::Prompt => self.open_prompt_form(),
            KeyAction::Done => self.request_done(),
            KeyAction::Block => self.open_note_form(NoteAction::Block),
            KeyAction::Unblock => self.open_note_form(NoteAction::Unblock),
            KeyAction::Rename => self.open_rename_form(),
            KeyAction::Link => self.open_link_form(),
            KeyAction::Unlink => self.open_unlink(),
            KeyAction::Focus => self.focus_selected_item(),
            KeyAction::Plan if is_for_marked => self.plan_marked_items(),
            KeyAction::Plan => self.plan_selected_item(),
            KeyAction::Depend => self.open_dependencies(),
            KeyAction::Assign => self.open_machines(),
            KeyAction::Archive => self.archive_marked(),
            KeyAction::RankUp => self.rank_selected(false),
            KeyAction::RankDown => self.rank_selected(true),
            KeyAction::Mark => self.toggle_mark(),
            KeyAction::Filter => self.view.start_filter(),
            KeyAction::ClearFilter => self.view.clear_filter(),
            KeyAction::YourTurn => self.select_next_turn(),
            KeyAction::Reload => self.reload_requested = true,
            KeyAction::EditConfig => self.config_requested = true,
            KeyAction::Help => {
                self.view.help_open = true;
                self.view.help_scroll.set(0);
            }
            KeyAction::Quit => self.leave_one_layer(),
            KeyAction::SprintStart => self.open_sprint_form(),
            KeyAction::SprintEdit => self.open_sprint_edit_form(),
            KeyAction::SprintClose => self.request_close_sprint(),
            KeyAction::SprintHistory => self.open_sprint_history(),
            KeyAction::Boards => self.open_boards(),
            KeyAction::Standup => self.open_standup(),
            KeyAction::Planner => self.open_planner(),
            KeyAction::ToggleCancelled => {
                self.view.toggle_cancelled();
                self.view.info(if self.view.show_cancelled {
                    status_text!("cancelled column shown")
                } else {
                    status_text!("cancelled column hidden")
                });
            }
            KeyAction::ToggleDetails => self.view.toggle_details(),
            KeyAction::ToggleExpand => self.view.toggle_expand(),
            KeyAction::ToggleArchived => {
                self.view.toggle_archived();
                self.view.info(if self.view.show_archived {
                    status_text!("archived column shown")
                } else {
                    status_text!("archived column hidden")
                });
                // Hiding the column makes archived cards unreachable, so drop
                // their marks; otherwise the batch actions would see ghosts.
                if !self.view.show_archived {
                    let hidden_archived: HashSet<String> = self
                        .view
                        .items
                        .iter()
                        .filter(|item| item.archived_at.is_some())
                        .map(|item| item.key.clone())
                        .collect();
                    self.view
                        .marked
                        .retain(|key| !hidden_archived.contains(key));
                }
                // Archived items are only fetched while the column is visible.
                self.reload_requested = true;
            }
            KeyAction::Burndown => self.open_burndown(),
            KeyAction::Cfd => self.open_cfd(),
            KeyAction::Flow => self.open_flow(),
            KeyAction::Swimlane => self.open_swimlane(),
            KeyAction::FollowUps => self.open_follow_ups(),
            KeyAction::Push => self.open_push(),
            KeyAction::SprintReview => match self.sprint_for_event() {
                Ok(sprint) => self.open_sprint_review(&sprint, false),
                Err(error) => self
                    .view
                    .error(status_text!("sprint review: {}", format_args!("{error:#}"))),
            },
            KeyAction::Retro => match self.sprint_for_event() {
                Ok(sprint) => self.open_retro(&sprint),
                Err(error) => self
                    .view
                    .error(status_text!("retro: {}", format_args!("{error:#}"))),
            },
        }
    }

    pub fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        // A click before this key and one after it are not a double click.
        self.last_click = None;
        let before = self.view.active_modal();
        self.dispatch_key(code, modifiers);
        self.view.prune_form_problems();
        if self.view.active_modal() != before {
            self.let_go_of_scroll();
        }
    }

    /// Do on the board what the key of this `action` does, whichever that is.
    pub(super) fn handle_action(&mut self, action: KeyAction) {
        self.last_click = None;
        if self.notice_deleted_boards() {
            return;
        }
        self.view.clear_status();
        self.asked_changes.watched = None;
        self.run_key_action(action);
        self.let_go_of_scroll();
    }

    pub(super) fn dispatch_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        // Ctrl-C quits from anywhere, including every overlay and form.
        if code == KeyCode::Char('c') && modifiers.contains(KeyModifiers::CONTROL) {
            self.should_quit = true;
            return;
        }
        // The key was meant for what is on the screen, which is gone now.
        if self.notice_deleted_boards() {
            return;
        }
        // What the last action came to has been read by now.
        self.view.clear_status();
        // Esc closes a form, and it is easily pressed after typing. So the first one
        // only asks, and any other key goes on with the form.
        let asked = std::mem::take(&mut self.view.asks_to_discard);
        if code == KeyCode::Esc && !asked && self.view.has_unsaved_input() {
            self.view.asks_to_discard = true;
            return;
        }
        // A reason longer than the form can show scrolls with PgUp and PgDn.
        if matches!(code, KeyCode::PageUp | KeyCode::PageDown)
            && let Some(modal) = self.view.active_modal()
            && self.view.problem_max_scroll(modal) > 0
        {
            let lines = if code == KeyCode::PageUp { -10 } else { 10 };
            self.view.scroll_form_problem(modal, lines);
            return;
        }
        self.asked_changes.watched = None;
        // The topmost open overlay owns every key; see `BoardView::open_modals`.
        match self.view.active_modal() {
            Some(modal) if self.view.form_waits(modal).is_some() => {
                self.key_waiting_form(modal, code);
            }
            Some(Modal::More) => self.key_more(code, modifiers),
            Some(Modal::ClickQuestion) => self.key_click_question(code),
            Some(Modal::TextBox) => self.key_text_box(code, modifiers),
            Some(Modal::PlannerPreview) => self.key_planner_preview(code),
            Some(Modal::Planner) => self.key_planner(code, modifiers),
            Some(Modal::Help) => self.key_help(code),
            Some(Modal::Burndown) => self.key_burndown(code),
            Some(Modal::Cfd) => self.key_cfd(code),
            Some(Modal::Flow) => self.key_flow(code),
            Some(Modal::Swimlane) => self.key_swimlane(code),
            Some(Modal::SprintReview) => self.key_sprint_review(code),
            Some(Modal::Retro) => self.key_retro(code),
            Some(Modal::FollowUps) => self.key_follow_ups(code),
            Some(Modal::Standup) => self.key_standup(code),
            Some(Modal::ItemDetail) => self.key_item_detail(code, modifiers),
            Some(Modal::PendingDone) => self.key_pending_done(code),
            Some(Modal::Round) => self.key_round(code),
            Some(Modal::PendingArchive) => self.key_pending_archive(code),
            Some(Modal::PendingUnplan) => self.key_pending_unplan(code),
            Some(Modal::PromptPreview) => self.key_prompt_preview(code),
            Some(Modal::PendingUnlink) => self.key_pending_unlink(code),
            Some(Modal::EditConflict) => self.key_conflict(code),
            Some(Modal::BatchMove) => self.key_batch_move(code),
            Some(Modal::MovePicker) => self.key_move_picker(code),
            Some(Modal::Dependencies) => self.key_dependencies(code, modifiers),
            Some(Modal::Machines) => self.key_machines(code, modifiers),
            Some(Modal::MachineForm) => self.key_machine_form(code),
            Some(Modal::TakeBack) => self.key_take_back(code, modifiers),
            Some(Modal::Away) => self.key_away(code),
            Some(Modal::Dropdown) => self.key_dropdown(code),
            Some(Modal::StartForm) => self.key_start_form(code),
            Some(Modal::LinkForm) => self.key_link_form(code),
            Some(Modal::ReworkForm) => self.key_rework_form(code),
            Some(Modal::PromptForm) => self.key_prompt_form(code),
            Some(Modal::NoteForm) => self.key_note_form(code),
            Some(Modal::RenameForm) => self.key_rename_form(code),
            Some(Modal::NewItem) => self.key_new_item(code),
            Some(Modal::SprintForm) => self.key_sprint_form(code),
            Some(Modal::SprintEditForm) => self.key_sprint_edit_form(code),
            Some(Modal::PendingCloseSprint) => self.key_pending_close_sprint(code),
            Some(Modal::SprintHistory) => self.key_sprint_history(code),
            Some(Modal::Boards) => self.key_boards(code),
            Some(Modal::Push) => self.key_push(code),
            Some(Modal::EventPrompt) => self.key_event_prompt(code),
            Some(Modal::Deleted) => self.key_deleted(code),
            None => self.key_board(code, modifiers),
        }
    }

    /// The planner is a full-screen mode; it owns every key while open.
    fn key_planner_preview(&mut self, code: KeyCode) {
        let quit = self.view.keymap.is_quit(code);
        if quit || code == KeyCode::Esc {
            self.close_planner_preview();
            return;
        }
        match code {
            KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                self.accept_planner_plan();
            }
            KeyCode::Char('n') | KeyCode::Char('N') => self.close_planner_preview(),
            KeyCode::Up | KeyCode::Char('k') | KeyCode::PageUp => {
                if let Some(preview) = &self.view.planner_preview {
                    scroll_by(&preview.scroll, -3);
                }
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::PageDown => {
                if let Some(preview) = &self.view.planner_preview {
                    scroll_by(&preview.scroll, 3);
                }
            }
            _ => {}
        }
    }

    fn close_planner_preview(&mut self) {
        self.view.planner_preview = None;
        self.view.planner.note(
            ChatRole::Info,
            status_text!("plan preview closed · refine it and generate the plan again"),
        );
    }

    fn key_planner(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        match code {
            KeyCode::Esc => self.close_planner(),
            KeyCode::Char('l') if modifiers.contains(KeyModifiers::CONTROL) => {
                self.clear_planner();
            }
            KeyCode::Char('g') if modifiers.contains(KeyModifiers::CONTROL) => {
                self.generate_planner_plan();
            }
            KeyCode::Enter => self.submit_planner_message(),
            KeyCode::Backspace => {
                self.view.planner.input.pop();
            }
            KeyCode::Up | KeyCode::PageUp => scroll_by(&self.view.planner.scroll_back, 3),
            KeyCode::Down | KeyCode::PageDown => scroll_by(&self.view.planner.scroll_back, -3),
            KeyCode::Char(character) => self.view.planner.input.push(character),
            _ => {}
        }
    }

    /// The help reference is modal: it owns every key while open so a
    /// stray shortcut cannot mutate the board behind it.
    fn key_help(&mut self, code: KeyCode) {
        let quit = self.view.keymap.is_quit(code);
        if quit || code == KeyCode::Esc {
            self.view.help_open = false;
            return;
        }
        match code {
            KeyCode::Up | KeyCode::Char('k') => scroll_by(&self.view.help_scroll, -1),
            KeyCode::Down | KeyCode::Char('j') => scroll_by(&self.view.help_scroll, 1),
            KeyCode::PageUp => scroll_by(&self.view.help_scroll, -10),
            KeyCode::PageDown => scroll_by(&self.view.help_scroll, 10),
            KeyCode::Home => self.view.help_scroll.set(0),
            KeyCode::End => self.view.help_scroll.set(u16::MAX),
            KeyCode::Char(character)
                if self.view.keymap.action_for(character) == Some(KeyAction::Help) =>
            {
                self.view.help_open = false;
            }
            _ => {}
        }
    }

    fn key_burndown(&mut self, code: KeyCode) {
        if code == KeyCode::Esc || self.view.keymap.is_quit(code) {
            self.view.burndown = None;
            self.view.info(status_text!("burndown closed"));
        }
    }

    fn key_cfd(&mut self, code: KeyCode) {
        if code == KeyCode::Esc || self.view.keymap.is_quit(code) {
            self.view.cfd = None;
            self.view.info(status_text!("cfd closed"));
        }
    }

    fn key_flow(&mut self, code: KeyCode) {
        let quit = self.view.keymap.is_quit(code);
        let Some(flow) = &self.view.flow else {
            return;
        };
        if code == KeyCode::Esc || quit {
            self.view.flow = None;
            self.view.info(status_text!("flow closed"));
            return;
        }
        match code {
            KeyCode::Up | KeyCode::Char('k') | KeyCode::PageUp => scroll_by(&flow.scroll, -3),
            KeyCode::Down | KeyCode::Char('j') | KeyCode::PageDown => scroll_by(&flow.scroll, 3),
            KeyCode::Home => flow.scroll.set(0),
            _ => {}
        }
    }

    fn key_swimlane(&mut self, code: KeyCode) {
        let quit = self.view.keymap.is_quit(code);
        match code {
            _ if quit || code == KeyCode::Esc => {
                self.view.swimlane = None;
                self.view.info(status_text!("swimlane closed"));
            }
            KeyCode::Char('g') => {
                if let Some(swimlane) = self.view.swimlane.as_mut() {
                    swimlane.group_by = swimlane.next_group();
                }
            }
            _ => {}
        }
    }

    fn key_standup(&mut self, code: KeyCode) {
        let quit = self.view.keymap.is_quit(code);
        if code == KeyCode::Esc || quit || code == KeyCode::Char('t') {
            if self.view.standup.take().is_some() {
                self.view.info(status_text!("standup closed"));
            }
            return;
        }
        if matches!(code, KeyCode::Char('w')) && self.guard_on_main_machine() {
            return;
        }
        let Some(standup) = &self.view.standup else {
            return;
        };
        match code {
            KeyCode::Up | KeyCode::Char('k') | KeyCode::PageUp => scroll_by(&standup.scroll, -3),
            KeyCode::Down | KeyCode::Char('j') | KeyCode::PageDown => scroll_by(&standup.scroll, 3),
            KeyCode::Home => standup.scroll.set(0),
            KeyCode::Char('r') => self.refresh_standup(),
            KeyCode::Char('w') => self.write_standup(),
            _ => {}
        }
    }

    /// The detail overlay is read-only, so it only needs closing and
    /// scrolling. The key for editing leaves it and does the same as on the board.
    fn key_item_detail(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        let quit = self.view.keymap.is_quit(code);
        if code == KeyCode::Esc || quit || code == KeyCode::Enter {
            if self.view.item_detail.take().is_some() {
                self.view.info(status_text!("details closed"));
            }
            return;
        }
        let Some(detail) = &self.view.item_detail else {
            return;
        };
        match code {
            KeyCode::Up | KeyCode::Char('k') => scroll_by(&detail.scroll, -1),
            KeyCode::Down | KeyCode::Char('j') => scroll_by(&detail.scroll, 1),
            KeyCode::PageUp => scroll_by(&detail.scroll, -10),
            KeyCode::PageDown => scroll_by(&detail.scroll, 10),
            KeyCode::Home => detail.scroll.set(0),
            KeyCode::End => detail.scroll.set(u16::MAX),
            // Re-snapshot on the reload key so a task that finished in the
            // background can be read without closing and reopening the
            // overlay. Background refreshes keep the snapshot stable.
            KeyCode::Char(character)
                if !modifiers.contains(KeyModifiers::CONTROL)
                    && !modifiers.contains(KeyModifiers::ALT)
                    && self.view.keymap.action_for(character) == Some(KeyAction::Reload) =>
            {
                self.refresh_item_detail(false);
            }
            KeyCode::Char(character)
                if !modifiers.contains(KeyModifiers::CONTROL)
                    && !modifiers.contains(KeyModifiers::ALT)
                    && self.view.keymap.action_for(character) == Some(KeyAction::Edit) =>
            {
                let key = detail.item.key.clone();
                self.view.item_detail = None;
                // What the board has selected may have moved on meanwhile.
                self.select_item(&key);
                if self.view.selected_item().is_some_and(|it| it.key == key) {
                    self.run_key_action(KeyAction::Edit);
                } else {
                    self.view
                        .error(status_text!("{} is no longer available", key));
                }
            }
            _ => {}
        }
    }

    fn key_prompt_preview(&mut self, code: KeyCode) {
        let quit = self.view.keymap.is_quit(code);
        if code == KeyCode::Esc || quit || code == KeyCode::Enter {
            if self.view.prompt_preview.take().is_some() {
                self.view.info(status_text!("dry run preview closed"));
            }
            return;
        }
        let Some(preview) = &self.view.prompt_preview else {
            return;
        };
        match code {
            KeyCode::Up | KeyCode::Char('k') | KeyCode::PageUp => scroll_by(&preview.scroll, -3),
            KeyCode::Down | KeyCode::Char('j') | KeyCode::PageDown => scroll_by(&preview.scroll, 3),
            KeyCode::Home => preview.scroll.set(0),
            _ => {}
        }
    }

    fn key_sprint_history(&mut self, code: KeyCode) {
        let quit = self.view.keymap.is_quit(code);
        if code == KeyCode::Esc || quit || code == KeyCode::Char('V') {
            self.view.sprint_history = None;
            self.view.info(status_text!("sprint history closed"));
            return;
        }
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.select_sprint_view(-1),
            KeyCode::Down | KeyCode::Char('j') => self.select_sprint_view(1),
            KeyCode::Enter => self.apply_sprint_history_selection(),
            _ => {}
        }
    }

    fn key_filter(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        match code {
            KeyCode::Enter | KeyCode::Esc => self.view.filter_mode = false,
            KeyCode::Backspace => self.view.edit_filter(|filter| {
                filter.pop();
            }),
            KeyCode::Char('u') if modifiers.contains(KeyModifiers::CONTROL) => {
                self.view.edit_filter(String::clear);
            }
            KeyCode::Char(character) => self.view.edit_filter(|filter| filter.push(character)),
            _ => {}
        }
    }

    /// Keys on the board itself: the filter prompt, configured shortcuts and
    /// navigation.
    fn key_board(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        if self.view.filter_mode {
            self.key_filter(code, modifiers);
            return;
        }

        if let KeyCode::Char(character) = code
            && !modifiers.contains(KeyModifiers::CONTROL)
            && !modifiers.contains(KeyModifiers::ALT)
            && let Some(action) = self.view.keymap.action_for(character)
        {
            self.run_key_action(action);
            return;
        }

        match code {
            KeyCode::Esc => self.leave_one_layer(),
            KeyCode::Char('z') if modifiers.contains(KeyModifiers::CONTROL) => {
                self.undo_last_move()
            }
            KeyCode::Enter => self.open_item_detail(),
            // Nothing on the screen to scroll.
            KeyCode::Char('J' | 'K')
            | KeyCode::PageDown
            | KeyCode::PageUp
            | KeyCode::Home
            | KeyCode::End
                if !self.view.show_details => {}
            KeyCode::Char('J') | KeyCode::PageDown => self.view.scroll_details(3),
            KeyCode::Char('K') | KeyCode::PageUp => self.view.scroll_details(-3),
            KeyCode::Home => self.view.details_scroll.set(0),
            KeyCode::End => self.view.details_scroll.set(u16::MAX),
            KeyCode::Left | KeyCode::Char('h') => self.view.move_column(-1),
            KeyCode::Right | KeyCode::Char('l') => self.view.move_column(1),
            KeyCode::Up | KeyCode::Char('k') => {
                self.view.step_in_column(self.view.selected_col, -1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.view.step_in_column(self.view.selected_col, 1);
            }
            _ => {}
        }
    }

    /// `Esc` and the quit key step back one layer at a time; only the outermost one
    /// quits. The marks, filter and expanded column go first, then a closed sprint that
    /// the sprint history shows, and then the board itself.
    fn leave_one_layer(&mut self) {
        if !self.view.marked.is_empty() {
            self.view.marked.clear();
            self.view.info(status_text!("selection cleared"));
        } else if !self.view.filter.is_empty() {
            self.view.clear_filter();
        } else if self.view.expanded_column().is_some() {
            self.view.collapse_columns();
        } else if self.view.viewing_closed_sprint() {
            self.show_sprint_view(SprintView::CurrentWork);
        } else {
            self.should_quit = true;
        }
    }

    /// Block item mutations while a closed sprint is being browsed.
    pub(super) fn guard_read_only(&mut self) -> bool {
        if self.view.read_only() {
            self.view.error(status_text!(
                "historical sprint is read-only · V → All items to edit"
            ));
            return true;
        }
        false
    }

    /// Archived cards are frozen: restore them before editing.
    fn guard_archived_selection(&mut self) -> bool {
        let Some(item) = self.view.selected_item() else {
            return false;
        };
        if item.archived_at.is_none() {
            return false;
        }
        self.view.error(restore_first(&item.key, &self.view.keymap));
        true
    }

    fn key_sprint_review(&mut self, code: KeyCode) {
        let quit = self.view.keymap.is_quit(code);
        if matches!(code, KeyCode::Char('a' | 'w')) && !quit && self.guard_on_main_machine() {
            return;
        }
        let Some(view) = &mut self.view.sprint_review else {
            return;
        };
        let sprint_id = view.review.sprint.id;
        if view.feedback_input.is_some() {
            match code {
                KeyCode::Esc => {
                    view.feedback_input = None;
                    self.discard_draft(&drafts::sprint_review_key(sprint_id));
                }
                KeyCode::Enter => {
                    let text = view
                        .feedback_input
                        .as_deref()
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    if text.is_empty() {
                        view.feedback_input = None;
                        self.discard_draft(&drafts::sprint_review_key(sprint_id));
                    } else if self.add_review_feedback(&text) {
                        if let Some(view) = &mut self.view.sprint_review {
                            view.feedback_input = None;
                        }
                        self.discard_draft(&drafts::sprint_review_key(sprint_id));
                    }
                }
                KeyCode::Backspace => {
                    if let Some(input) = view.feedback_input.as_mut() {
                        input.pop();
                    }
                }
                KeyCode::Char(character) => {
                    if let Some(input) = view.feedback_input.as_mut() {
                        input.push(character);
                    }
                }
                // Why the feedback was not saved may be longer than the window.
                KeyCode::PageUp => scroll_by(&view.scroll, -3),
                KeyCode::PageDown => scroll_by(&view.scroll, 3),
                _ => {}
            }
            return;
        }
        if view.existing.is_some() {
            let answer = if quit {
                Some(ExistingDocument::Undecided)
            } else {
                ExistingDocument::from_key(code)
            };
            if let Some(answer) = answer {
                view.existing = None;
                match answer {
                    ExistingDocument::Overwrite => self.write_sprint_review(true),
                    ExistingDocument::Keep => self.keep_sprint_review(),
                    ExistingDocument::Undecided => {}
                }
            }
            return;
        }
        let close = code == KeyCode::Esc || quit || code == KeyCode::Char('I');
        match code {
            _ if close => {
                self.finish_sprint_review(status_text!("sprint review closed"), None);
            }
            KeyCode::Up | KeyCode::Char('k') | KeyCode::PageUp => scroll_by(&view.scroll, -3),
            KeyCode::Down | KeyCode::Char('j') | KeyCode::PageDown => scroll_by(&view.scroll, 3),
            KeyCode::Home => view.scroll.set(0),
            KeyCode::Char('a') => view.feedback_input = Some(String::new()),
            KeyCode::Char('w') => self.write_sprint_review(false),
            KeyCode::Char('r') => self.refresh_sprint_review(None),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};

    use crate::domain::Status;
    use crate::store::Store;
    use crate::tui::app::App;
    use crate::tui::app::BoardColumn;
    use crate::tui::app::keymap::Keymap;
    use crate::tui::app::test_support::*;
    use crate::tui::app::view::{Modal, NoCards, SprintView};

    #[test]
    fn question_mark_toggles_the_help_overlay() {
        let mut app = test_app();

        app.handle_key(KeyCode::Char('?'), KeyModifiers::SHIFT);
        assert!(app.view.help_open);

        // While open, help owns the keys: `q` closes it instead of quitting.
        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert!(!app.view.help_open);
        assert!(!app.should_quit);

        app.handle_key(KeyCode::Char('?'), KeyModifiers::NONE);
        assert!(app.view.help_open);
        app.handle_key(KeyCode::Char('?'), KeyModifiers::NONE);
        assert!(!app.view.help_open);
        assert!(!app.should_quit);

        // Another key that is bound to it does the same, and `?` nothing any more.
        app.view.keymap = Keymap::from_config(&[("help".to_string(), "x".to_string())].into());
        for (key, open) in [('?', false), ('x', true), ('?', true), ('x', false)] {
            app.handle_key(KeyCode::Char(key), KeyModifiers::NONE);
            assert_eq!(app.view.help_open, open, "{key}");
        }
    }

    #[test]
    fn ctrl_c_quits_from_every_overlay() {
        let mut app = test_app();
        app.view.pending_done = Some("S-1".to_string());
        app.handle_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(app.should_quit, "a confirmation no longer swallows Ctrl-C");
        assert_eq!(
            app.view.pending_done.as_deref(),
            Some("S-1"),
            "quitting does not answer the confirmation"
        );
    }

    #[test]
    fn the_done_dialog_scrolls_without_answering() {
        let mut app = test_app();
        app.view.pending_done = Some("S-1".to_string());
        for (code, scroll) in [
            (KeyCode::PageDown, 10),
            (KeyCode::Char('j'), 11),
            (KeyCode::Up, 10),
            (KeyCode::PageUp, 0),
            (KeyCode::Char('k'), 0),
        ] {
            app.handle_key(code, KeyModifiers::NONE);
            assert_eq!(app.view.done_scroll.get(), scroll, "{code:?}");
        }
        assert_eq!(app.view.pending_done.as_deref(), Some("S-1"));
    }

    #[test]
    fn the_topmost_overlay_owns_the_keys() {
        let mut app = test_app();
        assert_eq!(app.view.active_modal(), None);
        app.view.pending_done = Some("S-1".to_string());
        app.view.help_open = true;
        assert_eq!(
            app.view.open_modals(),
            vec![Modal::Help, Modal::PendingDone]
        );

        // `n` would cancel the Done confirmation; the help overlay on top
        // swallows it instead, then Esc closes help and reveals the dialog.
        app.handle_key(KeyCode::Char('n'), KeyModifiers::NONE);
        assert_eq!(app.view.pending_done.as_deref(), Some("S-1"));
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(app.view.active_modal(), Some(Modal::PendingDone));
        app.handle_key(KeyCode::Char('n'), KeyModifiers::NONE);
        assert_eq!(app.view.active_modal(), None);
    }

    #[test]
    fn the_details_only_scroll_while_they_are_shown() {
        let scroll_keys = [
            (KeyCode::Char('J'), 3),
            (KeyCode::PageDown, 6),
            (KeyCode::Char('K'), 3),
            (KeyCode::PageUp, 0),
            (KeyCode::End, u16::MAX),
            (KeyCode::Home, 0),
            (KeyCode::PageDown, 3),
        ];
        let mut app = test_app();
        app.view = blocked_view();
        for shown in [false, true, false] {
            assert_eq!(app.view.show_details, shown);
            for (code, scroll) in scroll_keys {
                app.handle_key(code, KeyModifiers::NONE);
                let scroll = if shown { scroll } else { 0 };
                assert_eq!(app.view.details_scroll.get(), scroll, "{shown} {code:?}");
            }
            app.handle_key(KeyCode::Char('i'), KeyModifiers::NONE);
        }
    }

    #[test]
    fn the_key_for_the_details_can_be_changed() {
        let mut app = test_app();
        let keys = [("toggle_details".to_string(), "x".to_string())];
        app.view.keymap = Keymap::from_config(&keys.into());
        app.handle_key(KeyCode::Char('i'), KeyModifiers::NONE);
        assert!(!app.view.show_details);
        app.handle_key(KeyCode::Char('x'), KeyModifiers::NONE);
        assert!(app.view.show_details);
    }

    #[test]
    fn esc_clears_marks_before_quitting() {
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("marked"), None)
            .expect("item");
        app.view = blocked_view();
        app.view.items[0].key = "S-1".to_string();

        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert_eq!(app.view.marked.len(), 1);
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.marked.is_empty());
        assert!(!app.should_quit);
    }

    #[test]
    fn the_keys_return_to_the_item_that_was_selected_in_a_column() {
        let mut app = test_app();
        for number in 1..=9 {
            let item = sample_new_item(&format!("item {number}"));
            let item = app.store.create_item(app.board.id, &item, None);
            let key = item.expect("item").key;
            if number > 6 {
                app.store
                    .move_item(app.board.id, &key, Status::Ready)
                    .expect("move");
            }
        }
        app.reload();
        for (away, back) in [
            (KeyCode::Char('l'), KeyCode::Char('h')),
            (KeyCode::Right, KeyCode::Left),
        ] {
            app.select_item("S-4");
            app.handle_key(away, KeyModifiers::NONE);
            assert_eq!(app.view.selected_col, 1);
            app.select_item("S-8");
            app.handle_key(back, KeyModifiers::NONE);
            assert_eq!(selected_key(&app), Some("S-4"));
            // There is no column further left.
            app.handle_key(back, KeyModifiers::NONE);
            assert_eq!(selected_key(&app), Some("S-4"));
            app.handle_key(away, KeyModifiers::NONE);
            assert_eq!(selected_key(&app), Some("S-8"));
        }

        // Others move both items while the selection is in Ready.
        app.handle_key(KeyCode::Char('h'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('l'), KeyModifiers::NONE);
        for key in ["S-1", "S-4", "S-8"] {
            app.store
                .move_item(app.board.id, key, Status::Cancelled)
                .expect("move");
        }
        app.reload();
        assert_eq!(selected_key(&app), Some("S-9"));
        app.handle_key(KeyCode::Char('h'), KeyModifiers::NONE);
        assert_eq!(selected_key(&app), Some("S-5"));
    }

    /// Three items in the Backlog, the filter `target` typed and applied. It
    /// leaves only the last one, `S-3`.
    fn filtered_app() -> App {
        let mut app = test_app();
        for title in ["first", "second", "target"] {
            app.store
                .create_item(app.board.id, &sample_new_item(title), None)
                .expect("item");
        }
        load_all_items(&mut app);
        app.view.selected_col = 0;
        app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
        for character in "target".chars() {
            app.handle_key(KeyCode::Char(character), KeyModifiers::NONE);
        }
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(selected_key(&app), Some("S-3"));
        assert_eq!(app.view.selected_row, 0);
        app
    }

    fn selected_key(app: &App) -> Option<&str> {
        app.view.selected_item().map(|item| item.key.as_str())
    }

    #[test]
    fn clearing_the_filter_keeps_the_selected_item() {
        for key in [KeyCode::Esc, KeyCode::Char('c')] {
            let mut app = filtered_app();
            app.handle_key(key, KeyModifiers::NONE);
            assert!(app.view.filter.is_empty(), "{key:?}");
            assert!(!app.should_quit, "{key:?}");
            assert_eq!(app.view.items_in_column(0).len(), 3, "{key:?}");
            assert_eq!(selected_key(&app), Some("S-3"), "{key:?}");
        }
    }

    #[test]
    fn esc_clears_the_marks_then_the_filter_and_then_quits() {
        let mut app = filtered_app();
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert_eq!(app.view.marked.len(), 1);

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.marked.is_empty());
        assert_eq!(app.view.filter, "target");
        assert!(!app.should_quit);

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.filter.is_empty());
        assert!(!app.should_quit);

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.should_quit);
    }

    #[test]
    fn q_steps_back_the_same_layers_as_esc_before_it_quits() {
        let mut app = filtered_app();
        app.handle_key(KeyCode::Char('z'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert_eq!(app.view.marked.len(), 1);
        assert_eq!(
            app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Backlog))
        );

        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert!(app.view.marked.is_empty());
        assert_eq!(app.view.filter, "target");
        assert_eq!(
            app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Backlog))
        );
        assert!(!app.should_quit);

        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert!(app.view.filter.is_empty());
        assert_eq!(
            app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Backlog))
        );
        assert!(!app.should_quit);

        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert_eq!(app.view.expanded_column(), None);
        assert!(app.view.hidden_columns().is_empty());
        assert!(!app.should_quit);

        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert!(app.should_quit);
    }

    #[test]
    fn q_and_esc_go_back_to_current_work_from_a_closed_sprint() {
        for key in [KeyCode::Char('q'), KeyCode::Esc] {
            let mut app = test_app();
            let sprint = app
                .store
                .start_sprint(app.board.id, "s1", 7, Some("ship"))
                .expect("sprint");
            let item = app
                .store
                .create_item(app.board.id, &sample_new_item("in sprint"), Some(sprint.id))
                .expect("item");
            app.store.close_sprint(app.board.id).expect("close");
            app.reload();
            app.handle_key(KeyCode::Char('V'), KeyModifiers::NONE);
            app.handle_key(KeyCode::Down, KeyModifiers::NONE);
            app.handle_key(KeyCode::Down, KeyModifiers::NONE);
            app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
            assert_eq!(app.view.sprint_view, SprintView::Sprint(sprint.id));
            assert!(app.view.viewing_closed_sprint());

            app.handle_key(key, KeyModifiers::NONE);
            assert_eq!(app.view.sprint_view, SprintView::CurrentWork);
            assert!(!app.should_quit, "{key:?}");
            assert_eq!(app.view.status, "viewing: Current work");
            assert!(app.view.items.iter().any(|it| it.key == item.key));

            app.handle_key(key, KeyModifiers::NONE);
            assert!(app.should_quit, "{key:?}");
        }
    }

    #[test]
    fn q_is_a_letter_while_typing_a_filter() {
        let mut app = test_app();
        app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert!(app.view.filter_mode);
        assert_eq!(app.view.filter, "q");
        assert!(!app.should_quit);
        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert_eq!(app.view.filter, "qq");

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(!app.view.filter_mode);
        assert_eq!(app.view.filter, "qq");
        assert!(!app.should_quit);

        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert_eq!(app.view.filter, "");
        assert!(!app.should_quit);
        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert!(app.should_quit);
    }

    #[test]
    fn the_quit_key_can_be_changed_and_steps_back_like_esc() {
        let mut app = filtered_app();
        app.handle_key(KeyCode::Char('z'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        let keys = [("quit".to_string(), "x".to_string())];
        app.view.keymap = Keymap::from_config(&keys.into());

        // q is no longer the quit key.
        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert_eq!(app.view.marked.len(), 1);
        assert_eq!(app.view.filter, "target");
        assert!(!app.should_quit);

        for step in 0..4 {
            app.handle_key(KeyCode::Char('x'), KeyModifiers::NONE);
            match step {
                0 => {
                    assert!(app.view.marked.is_empty());
                    assert_eq!(app.view.filter, "target");
                    assert_eq!(
                        app.view.expanded_column(),
                        Some(BoardColumn::Status(Status::Backlog))
                    );
                    assert!(!app.should_quit);
                }
                1 => {
                    assert!(app.view.filter.is_empty());
                    assert_eq!(
                        app.view.expanded_column(),
                        Some(BoardColumn::Status(Status::Backlog))
                    );
                    assert!(!app.should_quit);
                }
                2 => {
                    assert_eq!(app.view.expanded_column(), None);
                    assert!(!app.should_quit);
                }
                _ => assert!(app.should_quit),
            }
        }
    }

    #[test]
    fn q_is_no_other_action_when_the_quit_key_is_something_else() {
        let keys = [
            ("quit".to_string(), "x".to_string()),
            ("new_item".to_string(), "q".to_string()),
        ];
        let keymap = Keymap::from_config(&keys.into());

        // On the board q is the action the user gave it.
        let mut app = test_app();
        app.view.keymap = keymap.clone();
        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert_eq!(app.view.active_modal(), Some(Modal::NewItem));
        assert!(!app.should_quit);
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(app.view.active_modal(), None);

        // A confirmation only listens to its own keys and to the configured quit key.
        app.view.pending_done = Some("S-1".to_string());
        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert_eq!(app.view.pending_done.as_deref(), Some("S-1"));
        assert!(!app.should_quit);
        app.handle_key(KeyCode::Char('x'), KeyModifiers::NONE);
        assert_eq!(app.view.pending_done, None);
        assert_eq!(app.view.status, "done cancelled");
        assert!(!app.should_quit);

        // An action bound to q works in an overlay where q used to close it.
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("one"), None)
            .expect("item");
        app.reload();
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.view.item_detail.is_some());
        let keys = [
            ("quit".to_string(), "x".to_string()),
            ("reload".to_string(), "q".to_string()),
        ];
        app.view.keymap = Keymap::from_config(&keys.into());
        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert!(
            app.view.item_detail.is_some(),
            "q reloads instead of closing"
        );
        assert!(!app.should_quit);
        app.handle_key(KeyCode::Char('x'), KeyModifiers::NONE);
        assert!(app.view.item_detail.is_none());
        assert!(!app.should_quit);
    }

    #[test]
    fn the_quit_key_is_a_letter_in_forms_and_esc_keeps_its_reminder() {
        let keys = [("quit".to_string(), "x".to_string())];
        let mut app = test_app();
        app.view.keymap = Keymap::from_config(&keys.into());
        app.handle_key(KeyCode::Char('n'), KeyModifiers::NONE);
        assert_eq!(app.view.active_modal(), Some(Modal::NewItem));
        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('x'), KeyModifiers::NONE);
        assert_eq!(app.view.new_item.as_ref().expect("form").title, "qx");
        assert_eq!(app.view.active_modal(), Some(Modal::NewItem));
        assert!(!app.view.asks_to_discard);

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(app.view.active_modal(), Some(Modal::NewItem));
        assert!(app.view.asks_to_discard);
        assert_eq!(app.view.new_item.as_ref().expect("form").title, "qx");
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(app.view.active_modal(), None);
        assert!(!app.should_quit);
    }

    #[test]
    fn q_answers_no_in_a_dialog_without_going_a_layer_further() {
        let mut app = test_app();
        app.view.pending_done = Some("S-1".to_string());
        app.view.help_open = true;
        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert!(!app.view.help_open);
        assert_eq!(app.view.pending_done.as_deref(), Some("S-1"));
        assert!(!app.should_quit);

        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert_eq!(app.view.pending_done, None);
        assert_eq!(app.view.status, "done cancelled");
        assert!(!app.should_quit);

        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert!(app.should_quit);
    }

    #[test]
    fn esc_while_typing_a_filter_only_ends_the_input() {
        let mut app = filtered_app();
        app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('s'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(!app.view.filter_mode);
        assert_eq!(app.view.filter, "s");
        assert!(!app.should_quit);
    }

    #[test]
    fn esc_clears_a_filter_that_matches_nothing() {
        let mut app = filtered_app();
        app.view.filter = "nomatch".to_string();
        assert_eq!(selected_key(&app), None);
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(!app.should_quit);
        assert_eq!(selected_key(&app), Some("S-1"));
    }

    fn press(app: &mut App, keys: &[KeyCode]) {
        for key in keys {
            app.handle_key(*key, KeyModifiers::NONE);
        }
    }

    fn type_text(app: &mut App, text: &str) {
        for character in text.chars() {
            press(app, &[KeyCode::Char(character)]);
        }
    }

    fn paste_text(app: &mut App, text: &str) {
        app.handle_paste(text);
    }

    type Enter = fn(&mut App, &str);

    /// The two ways to enter a filter, which have to come to the same.
    const WAYS: [(&str, Enter); 2] = [("typed", type_text), ("pasted", paste_text)];

    /// S-1 to S-3 in the Backlog, S-4 in Ready, S-5 and S-6 in Review.
    fn fruits() -> App {
        let mut app = test_app();
        let review = [Status::Ready, Status::InProgress, Status::Review];
        for (title, moves) in [
            ("apple", &review[..0]),
            ("apple pie", &review[..0]),
            ("melon", &review[..0]),
            ("plum", &review[..1]),
            ("plum jam", &review[..]),
            ("cherry", &review[..]),
        ] {
            let item = app
                .store
                .create_item(app.board.id, &sample_new_item(title), None)
                .expect("item");
            for status in moves {
                app.store
                    .move_item(app.board.id, &item.key, *status)
                    .expect("move");
            }
        }
        app.reload();
        app
    }

    #[test]
    fn a_filter_selects_an_item_that_it_finds() {
        for (selected, filter, found) in [
            // It still matches.
            ("S-2", "apple", Some("S-2")),
            ("S-6", "s-", Some("S-6")),
            // The first in its column, whatever is in the columns before.
            ("S-3", "apple", Some("S-1")),
            ("S-3", "pie", Some("S-2")),
            ("S-6", "plum", Some("S-5")),
            // The first of the first column that has any, on either side.
            ("S-3", "plum", Some("S-4")),
            ("S-3", "cherry", Some("S-6")),
            ("S-6", "apple", Some("S-1")),
            ("S-4", "s-6", Some("S-6")),
            ("S-4", "nomatch", None),
        ] {
            for (way, enter) in WAYS {
                let case = format!("{selected}, {filter} {way}");
                let mut app = fruits();
                app.select_item(selected);
                press(&mut app, &[KeyCode::Char('/')]);
                enter(&mut app, filter);
                assert_eq!(selected_key(&app), found, "{case}");

                // Enter ends the input, and the next one opens the details.
                press(&mut app, &[KeyCode::Enter, KeyCode::Enter]);
                let detail = app.view.item_detail.as_ref();
                let opened = detail.map(|detail| detail.item.key.as_str());
                assert_eq!(opened, found, "{case}");
                if found.is_none() {
                    assert_eq!(app.view.status, "no item selected", "{case}");
                    assert_eq!(app.view.no_cards(), Some(NoCards::Filtered), "{case}");
                    continue;
                }

                press(&mut app, &[KeyCode::Esc, KeyCode::Esc]);
                assert_eq!(app.view.filter, "", "{case}");
                assert_eq!(selected_key(&app), found, "{case}, cleared");
            }
        }
    }

    /// S-1 to S-13, of which some mention others. S-12 is archived.
    fn items_that_mention_others() -> App {
        let mut app = test_app();
        let review = [Status::Ready, Status::InProgress, Status::Review];
        for (number, mentions, moves) in [
            (1, "S-12, S-13", &review[..]),
            (2, "S-3, S-11", &review[..0]),
            (3, "", &review[..0]),
            (4, "S-7", &review[..1]),
            (5, "S-1, S-12, S-13, S-99", &review[..1]),
            (6, "", &review[..0]),
            (7, "", &review[..]),
            (8, "", &review[..0]),
            (9, "", &review[..0]),
            (10, "", &review[..0]),
            (11, "", &review[..0]),
            (12, "", &review[..0]),
            (13, "", &review[..0]),
        ] {
            let mut new = sample_new_item("work");
            new.description = Some(mentions.to_string());
            let item = app.store.create_item(app.board.id, &new, None);
            let key = item.expect("item").key;
            assert_eq!(key, format!("S-{number}"));
            for status in moves {
                app.store
                    .move_item(app.board.id, &key, *status)
                    .expect("move");
            }
        }
        app.store
            .archive_item(app.board.id, "S-12")
            .expect("archive");
        app.reload();
        app
    }

    fn keys_on_the_board(app: &App) -> Vec<&str> {
        let columns = 0..app.view.columns().len();
        let items = columns.flat_map(|column| app.view.items_in_column(column));
        items.map(|item| item.key.as_str()).collect()
    }

    #[test]
    fn a_filter_that_is_a_key_selects_its_item() {
        for (selected, filter, found) in [
            // The selected item mentions it, in the same column and from another one.
            ("S-2", "S-3", "S-3"),
            ("S-4", "S-7", "S-7"),
            // One further up mentions it.
            ("S-6", "S-3", "S-3"),
            // The key of the selected item has the text in it, and so have others.
            ("S-11", "S-1", "S-1"),
            ("S-13", "S-1", "S-1"),
            // Neither case nor blanks around it matter.
            ("S-2", "s-3", "S-3"),
            ("S-4", "  s-7 ", "S-7"),
            // Typing it goes past S-1.
            ("S-5", "S-13", "S-13"),
            ("S-2", "S-11", "S-11"),
            // Not in the view: what the other rules select.
            ("S-5", "S-12", "S-5"),
            ("S-1", "S-12", "S-1"),
            ("S-4", "S-12", "S-5"),
            ("S-2", "S-12", "S-5"),
            ("S-7", "S-12", "S-1"),
            ("S-2", "S-99", "S-5"),
            // More than a key.
            ("S-5", "S-1,", "S-5"),
            ("S-2", "S-1, S", "S-5"),
        ] {
            for (way, enter) in WAYS {
                let case = format!("{selected}, {filter:?} {way}");
                let mut app = items_that_mention_others();
                app.select_item(selected);
                press(&mut app, &[KeyCode::Char('/')]);
                enter(&mut app, filter);
                assert_eq!(selected_key(&app), Some(found), "{case}");

                press(&mut app, &[KeyCode::Enter, KeyCode::Enter]);
                let detail = app.view.item_detail.as_ref();
                let opened = detail.map(|detail| detail.item.key.as_str());
                assert_eq!(opened, Some(found), "{case}");

                press(&mut app, &[KeyCode::Esc, KeyCode::Esc]);
                assert_eq!(app.view.filter, "", "{case}");
                assert_eq!(selected_key(&app), Some(found), "{case}, cleared");
            }
        }
    }

    #[test]
    fn a_key_selects_an_item_only_in_the_view() {
        for (way, enter) in WAYS {
            let mut app = items_that_mention_others();
            app.view.toggle_archived();
            app.reload();
            app.select_item("S-5");
            press(&mut app, &[KeyCode::Char('/')]);
            enter(&mut app, "S-12");
            assert_eq!(selected_key(&app), Some("S-12"), "archived, {way}");

            let mut app = items_that_mention_others();
            let board = app.board.id;
            let sprint = app.store.start_sprint(board, "s1", 7, None);
            let sprint = sprint.expect("sprint");
            for key in ["S-1", "S-5"] {
                app.store
                    .set_item_sprint(board, key, Some(sprint.id))
                    .expect("plan");
            }
            app.view.sprint_view = SprintView::Sprint(sprint.id);
            app.reload();
            app.select_item("S-5");
            press(&mut app, &[KeyCode::Char('/')]);
            enter(&mut app, "S-13");
            assert_eq!(keys_on_the_board(&app), ["S-5", "S-1"], "{way}");
            assert_eq!(selected_key(&app), Some("S-5"), "sprint, {way}");
        }
    }

    #[test]
    fn a_filter_that_is_a_key_still_shows_all_that_match() {
        for (way, enter) in WAYS {
            let mut app = items_that_mention_others();
            press(&mut app, &[KeyCode::Char('/')]);
            enter(&mut app, "S-1");
            let shown = ["S-2", "S-10", "S-11", "S-13", "S-5", "S-1"];
            assert_eq!(keys_on_the_board(&app), shown, "{way}");
        }
    }

    #[test]
    fn a_key_on_the_way_to_the_filter_changes_nothing() {
        // The typing error is a key as well.
        let mut app = items_that_mention_others();
        app.select_item("S-5");
        press(&mut app, &[KeyCode::Char('/')]);
        type_text(&mut app, "S-13");
        assert_eq!(selected_key(&app), Some("S-13"));
        press(&mut app, &[KeyCode::Backspace]);
        assert_eq!(selected_key(&app), Some("S-1"));
        type_text(&mut app, "2");
        assert_eq!(selected_key(&app), Some("S-5"));

        // A blank after the key does not count as going on.
        press(&mut app, &[KeyCode::Backspace]);
        type_text(&mut app, " ");
        assert_eq!(selected_key(&app), Some("S-1"));

        // Unlike the filter, a click on that item chooses it.
        let place = (app.view.selected_col, app.view.selected_row);
        app.view.select(place.0, place.1);
        press(&mut app, &[KeyCode::Backspace]);
        type_text(&mut app, "2");
        assert_eq!(selected_key(&app), Some("S-1"));
    }

    #[test]
    fn deleting_a_key_from_the_filter_keeps_its_item() {
        for clear in [
            (KeyCode::Char('u'), KeyModifiers::CONTROL, 1),
            (KeyCode::Backspace, KeyModifiers::NONE, 3),
        ] {
            let (code, modifiers, times) = clear;
            let mut app = items_that_mention_others();
            app.select_item("S-2");
            press(&mut app, &[KeyCode::Char('/')]);
            type_text(&mut app, "S-3");
            for _ in 0..times {
                app.handle_key(code, modifiers);
                assert_eq!(selected_key(&app), Some("S-3"), "{code:?}");
            }
            assert_eq!(app.view.filter, "", "{code:?}");

            // What is typed next goes on from it, as after `/`.
            type_text(&mut app, "S-");
            assert_eq!(selected_key(&app), Some("S-3"), "{code:?}");
        }
    }

    #[test]
    fn a_filter_without_text_leaves_the_selection_alone() {
        for end in [KeyCode::Esc, KeyCode::Enter] {
            let mut app = fruits();
            app.select_item("S-3");
            press(&mut app, &[KeyCode::Char('/'), end]);
            assert_eq!(selected_key(&app), Some("S-3"), "{end:?}");

            // The next filter begins without the text of the one before.
            press(&mut app, &[KeyCode::Char('/')]);
            type_text(&mut app, "pie");
            press(&mut app, &[KeyCode::Enter, KeyCode::Char('/'), end]);
            assert_eq!(app.view.filter, "", "{end:?}");
            assert_eq!(selected_key(&app), Some("S-2"), "{end:?}");
        }
    }

    #[test]
    fn deleting_the_filter_keeps_what_it_found() {
        let mut app = fruits();
        app.select_item("S-3");
        press(&mut app, &[KeyCode::Char('/')]);
        type_text(&mut app, "jam");
        press(&mut app, &[KeyCode::Backspace; 3]);
        assert_eq!(app.view.filter, "");
        assert_eq!(selected_key(&app), Some("S-5"));

        type_text(&mut app, "jam");
        app.handle_key(KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert_eq!(app.view.filter, "");
        assert_eq!(selected_key(&app), Some("S-5"));
    }

    #[test]
    fn a_filter_that_finds_nothing_does_not_lose_the_selected_item() {
        for (way, enter) in WAYS {
            // Typing it finds S-5 in another column on the way.
            for filter in ["jamx", "applex", "nomatch"] {
                let case = format!("{filter} {way}");
                let mut app = fruits();
                app.select_item("S-3");
                press(&mut app, &[KeyCode::Char('/')]);
                enter(&mut app, filter);
                assert_eq!(selected_key(&app), None, "{case}");
                press(&mut app, &[KeyCode::Esc, KeyCode::Esc]);
                assert_eq!(app.view.filter, "", "{case}");
                assert_eq!(selected_key(&app), Some("S-3"), "{case}");
            }

            // Correcting a typing error comes to what the right text finds.
            let mut app = fruits();
            app.select_item("S-3");
            press(&mut app, &[KeyCode::Char('/')]);
            enter(&mut app, "melonx");
            assert_eq!(selected_key(&app), None, "{way}");
            press(&mut app, &[KeyCode::Backspace]);
            assert_eq!(selected_key(&app), Some("S-3"), "{way}");
        }
    }

    #[test]
    fn a_column_remembers_what_the_human_selected_and_not_the_filter() {
        for (way, enter) in WAYS {
            let mut app = fruits();
            app.select_item("S-3");
            press(&mut app, &[KeyCode::Char('/')]);
            // On the way it finds S-1, which is in this column.
            enter(&mut app, "p");
            enter(&mut app, "lum j");
            press(&mut app, &[KeyCode::Enter, KeyCode::Esc]);
            assert_eq!(selected_key(&app), Some("S-5"), "{way}");
            press(&mut app, &[KeyCode::Left; 4]);
            assert_eq!(selected_key(&app), Some("S-3"), "{way}");

            // Going through the columns while nothing matches does not forget it.
            press(&mut app, &[KeyCode::Char('/')]);
            enter(&mut app, "nomatch");
            press(&mut app, &[KeyCode::Enter, KeyCode::Right, KeyCode::Left]);
            press(&mut app, &[KeyCode::Esc]);
            assert_eq!(selected_key(&app), Some("S-3"), "{way}");
        }
    }

    #[test]
    fn a_click_while_typing_a_filter_is_a_choice_of_the_human() {
        let mut app = fruits();
        app.select_item("S-3");
        press(&mut app, &[KeyCode::Char('/')]);
        type_text(&mut app, "s");
        // As a click does.
        app.view.select(4, 1);
        assert_eq!(selected_key(&app), Some("S-6"));
        type_text(&mut app, "-x");
        assert_eq!(selected_key(&app), None);
        press(&mut app, &[KeyCode::Esc, KeyCode::Esc]);
        assert_eq!(selected_key(&app), Some("S-6"));
    }

    /// A board with one item in each of these columns, in the order in which they
    /// come. They are `S-1`, `S-2` and so on.
    fn app_with_items(statuses: &[Status]) -> App {
        let mut app = test_app();
        for status in statuses {
            let item = sample_new_item("work");
            let item = app
                .store
                .create_item(app.board.id, &item, None)
                .expect("item");
            let path: &[Status] = match status {
                Status::Backlog => &[],
                Status::Ready => &[Status::Ready],
                Status::InProgress => &[Status::Ready, Status::InProgress],
                Status::Blocked => &[Status::Ready, Status::InProgress, Status::Blocked],
                Status::Review => &[Status::Ready, Status::InProgress, Status::Review],
                Status::Done => &[
                    Status::Ready,
                    Status::InProgress,
                    Status::Review,
                    Status::Done,
                ],
                Status::Cancelled => &[Status::Cancelled],
            };
            for step in path {
                app.store
                    .move_item(app.board.id, &item.key, *step)
                    .expect("move");
            }
        }
        app.reload();
        app
    }

    #[test]
    fn an_item_that_another_process_moves_keeps_selected_and_expands_its_column() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("scrum.db");
        let mut app = test_app();
        app.store = Store::open(&path).expect("store");
        app.board = app
            .store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        let board = app.board.id;
        let item = app
            .store
            .create_item(board, &sample_new_item("moved elsewhere"), None)
            .expect("item");
        for status in [Status::Ready, Status::InProgress] {
            app.store.move_item(board, &item.key, status).expect("move");
        }
        app.reload();
        app.select_item(&item.key);
        press(&mut app, &[KeyCode::Char('z')]);
        assert_eq!(app.view.selected_col, 2);
        assert_eq!(
            app.view.expanded_column(),
            Some(BoardColumn::Status(Status::InProgress))
        );
        assert!(
            app.view
                .hidden_columns()
                .iter()
                .any(|(index, _)| *index == 4)
        );

        // Another process moves the selected item to Review. No worker of this window
        // has told the board where to look.
        let mut other = Store::open(&path).expect("another store");
        other
            .move_item(board, &item.key, Status::Review)
            .expect("move");
        assert_eq!(app.pending_select, None);
        app.reload();
        assert_eq!(selected_key(&app), Some(item.key.as_str()));
        assert_eq!(app.view.selected_col, 4);
        assert_eq!(
            app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Review))
        );
        assert!(
            app.view
                .visible_columns()
                .iter()
                .any(|(index, _)| *index == 4)
        );
    }

    #[test]
    fn z_expands_the_current_column_and_can_be_changed() {
        let mut app = app_with_items(&[Status::Backlog, Status::Ready]);
        app.select_item("S-2");
        app.handle_key(KeyCode::Char('z'), KeyModifiers::NONE);
        assert_eq!(
            app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Ready))
        );
        assert!(app.view.is_expanded(1));
        app.handle_key(KeyCode::Char('z'), KeyModifiers::NONE);
        assert_eq!(app.view.expanded_column(), None);

        let keys = [("toggle_expand".to_string(), "x".to_string())];
        app.view.keymap = Keymap::from_config(&keys.into());
        app.handle_key(KeyCode::Char('z'), KeyModifiers::NONE);
        assert_eq!(app.view.expanded_column(), None);
        app.handle_key(KeyCode::Char('x'), KeyModifiers::NONE);
        assert_eq!(
            app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Ready))
        );
    }

    #[test]
    fn the_arrow_keys_move_and_expand_while_a_column_is_expanded() {
        let mut app = app_with_items(&[
            Status::Backlog,
            Status::Ready,
            Status::InProgress,
            Status::Blocked,
            Status::Review,
            Status::Done,
        ]);
        app.select_item("S-2");
        app.handle_key(KeyCode::Char('z'), KeyModifiers::NONE);
        assert_eq!(
            app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Ready))
        );

        for (key, column) in [
            (KeyCode::Right, 2),
            (KeyCode::Char('l'), 3),
            (KeyCode::Right, 4),
            (KeyCode::Right, 5),
            // There is no column further right.
            (KeyCode::Right, 5),
            (KeyCode::Left, 4),
            (KeyCode::Char('h'), 3),
            (KeyCode::Left, 2),
            (KeyCode::Left, 1),
            (KeyCode::Left, 0),
            // And none further left.
            (KeyCode::Char('h'), 0),
        ] {
            app.handle_key(key, KeyModifiers::NONE);
            assert_eq!(app.view.selected_col, column, "{key:?}");
            assert_eq!(
                app.view.expanded_column(),
                Some(BoardColumn::Status(Status::BOARD[column])),
                "{key:?}"
            );
            assert!(
                app.view
                    .visible_columns()
                    .iter()
                    .any(|(index, _)| *index == column)
            );
        }

        // A hidden column next to the selected one becomes visible and expanded.
        app.view.collapse_columns();
        app.select_item("S-2");
        app.handle_key(KeyCode::Char('z'), KeyModifiers::NONE);
        app.view.select_column(2);
        assert_eq!(
            app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Ready))
        );
        app.handle_key(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(app.view.selected_col, 3);
        assert_eq!(
            app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Blocked))
        );
        assert!(
            app.view
                .visible_columns()
                .iter()
                .any(|(index, _)| *index == 3)
        );
    }

    #[test]
    fn esc_clears_the_marks_and_the_filter_before_the_expanded_column() {
        let mut app = filtered_app();
        app.handle_key(KeyCode::Char('z'), KeyModifiers::NONE);
        assert_eq!(
            app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Backlog))
        );
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert_eq!(app.view.marked.len(), 1);

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.marked.is_empty());
        assert_eq!(app.view.filter, "target");
        assert_eq!(
            app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Backlog))
        );
        assert!(!app.should_quit);

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.filter.is_empty());
        assert_eq!(
            app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Backlog))
        );
        assert!(!app.view.hidden_columns().is_empty());
        assert!(!app.should_quit);

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(app.view.expanded_column(), None);
        assert!(app.view.hidden_columns().is_empty());
        assert!(!app.should_quit);

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.should_quit);
    }

    #[test]
    fn y_expands_the_column_of_the_item_that_needs_you() {
        let mut app = app_with_items(&[
            Status::Backlog,
            Status::Ready,
            Status::InProgress,
            Status::Done,
        ]);
        app.select_item("S-1");
        app.handle_key(KeyCode::Char('z'), KeyModifiers::NONE);
        assert_eq!(
            app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Backlog))
        );
        app.view.your_turns.insert("S-4".to_string());
        assert!(
            app.view
                .hidden_columns()
                .iter()
                .any(|(index, _)| *index == 5)
        );

        app.handle_key(KeyCode::Char('y'), KeyModifiers::NONE);
        assert_eq!(selected_key(&app), Some("S-4"));
        assert_eq!(app.view.selected_col, 5);
        assert_eq!(
            app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Done))
        );
        assert!(
            app.view
                .visible_columns()
                .iter()
                .any(|(index, _)| *index == 5)
        );
    }

    #[test]
    fn a_filter_typed_on_the_board_expands_the_column_it_finds() {
        let mut app = app_with_items(&[
            Status::Backlog,
            Status::Ready,
            Status::InProgress,
            Status::Done,
        ]);
        app.select_item("S-1");
        app.handle_key(KeyCode::Char('z'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
        type_text(&mut app, "s-4");
        assert_eq!(selected_key(&app), Some("S-4"));
        assert_eq!(
            app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Done))
        );
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(selected_key(&app), Some("S-4"));
        assert_eq!(
            app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Done))
        );
    }

    #[test]
    fn an_item_that_comes_into_a_hidden_column_expands_it() {
        let mut app = app_with_items(&[Status::Backlog, Status::Ready]);
        app.select_item("S-1");
        app.handle_key(KeyCode::Char('z'), KeyModifiers::NONE);
        assert_eq!(
            app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Backlog))
        );

        // Its work is done, and the board selects it where it is now.
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            app.store
                .move_item(app.board.id, "S-1", status)
                .expect("move");
        }
        app.pending_select = Some("S-1".to_string());
        app.reload();
        assert_eq!(selected_key(&app), Some("S-1"));
        assert_eq!(app.view.selected_col, 5);
        assert_eq!(
            app.view.expanded_column(),
            Some(BoardColumn::Status(Status::Done))
        );
        assert!(
            app.view
                .visible_columns()
                .iter()
                .any(|(index, _)| *index == 5)
        );
    }
}
