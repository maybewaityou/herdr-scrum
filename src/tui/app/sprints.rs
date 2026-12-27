//! Sprint forms, closing a sprint, sprint history and sprint planning.

use jiff::ZonedDateTime;

use super::forms::{CloseSprintPreview, SprintEditField, SprintEditForm, SprintForm, SprintMode};
use super::view::{SprintHistory, SprintView};
use super::{App, clean_option};
use crate::domain::{GoalProgress, Status};
use crate::herdr::Herdr;
use crate::service::{clear_item_badges, refresh_workspace_summary, release_managed_tab};
use crate::store::SprintEdit;
use crate::tui::ui;

impl App {
    pub(super) fn open_sprint_form(&mut self) {
        let days = self.config.sprint_days();
        let mut form = SprintForm::new(days);
        // Scheduling is always allowed; starting is guarded by the store.
        if let Ok(Some(active)) = self.store.current_sprint(self.board.id) {
            form.mode = SprintMode::PlanOnly;
            self.view.info(format!(
                "{} is active; this form will plan the next sprint",
                active.name
            ));
        } else {
            self.view
                .info("start sprint: set days, goal and mode".to_string());
        }
        self.view.sprint_form = Some(form);
    }

    pub(super) fn submit_sprint_form(&mut self) {
        let Some(form) = self.view.sprint_form.clone() else {
            return;
        };
        let days = match form.days.trim().parse::<u32>() {
            Ok(days) if crate::domain::is_valid_sprint_length(days) => days,
            _ => {
                self.view.error(format!(
                    "start sprint: days must be 1..={}",
                    crate::domain::MAX_SPRINT_DAYS
                ));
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
                if started {
                    // A new sprint means new work: leave any history view
                    // behind.
                    self.view.sprint_view = SprintView::CurrentWork;
                    self.view.selected_col = 0;
                    self.view.selected_row = 0;
                    self.view.details_scroll.set(0);
                    self.view
                        .info(format!("started {} ({} days)", sprint.name, days));
                } else {
                    self.view
                        .info(format!("planned {} ({} days)", sprint.name, days));
                }
                self.reload_requested = true;
            }
            Err(error) => self.view.error(format!("sprint: {error}")),
        }
    }

    pub(super) fn open_sprint_edit_form(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some(sprint) = self.view.viewed_sprint() else {
            self.view
                .error(ui::tr("no active sprint · V selects a planned one"));
            return;
        };
        if sprint.state.is_finished() {
            self.view
                .error(format!("{} is {} and read-only", sprint.name, sprint.state));
            return;
        }

        let days = sprint.total_days().unwrap_or(0);
        self.view.sprint_edit_form = Some(SprintEditForm {
            sprint_id: sprint.id,
            name: sprint.name.clone(),
            days: days.to_string(),
            goal: sprint.goal.clone().unwrap_or_default(),
            field: SprintEditField::Name,
        });
    }

    pub(super) fn submit_sprint_edit_form(&mut self) {
        let Some(form) = self.view.sprint_edit_form.clone() else {
            return;
        };
        let days = match form.days.trim().parse::<u32>() {
            Ok(days) if crate::domain::is_valid_sprint_length(days) => days,
            _ => {
                self.view.error(format!(
                    "edit sprint: days must be 1..={}",
                    crate::domain::MAX_SPRINT_DAYS
                ));
                return;
            }
        };
        let name = form.name.trim();
        if name.is_empty() {
            self.view
                .error("edit sprint: name must not be empty".to_string());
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
                self.view
                    .info(format!("updated {} ({} days)", sprint.name, days));
                self.reload_requested = true;
            }
            Err(error) => self.view.error(format!("edit sprint: {error}")),
        }
    }

    pub(super) fn request_close_sprint(&mut self) {
        let Some(sprint) = self.store.current_sprint(self.board.id).ok().flatten() else {
            self.view.error("no active sprint".to_string());
            return;
        };

        // Query the active sprint directly: the board may be showing a
        // historical sprint, whose item list must not affect this preview.
        let items = match self
            .store
            .list_items_for_sprint(self.board.id, sprint.id, true)
        {
            Ok(items) => items,
            Err(error) => {
                self.view.error(format!("close sprint: {error}"));
                return;
            }
        };

        let mut done_points = 0u32;
        let mut done_count = 0u32;
        let mut carryover_count = 0u32;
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
                _ => carryover_count += 1,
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
        match self
            .store
            .close_sprint_with_goal(self.board.id, goal_met, None)
        {
            Ok(summary) => {
                let herdr = Herdr::new();
                for item in &summary.carryover {
                    clear_item_badges(&herdr, &self.store, item, self.workspace_mode());
                    release_managed_tab(&herdr, &self.store, item, self.workspace_mode());
                }
                refresh_workspace_summary(&herdr, &self.store, &self.board, self.workspace_mode());

                self.view.pending_close_sprint = None;
                let mut message = format!(
                    "closed {}: {} done ({} pts), {} to backlog, {} archived",
                    summary.sprint.name,
                    summary.done_count,
                    summary.done_points,
                    summary.carryover_count,
                    summary.archived_count
                );
                match crate::service::increment::tag_increment(
                    &self.config,
                    &self.board,
                    &summary.sprint,
                ) {
                    Ok(Some(tag)) => message.push_str(&format!(" · tagged {tag}")),
                    Ok(None) => {}
                    Err(error) => message.push_str(&format!(" · tag: {error:#}")),
                }
                self.view.info(message);
                self.reload_requested = true;
                self.ask_about_events(&summary.sprint);
            }
            Err(error) => {
                self.view.pending_close_sprint = None;
                self.view.error(format!("close sprint: {error}"));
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
            self.view.error(ui::tr("no item selected").to_string());
            return;
        };

        if matches!(status, Status::Done | Status::Cancelled) {
            self.view.error(format!(
                "{key} is {}; cannot plan it",
                ui::status_label(status)
            ));
            return;
        }
        let Some(sprint) = self.store.current_sprint(self.board.id).ok().flatten() else {
            self.view.error("no active sprint".to_string());
            return;
        };

        let target = if sprint_id == Some(sprint.id) {
            None
        } else {
            Some(sprint.id)
        };
        match self.store.set_item_sprint(self.board.id, &key, target) {
            Ok(item) => {
                self.view.info(if target.is_some() {
                    format!("{} planned into {}", item.key, sprint.name)
                } else {
                    format!("{} returned to backlog", item.key)
                });
                self.pending_select = Some(item.key);
                self.reload_requested = true;
            }
            Err(error) => self.view.error(format!("plan: {error}")),
        }
    }

    pub(super) fn open_sprint_history(&mut self) {
        match self.store.list_sprints(self.board.id) {
            Ok(sprints) => {
                self.view.sprints = sprints;
                self.view.sprint_history = Some(SprintHistory {
                    selected: self.view.sprint_view,
                });
            }
            Err(error) => self.view.error(format!("sprint history: {error}")),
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

        self.view.sprint_view = history.selected;
        self.view.selected_col = 0;
        self.view.selected_row = 0;
        self.view.details_scroll.set(0);
        match self.load_items() {
            Ok(()) => {
                let label = ui::sprint_view_label(&self.view);
                self.view.info(ui::fill("viewing: {}", &[label]));
            }
            Err(error) => self.view.error(format!("view: {error}")),
        }
    }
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

    #[test]
    fn sprint_form_starts_a_sprint() {
        let mut app = test_app();
        assert!(app.store.current_sprint(app.board.id).unwrap().is_none());

        app.view.sprint_form = Some(SprintForm {
            days: "7".to_string(),
            goal: "ship it".to_string(),
            mode: SprintMode::StartNow,
            field: SprintField::Start,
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
            days: "0".to_string(),
            goal: String::new(),
            mode: SprintMode::StartNow,
            field: SprintField::Start,
        });
        app.submit_sprint_form();

        assert!(app.store.current_sprint(app.board.id).unwrap().is_none());
        assert!(app.view.sprint_form.is_some());
    }

    #[test]
    fn sprint_form_can_plan_without_starting() {
        let mut app = test_app();
        app.view.sprint_form = Some(SprintForm {
            days: "7".to_string(),
            goal: "later".to_string(),
            mode: SprintMode::PlanOnly,
            field: SprintField::Start,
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
            sprint_id: sprint.id,
            name: "renamed".to_string(),
            days: "4".to_string(),
            goal: "new".to_string(),
            field: SprintEditField::Save,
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
