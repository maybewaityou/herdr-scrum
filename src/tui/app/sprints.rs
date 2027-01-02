//! Sprint forms, closing a sprint, sprint history and sprint planning.

use jiff::ZonedDateTime;

use super::drafts::{self, FormDraft};
use super::forms::{
    CloseSprintPreview, PendingUnplan, SprintEditField, SprintEditForm, SprintField, SprintForm,
    SprintMode,
};
use super::view::{SprintHistory, SprintView};
use super::{App, FormField, Modal, clean_option};
use crate::domain::{ChangeAction, GoalProgress, Sprint, Status};
use crate::herdr::Herdr;
use crate::service::flow::{EndedSprint, close_sprint};
use crate::service::{
    ScopeChange, ScopeSkip, apply_scope_change, refresh_workspace_summary, release_items,
    scope_change, scope_change_to_backlog,
};
use crate::store::SprintEdit;
use crate::tui::ui::{self, StatusText, status_text};

impl App {
    pub(super) fn open_sprint_form(&mut self) {
        let days = self.config.sprint_days();
        // Scheduling is always allowed; starting is guarded by the store.
        let mode = if let Ok(Some(active)) = self.store.current_sprint(self.board.id) {
            self.view.info(status_text!(
                "{} is active; this form will plan the next sprint",
                active.name
            ));
            SprintMode::PlanOnly
        } else {
            self.view
                .info(status_text!("start sprint: set days, goal and mode"));
            SprintMode::StartNow
        };
        let mut form = SprintForm::new(days, mode);
        if let Some(FormDraft::Sprint {
            days,
            goal,
            mode,
            field,
        }) = self.saved_draft(drafts::sprint_key())
        {
            form.days = days;
            form.goal = goal;
            form.mode = mode;
            form.field = field;
        }
        self.view.sprint_form = Some(form);
        self.view.clear_form_problem(Modal::SprintForm);
    }

    pub(super) fn submit_sprint_form(&mut self) {
        self.view.clear_form_problem(Modal::SprintForm);
        let Some(form) = self.view.sprint_form.clone() else {
            return;
        };
        let days = match form.days.trim().parse::<u32>() {
            Ok(days) if crate::domain::is_valid_sprint_length(days) => days,
            _ => {
                self.form_failed(
                    Modal::SprintForm,
                    status_text!(
                        "start sprint: days must be 1..={}",
                        crate::domain::MAX_SPRINT_DAYS
                    ),
                    Some(FormField::Sprint(SprintField::Days)),
                );
                return;
            }
        };

        let name = format!("sprint-{}", ZonedDateTime::now().strftime("%Y-%m-%d"));
        let goal = clean_option(&form.goal);
        let result = match form.mode {
            SprintMode::StartNow => self
                .store
                .start_sprint(self.board.id, &name, days, goal.as_deref())
                .map(|sprint| (sprint, true)),
            SprintMode::PlanOnly => self
                .store
                .schedule_sprint(self.board.id, &name, days, goal.as_deref())
                .map(|sprint| (sprint, false)),
        };

        match result {
            Ok((sprint, started)) => {
                self.view.sprint_form = None;
                self.discard_draft(drafts::sprint_key());
                if started {
                    // A new sprint means new work: leave any history view
                    // behind.
                    self.view.show_sprint_view(SprintView::CurrentWork);
                    self.view
                        .info(status_text!("started {} ({} days)", sprint.name, days));
                } else {
                    self.view
                        .info(status_text!("planned {} ({} days)", sprint.name, days));
                }
                self.reload_requested = true;
            }
            Err(error) => {
                self.form_failed(Modal::SprintForm, status_text!("sprint: {}", error), None)
            }
        }
    }

    pub(super) fn open_sprint_edit_form(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some(sprint) = self.view.viewed_sprint() else {
            self.view
                .error(status_text!("no active sprint · V selects a planned one"));
            return;
        };
        if sprint.state.is_finished() {
            self.view.error(status_text!(
                "{} is {} and read-only",
                sprint.name,
                ui::tr(sprint.state.as_str())
            ));
            return;
        }

        let mut form = SprintEditForm::new(sprint);
        if let Some(FormDraft::SprintEdit {
            sprint_id,
            name,
            days,
            goal,
            field,
        }) = self.saved_draft(&drafts::sprint_edit_key(sprint.id))
            && sprint_id == sprint.id
        {
            form.name = name;
            form.days = days;
            form.goal = goal;
            form.field = field;
        }
        self.view.sprint_edit_form = Some(form);
        self.view.clear_form_problem(Modal::SprintEditForm);
    }

    pub(super) fn submit_sprint_edit_form(&mut self) {
        self.view.clear_form_problem(Modal::SprintEditForm);
        let Some(form) = self.view.sprint_edit_form.clone() else {
            return;
        };
        let days = match form.days.trim().parse::<u32>() {
            Ok(days) if crate::domain::is_valid_sprint_length(days) => days,
            _ => {
                self.form_failed(
                    Modal::SprintEditForm,
                    status_text!(
                        "edit sprint: days must be 1..={}",
                        crate::domain::MAX_SPRINT_DAYS
                    ),
                    Some(FormField::SprintEdit(SprintEditField::Days)),
                );
                return;
            }
        };
        let name = form.name.trim();
        if name.is_empty() {
            self.form_failed(
                Modal::SprintEditForm,
                status_text!("edit sprint: name must not be empty"),
                Some(FormField::SprintEdit(SprintEditField::Name)),
            );
            return;
        }

        let goal = clean_option(&form.goal);
        let edit = SprintEdit {
            name: Some(name.to_string()),
            days: Some(days),
            goal: Some(goal),
        };
        match self
            .store
            .update_sprint(self.board.id, form.sprint_id, &edit)
        {
            Ok(sprint) => {
                self.view.sprint_edit_form = None;
                self.discard_draft(&drafts::sprint_edit_key(form.sprint_id));
                self.view
                    .info(status_text!("updated {} ({} days)", sprint.name, days));
                self.reload_requested = true;
            }
            Err(error) => self.form_failed(
                Modal::SprintEditForm,
                status_text!("edit sprint: {}", error),
                None,
            ),
        }
    }

    pub(super) fn request_close_sprint(&mut self) {
        let Some(sprint) = self.store.current_sprint(self.board.id).ok().flatten() else {
            self.view.error(status_text!("no active sprint"));
            return;
        };

        // Query the active sprint directly: the board may be showing a
        // historical sprint, whose item list must not affect this preview.
        let items = self
            .store
            .list_items_for_sprint(self.board.id, sprint.id, true);
        let elsewhere = self.store.open_dispatches(self.board.id);
        let (items, elsewhere) = match items.and_then(|items| Ok((items, elsewhere?))) {
            Ok(both) => both,
            Err(error) => {
                self.view.error(status_text!("close sprint: {}", error));
                return;
            }
        };

        let mut done_points = 0u32;
        let mut done_count = 0u32;
        let mut carryover_count = 0u32;
        let mut elsewhere_count = 0u32;
        let mut archived_count = 0u32;
        let mut archived_points = 0u32;
        for item in &items {
            match item.status {
                Status::Done => {
                    done_count += 1;
                    done_points += item.points.unwrap_or(0);
                }
                Status::Cancelled => {}
                // Archived work leaves the sprint as-is; it is not reopened
                // as backlog, but it is reported so the preview matches close.
                _ if item.archived_at.is_some() => {
                    archived_count += 1;
                    archived_points += item.points.unwrap_or(0);
                }
                _ => {
                    carryover_count += 1;
                    elsewhere_count += u32::from(elsewhere.contains_key(&item.id));
                }
            }
        }

        let goal_progress = GoalProgress::of(&items);
        let goal_met = if sprint.goal.is_some() {
            goal_progress.suggested_outcome()
        } else {
            None
        };
        self.view.pending_close_sprint = Some(CloseSprintPreview {
            name: sprint.name,
            done_points,
            done_count,
            carryover_count,
            elsewhere_count,
            archived_count,
            archived_points,
            goal: sprint.goal,
            goal_progress,
            goal_met,
        });
    }

    pub(super) fn confirm_close_sprint(&mut self) {
        let goal_met = self
            .view
            .pending_close_sprint
            .as_ref()
            .and_then(|preview| preview.goal_met);
        match close_sprint(&mut self.store, &self.board, goal_met, None) {
            Ok(EndedSprint { summary, saved }) => {
                let herdr = Herdr::new();
                let left_open = release_items(
                    &herdr,
                    &self.store,
                    &self.board,
                    &summary.carryover,
                    &self.config,
                );
                refresh_workspace_summary(&herdr, &self.store, &self.board, self.workspace_mode());

                self.view.pending_close_sprint = None;
                let mut message = status_text!(
                    "closed {}: {} done ({} pts), {} to backlog, {} archived",
                    summary.sprint.name,
                    summary.done_count,
                    summary.done_points,
                    summary.carryover_count,
                    summary.archived_count
                );
                message.push_left_open(&left_open);
                for (key, note) in &saved {
                    message.push(status_text!(
                        "{}: {}",
                        key,
                        StatusText::in_board(&self.view, note)
                    ));
                }
                match crate::service::increment::tag_increment(
                    &self.config,
                    &self.board,
                    &summary.sprint,
                ) {
                    Ok(Some(tag)) => message.push(status_text!("tagged {}", tag)),
                    Ok(None) => {}
                    Err(error) => message.push(status_text!("tag: {}", format_args!("{error:#}"))),
                }
                self.view.info(message);
                self.reload_requested = true;
                self.ask_about_events(&summary.sprint);
            }
            Err(error) => {
                self.view.pending_close_sprint = None;
                self.view.error(status_text!("close sprint: {}", error));
            }
        }
    }

    pub(super) fn plan_selected_item(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some((key, sprint_id, status)) = self
            .view
            .selected_item()
            .map(|item| (item.key.clone(), item.sprint_id, item.status))
        else {
            self.view.error(status_text!("no item selected"));
            return;
        };

        if matches!(status, Status::Done | Status::Cancelled) {
            self.view.error(status_text!(
                "{} is {}; cannot plan it",
                key,
                ui::status_label(status)
            ));
            return;
        }
        let Some(sprint) = self.store.current_sprint(self.board.id).ok().flatten() else {
            self.view.error(status_text!("no active sprint"));
            return;
        };

        let target = if sprint_id == Some(sprint.id) {
            None
        } else {
            Some(sprint.id)
        };
        if self.is_joined() {
            self.plan_elsewhere(&key, &sprint, target.is_some());
            return;
        }
        match self.store.set_item_sprint(self.board.id, &key, target) {
            Ok(item) => {
                self.view.info(if target.is_some() {
                    status_text!("{} planned into {}", item.key, sprint.name)
                } else {
                    status_text!("{} returned to backlog", item.key)
                });
                self.pending_select = Some(item.key);
                self.reload_requested = true;
            }
            Err(error) => self.view.error(status_text!("plan: {}", error)),
        }
    }

    /// Have the Main Machine of this Joined Board move an item into the active sprint or out of it.
    fn plan_elsewhere(&mut self, key: &str, sprint: &Sprint, to_sprint: bool) {
        let sprint = sprint.name.clone();
        self.change_elsewhere(key, |seen| {
            let seen = seen.status;
            match to_sprint {
                true => ChangeAction::AddToSprint { sprint, seen },
                false => ChangeAction::RemoveFromSprint { sprint, seen },
            }
        });
    }

    /// Move the marked items into the active sprint, or back to the backlog if all of
    /// them are in it.
    pub(super) fn plan_marked_items(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some(sprint) = self.store.current_sprint(self.board.id).ok().flatten() else {
            self.view.error(status_text!("no active sprint"));
            return;
        };
        let mut keys: Vec<String> = self.view.marked.iter().cloned().collect();
        keys.sort_by_key(|key| (key.len(), key.clone()));
        let change = match scope_change(&self.store, &self.board, &sprint, &keys) {
            Ok(change) => change,
            Err(error) => {
                self.view.error(status_text!("plan: {}", error));
                return;
            }
        };
        if change.items.is_empty() {
            self.view.error(status_text!(
                "none of the marked items can be planned: {}",
                skip_reasons(&change)
            ));
        } else if change.in_flight_leaving().is_empty() {
            self.apply_scope_change(&sprint, &change);
        } else {
            self.view.pending_unplan = Some(PendingUnplan { sprint, change });
        }
    }

    /// Carry out a return to the backlog that the human confirmed: compute again
    /// from the board as it is now, so what was archived, finished or moved out of
    /// the sprint meanwhile is skipped, and the direction stays to the backlog.
    pub(super) fn confirm_scope_change(&mut self, sprint: &Sprint, change: &ScopeChange) {
        let mut keys: Vec<String> = change
            .items
            .iter()
            .map(|item| item.key.clone())
            .chain(change.skipped.iter().map(|(key, _)| key.clone()))
            .collect();
        keys.sort_by_key(|key| (key.len(), key.clone()));
        let change = match scope_change_to_backlog(&self.store, &self.board, sprint, &keys) {
            Ok(change) => change,
            Err(error) => {
                self.view.error(status_text!("plan: {}", error));
                return;
            }
        };
        self.apply_scope_change(sprint, &change);
    }

    pub(super) fn apply_scope_change(&mut self, sprint: &Sprint, change: &ScopeChange) {
        if self.is_joined() {
            // The key has refused more than one.
            if let Some(item) = change.items.first() {
                self.plan_elsewhere(&item.key, sprint, change.to_sprint);
            }
            return;
        }
        if let Err(error) = apply_scope_change(&mut self.store, &self.board, sprint, change) {
            self.view
                .error(status_text!("plan: {}", format_args!("{error:#}")));
            return;
        }
        self.view.marked.clear();
        let mut message = if change.to_sprint {
            status_text!(
                "{} item(s) planned into {}",
                change.items.len(),
                sprint.name
            )
        } else {
            status_text!("{} item(s) returned to the backlog", change.items.len())
        };
        if !change.skipped.is_empty() {
            message.push(status_text!(
                "{} skipped: {}",
                change.skipped.len(),
                skip_reasons(change)
            ));
        }
        self.view.info(message);
        self.reload_requested = true;
    }

    pub(super) fn open_sprint_history(&mut self) {
        match self.store.list_sprints(self.board.id) {
            Ok(sprints) => {
                self.view.sprints = sprints;
                self.view.sprint_history = Some(SprintHistory {
                    selected: self.view.sprint_view,
                });
            }
            Err(error) => self.view.error(status_text!("sprint history: {}", error)),
        }
    }

    /// Go `step` entries down in the list, around its ends.
    pub(super) fn select_sprint_view(&mut self, step: isize) {
        let views = self.view.sprint_views();
        if let Some(history) = &mut self.view.sprint_history {
            let current = views.iter().position(|view| *view == history.selected);
            let next = (current.unwrap_or(0) + views.len()).saturating_add_signed(step);
            history.selected = views[next % views.len()];
        }
    }

    pub(super) fn apply_sprint_history_selection(&mut self) {
        let Some(history) = self.view.sprint_history.take() else {
            return;
        };
        self.show_sprint_view(history.selected);
    }

    /// Show the slice of items that `sprint_view` names, and say which one it is.
    pub(super) fn show_sprint_view(&mut self, sprint_view: SprintView) {
        self.view.show_sprint_view(sprint_view);
        let loaded = self.load_items();
        // The items are not the whole board: what the cards show besides them has to be read
        // again as well.
        self.reload_requested = true;
        self.keep_marks_in_view();
        match loaded {
            Ok(()) => {
                let label = ui::sprint_view_label(&self.view);
                self.view.info(status_text!("viewing: {}", label));
            }
            Err(error) => self.view.error(status_text!("view: {}", error)),
        }
    }
}

/// Why items were left out, each reason with their keys.
fn skip_reasons(change: &ScopeChange) -> StatusText {
    let mut reasons: Vec<(ScopeSkip, Vec<&str>)> = Vec::new();
    for (key, why) in &change.skipped {
        match reasons.iter_mut().find(|(reason, _)| reason == why) {
            Some((_, keys)) => keys.push(key),
            None => reasons.push((*why, vec![key])),
        }
    }
    let reasons = reasons.into_iter().map(|(why, keys)| {
        let keys = keys.join(", ");
        match why {
            ScopeSkip::AlreadyInSprint => status_text!("already in the sprint ({})", keys),
            ScopeSkip::Finished(status) => status_text!("{} ({})", ui::status_label(status), keys),
            ScopeSkip::Archived => status_text!("archived ({})", keys),
            ScopeSkip::NotInSprint => status_text!("not in the sprint ({})", keys),
        }
    });
    StatusText::joined(&reasons.collect::<Vec<_>>(), "; ")
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};

    use crate::domain::{GoalOutcome, SprintProgress, Status};
    use crate::tui::app::App;
    use crate::tui::app::forms::{
        SprintEditField, SprintEditForm, SprintField, SprintForm, SprintMode,
    };
    use crate::tui::app::item_moves::UndoMove;
    use crate::tui::app::test_support::*;
    use crate::tui::app::view::SprintView;
    use crate::tui::ui;

    #[test]
    fn sprint_form_starts_a_sprint() {
        let mut app = test_app();
        assert!(app.store.current_sprint(app.board.id).unwrap().is_none());

        app.view.sprint_form = Some(SprintForm {
            goal: "ship it".to_string(),
            field: SprintField::Start,
            ..SprintForm::new(7, SprintMode::StartNow)
        });
        app.view.sprint_view = SprintView::All;
        app.submit_sprint_form();

        let sprint = app.store.current_sprint(app.board.id).unwrap().unwrap();
        assert_eq!(sprint.goal.as_deref(), Some("ship it"));
        assert_eq!(sprint.total_days(), Some(7));
        assert!(app.view.sprint_form.is_none());
        assert_eq!(app.view.sprint_view, SprintView::CurrentWork);
    }

    #[test]
    fn sprint_form_rejects_out_of_range_days() {
        let mut app = test_app();
        app.view.sprint_form = Some(SprintForm {
            field: SprintField::Start,
            ..SprintForm::new(0, SprintMode::StartNow)
        });
        app.submit_sprint_form();

        assert!(app.store.current_sprint(app.board.id).unwrap().is_none());
        assert!(app.view.sprint_form.is_some());
    }

    #[test]
    fn sprint_form_can_plan_without_starting() {
        let mut app = test_app();
        app.view.sprint_form = Some(SprintForm {
            goal: "later".to_string(),
            field: SprintField::Start,
            ..SprintForm::new(7, SprintMode::PlanOnly)
        });
        app.submit_sprint_form();

        assert!(app.store.current_sprint(app.board.id).unwrap().is_none());
        let planned = app
            .store
            .next_planned_sprint(app.board.id)
            .unwrap()
            .expect("planned sprint");
        assert_eq!(planned.total_days(), Some(7));
        assert_eq!(planned.goal.as_deref(), Some("later"));
    }

    #[test]
    fn sprint_edit_form_updates_fields() {
        let mut app = test_app();
        let sprint = app
            .store
            .start_sprint(app.board.id, "base", 10, Some("old"))
            .unwrap();
        app.view.sprints = app.store.list_sprints(app.board.id).unwrap();
        app.view.sprint_view = SprintView::Sprint(sprint.id);

        app.open_sprint_edit_form();
        assert!(app.view.sprint_edit_form.is_some());

        app.view.sprint_edit_form = Some(SprintEditForm {
            name: "renamed".to_string(),
            days: "4".to_string(),
            goal: "new".to_string(),
            field: SprintEditField::Save,
            ..SprintEditForm::new(&sprint)
        });
        app.submit_sprint_edit_form();

        let updated = app.store.sprint_by_id(sprint.id).unwrap().unwrap();
        assert_eq!(updated.name, "renamed");
        assert_eq!(updated.goal.as_deref(), Some("new"));
        assert_eq!(updated.total_days(), Some(4));
        assert!(app.view.sprint_edit_form.is_none());
    }

    #[test]
    fn sprint_keys_act_on_the_active_sprint_in_the_current_work() {
        let mut app = test_app();
        let press = |app: &mut App, key| {
            app.handle_key(KeyCode::Char(key), KeyModifiers::NONE);
            app.reload_if_changed();
        };
        let old = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        app.store.close_sprint(app.board.id).unwrap();
        app.reload();
        press(&mut app, 'E');
        assert!(app.view.sprint_edit_form.is_none());
        assert!(app.view.status.contains("no active sprint"));

        let sprint = app.store.start_sprint(app.board.id, "s2", 7, None).unwrap();
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("plan me"), None)
            .unwrap();
        app.reload();
        assert_eq!(app.view.sprint_view, SprintView::CurrentWork);

        press(&mut app, 'E');
        let form = app.view.sprint_edit_form.take().expect("edits");
        assert_eq!((form.sprint_id, form.name.as_str()), (sprint.id, "s2"));

        app.select_item(&item.key);
        press(&mut app, 'P');
        let item = app.store.get_item(app.board.id, &item.key).unwrap();
        assert_eq!(item.unwrap().sprint_id, Some(sprint.id));

        press(&mut app, 'I');
        let review = app.view.sprint_review.take().expect("review");
        assert_eq!(review.review.sprint.id, sprint.id);
        press(&mut app, 'T');
        let retro = app.view.retro.take().expect("retro");
        assert_eq!(retro.retro.sprint.id, sprint.id);
        press(&mut app, 'B');
        assert_eq!(app.view.burndown.take().unwrap().sprint.id, sprint.id);
        press(&mut app, 'F');
        assert_eq!(app.view.cfd.take().unwrap().sprint.id, sprint.id);

        press(&mut app, 'X');
        assert_eq!(app.view.pending_close_sprint.as_ref().unwrap().name, "s2");
        press(&mut app, 'y');
        assert!(app.store.current_sprint(app.board.id).unwrap().is_none());

        // A sprint chosen with `V` keeps its own keys.
        app.view.event_prompt = None;
        app.view.sprint_view = SprintView::Sprint(old.id);
        press(&mut app, 'E');
        assert!(app.view.sprint_edit_form.is_none());
        assert!(app.view.status.contains("read-only"));
    }

    #[test]
    fn planned_sprints_are_editable_and_closed_sprints_are_read_only() {
        let mut app = test_app();
        let old = app
            .store
            .start_sprint(app.board.id, "old", 5, None)
            .unwrap();
        app.store.close_sprint(app.board.id).unwrap();
        let planned = app
            .store
            .schedule_sprint(app.board.id, "next", 5, None)
            .unwrap();
        app.view.sprints = app.store.list_sprints(app.board.id).unwrap();

        app.view.sprint_view = SprintView::Sprint(planned.id);
        assert!(!app.view.read_only());
        app.view.sprint_view = SprintView::Sprint(old.id);
        assert!(app.view.read_only());
        app.view.sprint_view = SprintView::All;
        assert!(!app.view.read_only());
    }

    #[test]
    fn close_dialog_cycles_and_records_the_goal_outcome() {
        let mut app = test_app();
        let sprint = app
            .store
            .start_sprint(app.board.id, "s1", 7, Some("ship"))
            .expect("sprint");
        let mut new = sample_new_item("goal work");
        new.goal_item = true;
        app.store
            .create_item(app.board.id, &new, Some(sprint.id))
            .expect("item");
        app.request_close_sprint();
        let preview = app.view.pending_close_sprint.clone().expect("preview");
        assert_eq!(preview.goal_progress.total, 1);
        assert_eq!(preview.goal_met, Some(GoalOutcome::No));
        app.handle_key(KeyCode::Char('g'), KeyModifiers::NONE);
        assert_eq!(
            app.view.pending_close_sprint.as_ref().unwrap().goal_met,
            None
        );
        app.handle_key(KeyCode::Char('g'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('g'), KeyModifiers::NONE);
        assert_eq!(
            app.view.pending_close_sprint.as_ref().unwrap().goal_met,
            Some(GoalOutcome::Partial)
        );
        app.handle_key(KeyCode::Char('y'), KeyModifiers::NONE);
        let closed = app.store.sprint_by_id(sprint.id).unwrap().unwrap();
        assert_eq!(closed.goal_met, Some(GoalOutcome::Partial));
        assert_eq!(closed.goal_progress.unwrap().total, 1);
    }

    #[test]
    fn planning_toggles_item_between_sprint_and_backlog() {
        let mut app = test_app();
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("plan me"), None)
            .unwrap();
        load_all_items(&mut app);
        app.view.selected_col = 0; // Backlog column
        app.view.selected_row = 0;

        app.plan_selected_item();
        let planned = app
            .store
            .get_item(app.board.id, &item.key)
            .unwrap()
            .unwrap();
        assert_eq!(planned.sprint_id, Some(sprint.id));

        load_all_items(&mut app);
        app.view.selected_col = 0;
        app.view.selected_row = 0;
        app.plan_selected_item();
        let unplanned = app
            .store
            .get_item(app.board.id, &item.key)
            .unwrap()
            .unwrap();
        assert_eq!(unplanned.sprint_id, None);
    }

    /// S-1 to S-5 with S-1 and S-5 in the active sprint, and S-4 and S-5 Done.
    fn board_to_plan() -> (App, i64) {
        let mut app = test_app();
        let board = app.board.id;
        let sprint = app.store.start_sprint(board, "s1", 7, None).unwrap();
        for sprint_id in [Some(sprint.id), None, None, None, Some(sprint.id)] {
            let new = sample_new_item("work");
            app.store.create_item(board, &new, sprint_id).unwrap();
        }
        for key in ["S-4", "S-5"] {
            for status in [
                Status::Ready,
                Status::InProgress,
                Status::Review,
                Status::Done,
            ] {
                app.store.move_item(board, key, status).unwrap();
            }
        }
        app.reload();
        (app, sprint.id)
    }

    fn mark(app: &mut App, keys: &[&str]) {
        app.view.marked = keys.iter().map(|key| key.to_string()).collect();
    }

    fn press(app: &mut App, key: char) {
        app.handle_key(KeyCode::Char(key), KeyModifiers::NONE);
        app.reload_if_changed();
    }

    /// The items in the sprint.
    fn planned(app: &App, sprint: i64) -> Vec<String> {
        let items = app.store.list_items_for_sprint(app.board.id, sprint, true);
        let mut keys: Vec<_> = items.unwrap().into_iter().map(|item| item.key).collect();
        keys.sort();
        keys
    }

    #[test]
    fn marked_items_are_planned_together() {
        let (mut app, sprint) = board_to_plan();
        // The selected one is not marked, so it stays as it is.
        app.select_item("S-3");
        mark(&mut app, &["S-1", "S-2", "S-4", "S-5"]);
        press(&mut app, 'P');
        assert_eq!(planned(&app, sprint), ["S-1", "S-2", "S-5"]);
        assert_eq!(
            app.view.status,
            "1 item(s) planned into s1 · 3 skipped: Done (S-4, S-5); already in the sprint (S-1)"
        );
        assert!(!app.view.status_is_error);
        assert!(app.view.marked.is_empty());
        assert_eq!(app.view.selected_item().unwrap().key, "S-3");

        mark(&mut app, &["S-1", "S-2", "S-5"]);
        ui::in_chinese(|| press(&mut app, 'P'));
        assert_eq!(planned(&app, sprint), ["S-5"], "all were in the sprint");
        assert_eq!(
            app.view.status,
            "已把 2 个工作项移回 Backlog · 跳过 1 个：完成（S-5）"
        );

        mark(&mut app, &["S-1", "S-2", "S-3"]);
        press(&mut app, 'P');
        assert_eq!(planned(&app, sprint), ["S-1", "S-2", "S-3", "S-5"]);
        assert_eq!(app.view.status, "3 item(s) planned into s1");
    }

    #[test]
    fn marks_that_cannot_be_planned_stay_and_say_why() {
        let (mut app, sprint) = board_to_plan();
        app.store.archive_item(app.board.id, "S-3").unwrap();
        app.view.show_archived = true;
        app.reload();
        // Whatever is selected, even an archived item.
        app.select_item("S-3");
        mark(&mut app, &["S-3", "S-4"]);
        press(&mut app, 'P');
        assert_eq!(
            app.view.status,
            "none of the marked items can be planned: archived (S-3); Done (S-4)"
        );
        assert!(app.view.status_is_error);
        assert_eq!(app.view.marked.len(), 2);

        app.store.close_sprint(app.board.id).unwrap();
        app.reload();
        app.view.event_prompt = None;
        mark(&mut app, &["S-2"]);
        press(&mut app, 'P');
        assert_eq!(app.view.status, "no active sprint");
        assert_eq!(app.view.marked.len(), 1);
        assert_eq!(planned(&app, sprint), ["S-5"]);
    }

    #[test]
    fn work_in_the_flow_only_leaves_the_sprint_after_a_confirmation() {
        let (mut app, sprint) = board_to_plan();
        for key in ["S-1", "S-2"] {
            let ready = Status::Ready;
            app.store.move_item(app.board.id, key, ready).unwrap();
        }
        app.reload();
        // On the way in there is nothing to confirm.
        mark(&mut app, &["S-1", "S-2"]);
        press(&mut app, 'P');
        assert!(app.view.pending_unplan.is_none());
        assert_eq!(planned(&app, sprint), ["S-1", "S-2", "S-5"]);

        mark(&mut app, &["S-1", "S-2"]);
        press(&mut app, 'P');
        let pending = app.view.pending_unplan.as_ref().expect("a question");
        assert_eq!(pending.change.in_flight_leaving().len(), 2);
        press(&mut app, 'n');
        assert!(app.view.pending_unplan.is_none());
        assert_eq!(app.view.marked.len(), 2);
        assert_eq!(planned(&app, sprint), ["S-1", "S-2", "S-5"]);

        press(&mut app, 'P');
        press(&mut app, 'y');
        assert!(app.view.pending_unplan.is_none());
        assert!(app.view.marked.is_empty());
        assert_eq!(app.view.status, "2 item(s) returned to the backlog");
        assert_eq!(planned(&app, sprint), ["S-5"]);
        let item = app.store.get_item(app.board.id, "S-1").unwrap().unwrap();
        assert_eq!(item.status, Status::Ready);
    }

    #[test]
    fn returning_marked_items_skips_what_changed_while_the_question_was_open() {
        for (what, expected) in [
            ("archived", "archived (S-1)"),
            ("done", "Done (S-1)"),
            ("cancelled", "Cancelled (S-1)"),
        ] {
            let (mut app, sprint) = board_to_plan();
            for key in ["S-1", "S-2"] {
                app.store
                    .move_item(app.board.id, key, Status::Ready)
                    .unwrap();
            }
            app.store
                .set_item_sprint(app.board.id, "S-2", Some(sprint))
                .unwrap();
            app.reload();
            mark(&mut app, &["S-1", "S-2"]);
            press(&mut app, 'P');
            assert!(app.view.pending_unplan.is_some(), "{what}");
            let board = app.board.id;
            match what {
                "archived" => {
                    app.store.archive_item(board, "S-1").unwrap();
                }
                "done" => {
                    for status in [Status::InProgress, Status::Review, Status::Done] {
                        app.store.move_item(board, "S-1", status).unwrap();
                    }
                }
                "cancelled" => {
                    app.store
                        .move_item(board, "S-1", Status::Cancelled)
                        .unwrap();
                }
                _ => unreachable!(),
            }
            press(&mut app, 'y');
            assert!(app.view.pending_unplan.is_none(), "{what}");
            assert_eq!(
                app.view.status,
                format!("1 item(s) returned to the backlog · 1 skipped: {expected}").as_str(),
                "{what}"
            );
            let one = app.store.get_item(board, "S-1").unwrap().unwrap();
            let two = app.store.get_item(board, "S-2").unwrap().unwrap();
            assert_eq!(
                one.sprint_id,
                Some(sprint),
                "{what}: S-1 stays in the sprint"
            );
            assert_eq!(two.sprint_id, None, "{what}: S-2 returns to the backlog");
            assert_eq!(planned(&app, sprint), ["S-1", "S-5"], "{what}");
        }
    }

    #[test]
    fn returning_marked_items_does_not_join_one_that_left_the_sprint_meanwhile() {
        let (mut app, sprint) = board_to_plan();
        for key in ["S-1", "S-2"] {
            app.store
                .move_item(app.board.id, key, Status::Ready)
                .unwrap();
        }
        app.store
            .set_item_sprint(app.board.id, "S-2", Some(sprint))
            .unwrap();
        app.reload();
        mark(&mut app, &["S-1", "S-2"]);
        press(&mut app, 'P');
        assert!(app.view.pending_unplan.is_some());
        app.store
            .set_item_sprint(app.board.id, "S-1", None)
            .unwrap();
        press(&mut app, 'y');
        let one = app.store.get_item(app.board.id, "S-1").unwrap().unwrap();
        let two = app.store.get_item(app.board.id, "S-2").unwrap().unwrap();
        assert_eq!(one.sprint_id, None, "S-1 stays out of the sprint");
        assert_eq!(two.sprint_id, None, "S-2 returns to the backlog");
        assert_eq!(planned(&app, sprint), ["S-5"]);
        assert_eq!(
            app.view.status,
            "1 item(s) returned to the backlog · 1 skipped: not in the sprint (S-1)"
        );
    }

    #[test]
    fn closing_sprint_returns_unfinished_items_to_backlog() {
        let mut app = test_app();
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        let item = app
            .store
            .create_item(
                app.board.id,
                &sample_new_item("unfinished"),
                Some(sprint.id),
            )
            .unwrap();
        load_all_items(&mut app);

        app.request_close_sprint();
        let preview = app.view.pending_close_sprint.clone().expect("preview");
        assert_eq!(preview.done_count, 0);
        assert_eq!(preview.done_points, 0);
        assert_eq!(preview.carryover_count, 1);

        app.confirm_close_sprint();
        let carried = app
            .store
            .get_item(app.board.id, &item.key)
            .unwrap()
            .unwrap();
        assert_eq!(carried.sprint_id, None);
        assert_eq!(carried.status, Status::Backlog);
        assert!(app.store.current_sprint(app.board.id).unwrap().is_none());
        assert!(app.view.pending_close_sprint.is_none());
    }

    #[test]
    fn closing_sprint_reports_archived_items_without_reopening_them() {
        let mut app = test_app();
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("archived"), Some(sprint.id))
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::Ready)
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::InProgress)
            .unwrap();
        app.store.archive_item(app.board.id, &item.key).unwrap();
        load_all_items(&mut app);

        app.request_close_sprint();
        let preview = app.view.pending_close_sprint.clone().expect("preview");
        assert_eq!(preview.carryover_count, 0);
        assert_eq!(preview.archived_count, 1);

        app.confirm_close_sprint();
        let archived = app
            .store
            .get_item(app.board.id, &item.key)
            .unwrap()
            .unwrap();
        assert!(archived.archived_at.is_some());
        assert_eq!(archived.status, Status::InProgress);
        assert_eq!(archived.sprint_id, Some(sprint.id));
    }

    #[test]
    fn sprint_view_filters_items_to_the_selected_sprint() {
        let mut app = test_app();
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        let in_sprint = app
            .store
            .create_item(app.board.id, &sample_new_item("in sprint"), Some(sprint.id))
            .unwrap();
        app.store
            .create_item(app.board.id, &sample_new_item("backlog"), None)
            .unwrap();

        app.view.sprint_view = SprintView::Sprint(sprint.id);
        app.load_items().unwrap();
        assert_eq!(app.view.items.len(), 1);
        assert_eq!(app.view.items[0].key, in_sprint.key);

        app.view.sprint_view = SprintView::All;
        app.load_items().unwrap();
        assert_eq!(app.view.items.len(), 2);
    }

    #[test]
    fn history_selection_switches_the_board_view() {
        let mut app = test_app();
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("in sprint"), Some(sprint.id))
            .unwrap();

        let backlog = app
            .store
            .create_item(app.board.id, &sample_new_item("backlog"), None)
            .unwrap();

        let choose = |app: &mut App, keys: &[KeyCode]| {
            app.handle_key(KeyCode::Char('V'), KeyModifiers::NONE);
            for key in keys.iter().chain([&KeyCode::Enter]) {
                app.handle_key(*key, KeyModifiers::NONE);
            }
            assert!(app.view.sprint_history.is_none());
            let items = app.view.items.iter().map(|item| item.key.clone());
            (app.view.sprint_view, items.collect::<Vec<_>>())
        };
        let both = vec![item.key.clone(), backlog.key];
        assert_eq!(
            choose(&mut app, &[]),
            (SprintView::CurrentWork, both.clone())
        );
        assert_eq!(app.view.status, "viewing: Current work");
        assert_eq!(
            choose(&mut app, &[KeyCode::Down, KeyCode::Down]),
            (SprintView::Sprint(sprint.id), vec![item.key])
        );
        assert_eq!(app.view.status, "viewing: Sprint s1 (active)");
        assert_eq!(
            choose(&mut app, &[KeyCode::Up]),
            (SprintView::All, both.clone())
        );
        assert_eq!(
            choose(&mut app, &[KeyCode::Down, KeyCode::Down]),
            (SprintView::CurrentWork, both),
            "around the end"
        );
    }

    #[test]
    fn the_progress_is_that_of_the_sprint_on_screen() {
        let mut app = test_app();
        let board = app.board.id;
        app.reload();
        assert_eq!(app.view.progress, None);

        let old = app.store.start_sprint(board, "s1", 7, None).unwrap();
        for title in ["one", "two"] {
            let new = sample_new_item(title);
            app.store.create_item(board, &new, Some(old.id)).unwrap();
        }
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            app.store.move_item(board, "S-1", status).unwrap();
        }
        app.view.filter = "no such item".to_string();
        app.reload();
        let half = SprintProgress::Points { done: 3, total: 6 };
        assert_eq!(app.view.progress, Some(half));

        app.store.close_sprint(board).unwrap();
        app.reload();
        assert_eq!(app.view.progress, None);
        // It asks about the Sprint Review.
        app.view.event_prompt = None;

        let new = app.store.start_sprint(board, "s2", 7, None).unwrap();
        app.store
            .set_item_sprint(board, "S-2", Some(new.id))
            .unwrap();
        app.reload();
        let nothing = SprintProgress::Points { done: 0, total: 3 };
        for (steps, progress) in [(3, half), (2, nothing), (1, nothing)] {
            app.handle_key(KeyCode::Char('V'), KeyModifiers::NONE);
            for _ in 0..steps {
                app.handle_key(KeyCode::Down, KeyModifiers::NONE);
            }
            app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
            assert_eq!(app.view.progress, Some(progress), "{}", app.view.status);
        }
    }

    #[test]
    fn switching_the_sprint_view_drops_marks_outside_it() {
        let mut app = test_app();
        let board = app.board.id;
        let sprint = app.store.start_sprint(board, "s1", 7, None).unwrap();
        let done = app
            .store
            .create_item(board, &sample_new_item("done"), Some(sprint.id))
            .unwrap();
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            app.store.move_item(board, &done.key, status).unwrap();
        }
        app.store.close_sprint(board).unwrap();
        let outside = app
            .store
            .create_item(board, &sample_new_item("outside"), None)
            .unwrap();
        app.reload();
        app.select_item(&outside.key);
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        assert!(app.view.marked.contains(&outside.key));

        app.handle_key(KeyCode::Char('V'), KeyModifiers::NONE);
        for _ in 0..2 {
            app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        }
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);

        assert_eq!(app.view.sprint_view, SprintView::Sprint(sprint.id));
        assert!(
            app.view.marked.is_empty(),
            "marks outside the view are gone"
        );
        assert!(app.reload_requested, "the cards need more than the items");
        app.handle_key(KeyCode::Char('A'), KeyModifiers::NONE);
        let outside = app.store.get_item(board, &outside.key).unwrap().unwrap();
        assert!(outside.archived_at.is_none());
        assert!(app.view.status_is_error, "{}", app.view.status);
    }

    #[test]
    fn a_sprint_that_starts_meanwhile_does_not_change_the_choice() {
        let mut app = test_app();
        let old = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        app.store.close_sprint(app.board.id).unwrap();
        app.reload();
        app.handle_key(KeyCode::Char('V'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Up, KeyModifiers::NONE);

        app.store.start_sprint(app.board.id, "s2", 7, None).unwrap();
        app.reload();
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);

        assert_eq!(app.view.sprint_view, SprintView::Sprint(old.id));
    }

    #[test]
    fn closed_sprint_view_is_read_only() {
        let mut app = test_app();
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        app.store.close_sprint(app.board.id).unwrap();
        app.view.sprint = None; // what reload leaves after the sprint closes
        app.view.sprint_view = SprintView::Sprint(sprint.id);

        assert!(app.view.read_only());
        app.request_done();
        assert!(app.view.status.contains("read-only"));
    }

    #[test]
    fn undo_is_blocked_while_browsing_a_closed_sprint() {
        let mut app = test_app();
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("moved"), None)
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::Ready)
            .unwrap();
        app.last_move = Some(UndoMove {
            key: item.key.clone(),
            from: Status::Backlog,
            to: Status::Ready,
        });
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        app.store.close_sprint(app.board.id).unwrap();
        app.view.sprint = None;
        app.view.sprint_view = SprintView::Sprint(sprint.id);

        app.handle_key(KeyCode::Char('z'), KeyModifiers::CONTROL);

        assert!(app.view.status.contains("read-only"));
        let item = app
            .store
            .get_item(app.board.id, &item.key)
            .unwrap()
            .unwrap();
        assert_eq!(item.status, Status::Ready);
    }
}
