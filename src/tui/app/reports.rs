//! Report overlays: item detail, burndown, CFD, swimlanes, standup and
//! the Sprint Review.

use jiff::{SignedDuration, Timestamp, ZonedDateTime};

use super::App;
use super::drafts::{self, FormDraft};
use super::view::{
    BoardColumn, BurndownView, CfdView, FlowView, ItemDetailView, SprintReviewView, StandupView,
    SwimlaneGroup, SwimlaneView,
};
use crate::domain::{Completion, Item, ScrumEvent, Sprint, Status};
use crate::service::increment::{
    SprintReview, add_feedback, build_sprint_review, review_doc_path, write_sprint_review,
};
use crate::service::sprint_events::DocumentOutcome;
use crate::service::{
    attach_sprint_goal, build_standup_report, flow, machines_elsewhere, render_standup_markdown,
};
use crate::store::{ItemFilter, SprintFilter, StoreError};
use crate::tui::ui::{StatusText, status_text};

impl App {
    pub(super) fn open_burndown(&mut self) {
        let sprint = match self.store.current_sprint(self.board.id) {
            Ok(Some(sprint)) => sprint,
            Ok(None) => match self.store.last_closed_sprint(self.board.id) {
                Ok(Some(sprint)) => sprint,
                Ok(None) => {
                    self.view.error(status_text!("no active or closed sprint"));
                    return;
                }
                Err(error) => {
                    self.view.error(status_text!("burndown: {}", error));
                    return;
                }
            },
            Err(error) => {
                self.view.error(status_text!("burndown: {}", error));
                return;
            }
        };

        match self.store.list_snapshots(sprint.id) {
            Ok(snapshots) => {
                self.view.burndown = Some(BurndownView {
                    sprint,
                    snapshots,
                    today: ZonedDateTime::now().date(),
                });
            }
            Err(error) => self.view.error(status_text!("burndown: {}", error)),
        }
    }

    pub(super) fn open_cfd(&mut self) {
        let sprint = match self.store.current_sprint(self.board.id) {
            Ok(Some(sprint)) => sprint,
            Ok(None) => match self.store.last_closed_sprint(self.board.id) {
                Ok(Some(sprint)) => sprint,
                Ok(None) => {
                    self.view.error(status_text!("no active or closed sprint"));
                    return;
                }
                Err(error) => {
                    self.view.error(status_text!("cfd: {}", error));
                    return;
                }
            },
            Err(error) => {
                self.view.error(status_text!("cfd: {}", error));
                return;
            }
        };

        match self.store.cfd_points(&sprint, ZonedDateTime::now().date()) {
            Ok(points) => {
                self.view.cfd = Some(CfdView { sprint, points });
            }
            Err(error) => self.view.error(status_text!("cfd: {}", error)),
        }
    }

    pub(super) fn open_flow(&mut self) {
        let sprint = match self.store.current_sprint(self.board.id) {
            Ok(Some(sprint)) => sprint,
            Ok(None) => match self.store.last_closed_sprint(self.board.id) {
                Ok(Some(sprint)) => sprint,
                Ok(None) => {
                    self.view.error(status_text!("no active or closed sprint"));
                    return;
                }
                Err(error) => {
                    self.view.error(status_text!("flow: {}", error));
                    return;
                }
            },
            Err(error) => {
                self.view.error(status_text!("flow: {}", error));
                return;
            }
        };

        match flow::build_flow_report(
            &self.store,
            &self.board,
            &sprint,
            &self.view.machine_aliases,
        ) {
            Ok(report) => {
                self.view.flow = Some(FlowView {
                    sprint,
                    report,
                    scroll: Default::default(),
                });
            }
            Err(error) => self.view.error(status_text!("flow: {}", error)),
        }
    }

    pub(super) fn open_swimlane(&mut self) {
        let view = &self.view;
        let columns = Status::BOARD.into_iter().map(BoardColumn::Status);
        let (shown, hidden): (Vec<&Item>, Vec<&Item>) = columns
            .flat_map(|column| view.items_of(column))
            .partition(|item| view.matches_filter(item));
        self.view.swimlane = Some(SwimlaneView {
            items: shown.into_iter().cloned().collect(),
            filter: view.filter.trim().to_string(),
            hidden: hidden.len(),
            group_by: SwimlaneGroup::Kind,
        });
    }

    pub(super) fn open_standup(&mut self) {
        match self.standup_snapshot() {
            Ok(standup) => {
                self.view.standup = Some(standup);
            }
            Err(error) => self.view.error(status_text!("standup: {}", error)),
        }
    }

    /// The report covers the whole board, not just the sprint slice currently
    /// on screen, so it matches `herdr-scrum standup`.
    fn standup_snapshot(&self) -> Result<StandupView, StoreError> {
        let items = self.store.list_items(
            self.board.id,
            ItemFilter {
                status: None,
                sprint: SprintFilter::All,
                include_archived: false,
            },
        )?;
        let events = self.store.events_for_board(self.board.id)?;
        let machines = machines_elsewhere(&self.store, self.board.id)?;
        let now = Timestamp::now();
        let mut report = build_standup_report(
            &items,
            &events,
            &self.view.agent_status,
            &machines,
            now,
            now.checked_sub(SignedDuration::from_hours(24))
                .expect("24 hours before now is in range"),
        );
        let sprint = self.store.current_sprint(self.board.id)?;
        attach_sprint_goal(
            &mut report,
            sprint.as_ref(),
            &items,
            &self.view.agent_status,
            &machines,
        );
        Ok(StandupView {
            report,
            scroll: Default::default(),
            message: None,
        })
    }

    pub(super) fn refresh_standup(&mut self) {
        match self.standup_snapshot() {
            Ok(mut standup) => {
                standup.show_message(status_text!("standup refreshed"));
                self.view.standup = Some(standup);
            }
            Err(error) => {
                if let Some(standup) = &mut self.view.standup {
                    standup.show_message(status_text!("refresh: {}", error));
                }
            }
        }
    }

    /// Snapshot the selected item (plus its events) into the detail overlay.
    pub(super) fn open_item_detail(&mut self) {
        let Some(item) = self.view.selected_item().cloned() else {
            self.view.error(status_text!("no item selected"));
            return;
        };
        if let Err(error) = self.ensure_selected_events() {
            self.view.error(status_text!("events: {}", error));
        }
        let events = self.view.events.get(&item.id).cloned().unwrap_or_default();
        let stamp = self.detail_stamp_for(item.id);
        self.view.item_detail = Some(ItemDetailView {
            item,
            events,
            scroll: Default::default(),
        });
        self.detail_stamp = Some(stamp);
    }

    /// Stamp identifying the current Completion Report, the review, finalize
    /// and check rounds and the latest check run for an item.
    ///
    /// The detail overlay is a snapshot; comparing this before and after a
    /// reload lets a new report or an async verdict (`finalized`, `finalize
    /// failed`, a review result) refresh the overlay once, without reshuffling
    /// text every poll.
    pub(super) fn detail_stamp_for(&self, item_id: i64) -> String {
        let review = self
            .view
            .reviews
            .get(&item_id)
            .map(|review| {
                format!(
                    "{}:{}",
                    review.state.as_str(),
                    review.finished_at.as_deref().unwrap_or("")
                )
            })
            .unwrap_or_default();
        let finalize = self
            .view
            .finalizes
            .get(&item_id)
            .map(|finalize| {
                let changed_at = finalize
                    .finished_at
                    .as_ref()
                    .or(finalize.stopped_at.as_ref());
                format!(
                    "{}:{}",
                    // Its place in the queue changes with the merges before it.
                    finalize.standing(),
                    changed_at.map_or("", String::as_str)
                )
            })
            .unwrap_or_default();
        let completion = match self.view.completions.get(&item_id) {
            Some(Completion::Reported { event_id, .. }) => event_id.to_string(),
            Some(Completion::Missing) => "missing".to_string(),
            None => String::new(),
        };
        let check = self
            .view
            .checks
            .get(&item_id)
            .map(|round| format!("{}:{}:{:?}", round.id, round.state.as_str(), round.ahead))
            .unwrap_or_default();
        let auto_review = self
            .view
            .auto_reviews
            .get(&item_id)
            .map(|review| {
                let opened = review.opened_at.as_deref().unwrap_or_default();
                format!("{}:{}:{opened}", review.id, review.step.as_str())
            })
            .unwrap_or_default();
        let checked_at = self
            .view
            .dod
            .get(&item_id)
            .and_then(|dod| dod.checked_at.as_deref())
            .unwrap_or_default();
        format!("{review}|{finalize}|{completion}|{check}|{auto_review}|{checked_at}")
    }

    /// Reload an open detail overlay from the store, keeping its scroll offset.
    /// Rendering clamps the offset to the new content, so a shorter snapshot is
    /// safe. This is deliberately separate from [`App::reload`]: background
    /// refreshes must not reshuffle text while it is being read.
    ///
    /// `quiet` suppresses the status message for automatic refreshes.
    pub(super) fn refresh_item_detail(&mut self, quiet: bool) {
        let Some(key) = self
            .view
            .item_detail
            .as_ref()
            .map(|detail| detail.item.key.clone())
        else {
            return;
        };
        // Query by key instead of looking in `view.items`: the item may have
        // moved out of the current sprint view since the overlay opened.
        let item = match self.store.get_item(self.board.id, &key) {
            Ok(Some(item)) => item,
            Ok(None) => {
                self.view
                    .error(status_text!("{} is no longer available", key));
                return;
            }
            Err(error) => {
                self.view.error(status_text!("refresh: {}", error));
                return;
            }
        };
        let events = match self.store.events_for_item(item.id) {
            Ok(events) => events,
            Err(error) => {
                self.view.error(status_text!("refresh: {}", error));
                return;
            }
        };
        let item_id = item.id;
        if let Some(detail) = &mut self.view.item_detail {
            detail.item = item;
            detail.events = events;
        }
        self.detail_stamp = Some(self.detail_stamp_for(item_id));
        if !quiet {
            self.view.info(status_text!("details refreshed"));
        }
    }

    /// Write the Markdown report next to the repository (or in the current
    /// directory when the board has no repo root).
    /// The sprint a review covers: the active one, else the last closed.
    fn sprint_review_snapshot(&self, sprint: &Sprint) -> anyhow::Result<SprintReview> {
        build_sprint_review(&self.store, &self.config, &self.board, sprint)
    }

    /// `retro_next` when the sprint has just closed.
    pub(super) fn open_sprint_review(&mut self, sprint: &Sprint, retro_next: bool) {
        match self.sprint_review_snapshot(sprint) {
            Ok(review) => {
                let mut feedback_input = None;
                if let Some(FormDraft::SprintReview { sprint_id, text }) =
                    self.saved_draft(&drafts::sprint_review_key(sprint.id))
                    && sprint_id == sprint.id
                {
                    feedback_input = Some(text);
                }
                self.view.sprint_review = Some(SprintReviewView {
                    review,
                    scroll: Default::default(),
                    feedback_input,
                    existing: None,
                    retro_next,
                    message: None,
                });
            }
            Err(error) => self
                .view
                .error(status_text!("sprint review: {}", format_args!("{error:#}"))),
        }
    }

    pub(super) fn add_review_feedback(&mut self, text: &str) -> bool {
        let Some(view) = &self.view.sprint_review else {
            return false;
        };
        let sprint = &view.review.sprint;
        let result = add_feedback(&mut self.store, &self.board, sprint, text);
        let added = result.is_ok();
        let message = match result {
            Ok(item) => {
                self.reload_requested = true;
                status_text!("{} added to the Product Backlog", item.key)
            }
            Err(error) => status_text!("feedback: {}", format_args!("{error:#}")),
        };
        self.refresh_sprint_review(Some(message));
        added
    }

    pub(super) fn refresh_sprint_review(&mut self, message: Option<StatusText>) {
        let Some(view) = &self.view.sprint_review else {
            return;
        };
        let snapshot = self.sprint_review_snapshot(&view.review.sprint);
        if let Some(view) = &mut self.view.sprint_review {
            match snapshot {
                Ok(review) => {
                    view.review = review;
                    let message =
                        message.unwrap_or_else(|| status_text!("sprint review refreshed"));
                    view.show_message(message);
                }
                Err(error) => {
                    let message = match message {
                        Some(mut message) => {
                            message.push(status_text!("refresh: {}", format_args!("{error:#}")));
                            message
                        }
                        None => status_text!("refresh: {}", format_args!("{error:#}")),
                    };
                    view.show_message(message);
                }
            }
        }
    }

    pub(super) fn write_sprint_review(&mut self, overwrite: bool) {
        let Some(view) = &self.view.sprint_review else {
            return;
        };
        let sprint = view.review.sprint.clone();
        let Some(path) = review_doc_path(&self.board, &sprint) else {
            if let Some(view) = &mut self.view.sprint_review {
                view.show_message(status_text!(
                    "not written: the board has no repository root"
                ));
            }
            return;
        };
        let outcome = write_sprint_review(
            &mut self.store,
            &self.config,
            &self.board,
            &sprint,
            &[],
            &path,
            overwrite,
        );
        let shown = self.shown_path(&path);
        match outcome {
            Ok(written) if written.outcome == DocumentOutcome::Written => {
                let message = status_text!("wrote {}", shown);
                self.after_sprint_review(message, Some(shown));
            }
            Ok(_) => {
                if let Some(view) = &mut self.view.sprint_review {
                    view.existing = Some(shown);
                    view.message = None;
                }
            }
            Err(error) => {
                if let Some(view) = &mut self.view.sprint_review {
                    view.show_message(status_text!("write: {}", format_args!("{error:#}")));
                }
            }
        }
    }

    pub(super) fn keep_sprint_review(&mut self) {
        let Some(view) = &mut self.view.sprint_review else {
            return;
        };
        let sprint_id = view.review.sprint.id;
        match self
            .store
            .record_scrum_event_held(sprint_id, ScrumEvent::SprintReview)
        {
            Ok(()) => {
                let message = status_text!("the document stays as it is and counts as held");
                self.after_sprint_review(message, None);
            }
            Err(error) => view.show_message(status_text!("write: {}", error)),
        }
    }

    /// The Sprint Review was held. After the end of a sprint the Retrospective
    /// is next; otherwise the overlay stays open.
    fn after_sprint_review(&mut self, message: StatusText, wrote: Option<String>) {
        match &mut self.view.sprint_review {
            Some(view) if !view.retro_next => view.show_message(message),
            _ => self.finish_sprint_review(message, wrote),
        }
    }

    /// Close the overlay, and go on to the Retrospective if that is next.
    pub(super) fn finish_sprint_review(&mut self, message: StatusText, wrote: Option<String>) {
        if let Some(view) = self.view.sprint_review.take() {
            if view.feedback_input.is_some() {
                self.discard_draft(&drafts::sprint_review_key(view.review.sprint.id));
            }
            self.view.info(message);
            if view.retro_next {
                self.ask_about(&view.review.sprint, ScrumEvent::Retrospective, wrote);
            }
        }
    }

    pub(super) fn write_standup(&mut self) {
        let Some(standup) = &self.view.standup else {
            return;
        };
        let markdown = render_standup_markdown(&standup.report);
        let dir = self
            .board
            .repo_root
            .as_deref()
            .filter(|path| std::path::Path::new(path).is_dir())
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        let path = dir.join(format!(
            "standup-{}.md",
            ZonedDateTime::now().strftime("%Y-%m-%d")
        ));

        let message = match std::fs::write(&path, markdown) {
            Ok(()) => status_text!("wrote {}", path.display()),
            Err(error) => status_text!("write: {}", error),
        };
        if let Some(standup) = &mut self.view.standup {
            standup.show_message(message);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use crossterm::event::{KeyCode, KeyModifiers};
    use jiff::ZonedDateTime;

    use crate::config::Config;
    use crate::domain::{Status, Wording};
    use crate::store::Store;
    use crate::tui::app::App;
    use crate::tui::app::keymap::Keymap;
    use crate::tui::app::test_support::*;
    use crate::tui::app::view::{ItemDetailView, SwimlaneGroup};

    #[test]
    fn enter_opens_a_read_only_detail_snapshot() {
        let mut app = test_app();
        app.view = blocked_view();

        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);

        let detail = app.view.item_detail.as_ref().expect("detail overlay");
        assert_eq!(detail.item.key, "S-7");
        assert_eq!(detail.events.len(), 2);
        assert_eq!(detail.scroll.get(), 0);

        // Scrolling is clamped at zero and does not mutate the board.
        app.handle_key(KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(app.view.item_detail.as_ref().unwrap().scroll.get(), 0);
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        app.handle_key(KeyCode::PageDown, KeyModifiers::NONE);
        assert_eq!(app.view.item_detail.as_ref().unwrap().scroll.get(), 11);

        // Esc closes the overlay instead of quitting the app.
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.item_detail.is_none());
        assert!(!app.should_quit);
        assert_eq!(app.view.items[0].title, "block me");
    }

    #[test]
    fn enter_without_a_selected_item_reports_an_error() {
        let mut app = test_app();

        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);

        assert!(app.view.item_detail.is_none());
        assert!(app.view.status_is_error);
    }

    #[test]
    fn reload_key_refreshes_an_open_detail_snapshot() {
        let mut app = test_app();
        let item = detail_test_item(&mut app);
        let events = app.store.events_for_item(item.id).expect("events");
        app.view.item_detail = Some(ItemDetailView {
            item: item.clone(),
            events,
            scroll: 11.into(),
        });

        // A background task finishes while the overlay is open.
        app.store
            .move_item(app.board.id, &item.key, Status::Ready)
            .expect("move");

        app.handle_key(KeyCode::Char('r'), KeyModifiers::NONE);

        let detail = app.view.item_detail.as_ref().expect("detail stays open");
        assert_eq!(detail.item.status, Status::Ready);
        assert_eq!(detail.events.len(), 2, "move event is picked up");
        assert_eq!(detail.scroll.get(), 11, "the scroll offset is preserved");
        assert!(!app.should_quit);
    }

    #[test]
    fn a_configured_reload_key_also_refreshes_the_detail() {
        let mut app = test_app();
        app.view.keymap =
            Keymap::from_config(&HashMap::from([("reload".to_string(), "z".to_string())]));
        let item = detail_test_item(&mut app);
        let events = app.store.events_for_item(item.id).expect("events");
        app.view.item_detail = Some(ItemDetailView {
            item: item.clone(),
            events,
            scroll: Default::default(),
        });
        app.store
            .move_item(app.board.id, &item.key, Status::Ready)
            .expect("move");

        app.handle_key(KeyCode::Char('z'), KeyModifiers::NONE);

        let detail = app.view.item_detail.as_ref().expect("detail stays open");
        assert_eq!(detail.item.status, Status::Ready);
    }

    #[test]
    fn refreshing_a_detail_for_a_deleted_item_reports_an_error() {
        let mut app = test_app();
        let item = detail_test_item(&mut app);
        app.view.item_detail = Some(ItemDetailView {
            item,
            events: Vec::new(),
            scroll: Default::default(),
        });
        // Point the snapshot at a key that is not in the store.
        if let Some(detail) = &mut app.view.item_detail {
            detail.item.key = "S-999".to_string();
        }

        app.handle_key(KeyCode::Char('r'), KeyModifiers::NONE);

        assert!(app.view.status_is_error);
        assert!(app.view.item_detail.is_some(), "the overlay stays open");
    }

    #[test]
    fn burndown_opens_for_the_active_sprint() {
        let mut app = test_app();
        let sprint = app
            .store
            .start_sprint(app.board.id, "demo", 7, None)
            .expect("sprint");
        app.store.snapshot_sprint(app.board.id).expect("snapshot");

        app.open_burndown();
        let burndown = app.view.burndown.as_ref().expect("burndown");
        assert_eq!(burndown.sprint.id, sprint.id);
        assert_eq!(burndown.snapshots.len(), 1);

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.burndown.is_none());
        assert!(!app.should_quit);
    }

    #[test]
    fn cfd_opens_for_the_active_sprint() {
        let mut app = test_app();
        let sprint = app
            .store
            .start_sprint(app.board.id, "demo", 7, None)
            .expect("sprint");

        app.open_cfd();
        let cfd = app.view.cfd.as_ref().expect("cfd");
        assert_eq!(cfd.sprint.id, sprint.id);
        assert_eq!(cfd.points.len(), 1);

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.cfd.is_none());
        assert!(!app.should_quit);
    }

    #[test]
    fn flow_opens_for_the_active_sprint_with_the_service_report() {
        let mut app = test_app();
        let sprint = app
            .store
            .start_sprint(app.board.id, "demo", 7, None)
            .expect("sprint");
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("finished"), Some(sprint.id))
            .expect("item");
        for status in [
            Status::Ready,
            Status::InProgress,
            Status::Review,
            Status::Done,
        ] {
            app.store
                .move_item(app.board.id, &item.key, status)
                .expect("move");
        }

        app.handle_key(KeyCode::Char('Q'), KeyModifiers::NONE);

        let flow_view = app.view.flow.as_ref().expect("flow overlay");
        assert_eq!(flow_view.sprint.id, sprint.id);
        assert_eq!(flow_view.report.summary.completed, 1);
        assert_eq!(flow_view.report.items[0].key, item.key);
        let expected = crate::service::flow::build_flow_report(
            &app.store,
            &app.board,
            &sprint,
            &app.view.machine_aliases,
        )
        .expect("report");
        assert_eq!(flow_view.report, expected);

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.flow.is_none());
        assert!(!app.should_quit);
    }

    #[test]
    fn swimlane_opens_cycles_and_closes() {
        let mut app = test_app();
        app.open_swimlane();
        let swimlane = app.view.swimlane.as_ref().expect("swimlane");
        assert_eq!(swimlane.group_by, SwimlaneGroup::Kind);

        app.handle_key(KeyCode::Char('g'), KeyModifiers::NONE);
        assert_eq!(
            app.view.swimlane.as_ref().expect("swimlane").group_by,
            SwimlaneGroup::Label
        );
        app.handle_key(KeyCode::Char('g'), KeyModifiers::NONE);
        assert_eq!(
            app.view.swimlane.as_ref().expect("swimlane").group_by,
            SwimlaneGroup::Agent
        );

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.swimlane.is_none());
        assert!(!app.should_quit);
    }

    #[test]
    fn the_swimlanes_show_what_the_filter_shows() {
        let mut app = test_app();
        for title in ["retry uploads", "Retry downloads", "retry never", "sign in"] {
            app.store
                .create_item(app.board.id, &sample_new_item(title), None)
                .expect("item");
        }
        app.store
            .archive_item(app.board.id, "S-3")
            .expect("archive");
        app.view.show_archived = true;
        app.reload();

        for (filter, named, keys, hidden) in [
            ("", "", &["S-1", "S-2", "S-4"][..], 0),
            // Only blanks filter nothing.
            (" ", "", &["S-1", "S-2", "S-4"], 0),
            ("retry ", "retry", &["S-1", "S-2"], 1),
            ("nomatch", "nomatch", &[], 3),
            // The lanes have no archived items, with or without the filter.
            ("never", "never", &[], 3),
        ] {
            app.view.filter = filter.to_string();
            app.handle_key(KeyCode::Char('W'), KeyModifiers::NONE);
            let swimlane = app.view.swimlane.as_ref().expect("swimlane");
            let mut shown: Vec<&str> = swimlane.items.iter().map(|it| it.key.as_str()).collect();
            shown.sort_unstable();
            assert_eq!(shown, keys, "{filter:?}");
            assert_eq!(swimlane.filter, named, "{filter:?}");
            assert_eq!(swimlane.hidden, hidden, "{filter:?}");
            app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
            assert_eq!(app.view.filter, filter, "closing it keeps the filter");
        }
    }

    #[test]
    fn writing_the_review_leaves_the_old_document_when_the_board_refuses_the_write() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", Some(dir.path()))
            .expect("board");
        let sprint = store
            .start_sprint(board.id, "s1", 7, Some("ship"))
            .expect("sprint");
        let old = dir.path().join("docs/review/s1.md");
        std::fs::create_dir_all(old.parent().unwrap()).expect("docs");
        std::fs::write(&old, b"old review\n").expect("old document");
        let mut app = App::for_board(store, board, Config::default());
        app.reload();

        app.handle_key(KeyCode::Char('I'), KeyModifiers::NONE);
        // The first `w` finds the old document and asks before replacing it.
        app.handle_key(KeyCode::Char('w'), KeyModifiers::NONE);
        assert!(
            app.view
                .sprint_review
                .as_ref()
                .and_then(|view| view.existing.as_deref())
                .is_some()
        );
        rusqlite::Connection::open(&path)
            .expect("database")
            .execute_batch(
                "CREATE TRIGGER refuse_held BEFORE UPDATE OF review_held_at ON sprint
                 BEGIN SELECT RAISE(ABORT, 'held refused'); END",
            )
            .expect("trigger");
        app.handle_key(KeyCode::Char('y'), KeyModifiers::NONE);

        assert_eq!(
            std::fs::read(&old).expect("old document"),
            b"old review\n",
            "the old document stays byte for byte"
        );
        let held = app.store.sprint_by_id(sprint.id).unwrap().unwrap();
        assert!(held.review_held_at.is_none());
        let view = app.view.sprint_review.as_ref().expect("review stays open");
        assert!(
            view.message
                .as_deref()
                .is_some_and(|message| message.contains("held refused")),
            "{:?}",
            view.message
        );
    }

    #[test]
    fn sprint_review_overlay_records_feedback_as_backlog_items() {
        let mut app = test_app();
        app.store
            .start_sprint(app.board.id, "s1", 7, Some("ship"))
            .expect("sprint");
        app.handle_key(KeyCode::Char('I'), KeyModifiers::NONE);
        assert!(app.view.sprint_review.is_some(), "overlay opens on I");

        app.handle_key(KeyCode::Char('a'), KeyModifiers::NONE);
        for character in "dark mode".chars() {
            app.handle_key(KeyCode::Char(character), KeyModifiers::NONE);
        }
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);

        let review = app.view.sprint_review.as_ref().expect("still open");
        assert_eq!(review.review.feedback.len(), 1);
        assert_eq!(review.review.feedback[0].title, "dark mode");
        let item = app
            .store
            .get_item(app.board.id, &review.review.feedback[0].key)
            .expect("get")
            .expect("item");
        assert_eq!(item.external_ref.as_deref(), Some("review:s1"));
        assert_eq!(item.sprint_id, None);

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.sprint_review.is_none());
    }

    #[test]
    fn feedback_that_fails_stays_in_the_input() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        store
            .start_sprint(board.id, "s1", 7, Some("ship"))
            .expect("sprint");
        let mut app = App::for_board(store, board, Config::default());
        app.reload();
        rusqlite::Connection::open(&path)
            .expect("database")
            .execute_batch(
                "CREATE TRIGGER refuse_feedback BEFORE INSERT ON item
                 WHEN NEW.external_ref LIKE 'review:%'
                 BEGIN SELECT RAISE(ABORT, 'feedback refused'); END",
            )
            .expect("trigger");

        app.handle_key(KeyCode::Char('I'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('a'), KeyModifiers::NONE);
        for character in "dark mode".chars() {
            app.handle_key(KeyCode::Char(character), KeyModifiers::NONE);
        }
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);

        let view = app.view.sprint_review.as_ref().expect("review");
        assert_eq!(view.feedback_input.as_deref(), Some("dark mode"));
        let message = view.message.as_ref().expect("the reason");
        assert!(
            message.to_string().contains("feedback refused"),
            "{message}"
        );
    }

    /// A file-backed board with the Sprint Review open and `product_goal` dropped, so
    /// that adding feedback works but rebuilding the review afterwards fails.
    fn review_app_with_broken_rebuild() -> (App, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("scrum.db");
        let mut store = Store::open(&path).expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", Some(dir.path()))
            .expect("board");
        store
            .start_sprint(board.id, "s1", 7, Some("ship"))
            .expect("sprint");
        let mut app = App::for_board(store, board, Config::default());
        app.reload();
        app.handle_key(KeyCode::Char('I'), KeyModifiers::NONE);
        assert!(app.view.sprint_review.is_some(), "review opens");
        rusqlite::Connection::open(&path)
            .expect("database")
            .execute_batch("DROP TABLE product_goal;")
            .expect("drop product_goal");
        (app, dir)
    }

    fn enter_feedback(app: &mut App, text: &str) {
        app.handle_key(KeyCode::Char('a'), KeyModifiers::NONE);
        for character in text.chars() {
            app.handle_key(KeyCode::Char(character), KeyModifiers::NONE);
        }
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
    }

    #[test]
    fn saved_feedback_and_a_failed_rebuild_are_both_shown() {
        let (mut app, _dir) = review_app_with_broken_rebuild();
        enter_feedback(&mut app, "dark mode");

        let view = app.view.sprint_review.as_ref().expect("review stays open");
        let message = view.message.as_deref().expect("a message");
        assert!(
            message.contains("added to the Product Backlog"),
            "{message}"
        );
        assert!(message.contains("refresh:"), "{message}");
        assert!(message.contains("product_goal"), "{message}");
        let item = app
            .store
            .get_item(app.board.id, "S-1")
            .expect("get")
            .expect("the feedback is saved");
        assert_eq!(item.title, "dark mode");
        assert_eq!(item.external_ref.as_deref(), Some("review:s1"));
        let visible = readable(&app, 120, 40);
        for expected in ["added to the Product Backlog", "refresh:", "product_goal"] {
            assert!(visible.contains(expected), "{expected}: {visible}");
        }
    }

    #[test]
    fn unsaved_feedback_and_a_failed_rebuild_are_both_shown() {
        let (mut app, dir) = review_app_with_broken_rebuild();
        rusqlite::Connection::open(dir.path().join("scrum.db"))
            .expect("database")
            .execute_batch(
                "CREATE TRIGGER refuse_feedback BEFORE INSERT ON item
                 WHEN NEW.external_ref LIKE 'review:%'
                 BEGIN SELECT RAISE(ABORT, 'feedback refused'); END",
            )
            .expect("trigger");
        enter_feedback(&mut app, "dark mode");

        let view = app.view.sprint_review.as_ref().expect("review stays open");
        assert_eq!(view.feedback_input.as_deref(), Some("dark mode"));
        let message = view.message.as_deref().expect("a message");
        assert!(message.contains("feedback refused"), "{message}");
        assert!(message.contains("refresh:"), "{message}");
        assert!(message.contains("product_goal"), "{message}");
        let visible = readable(&app, 120, 40);
        for expected in ["feedback refused", "refresh:", "product_goal"] {
            assert!(visible.contains(expected), "{expected}: {visible}");
        }
    }

    #[test]
    fn t_opens_a_standup_covering_review_work_and_blockers() {
        let mut app = test_app();
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();

        let reviewed = app
            .store
            .create_item(
                app.board.id,
                &sample_new_item("reviewed yesterday"),
                Some(sprint.id),
            )
            .unwrap();
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            app.store
                .move_item(app.board.id, &reviewed.key, status)
                .unwrap();
        }

        let working = app
            .store
            .create_item(
                app.board.id,
                &sample_new_item("working now"),
                Some(sprint.id),
            )
            .unwrap();
        app.store
            .move_item(app.board.id, &working.key, Status::Ready)
            .unwrap();
        app.store
            .move_item(app.board.id, &working.key, Status::InProgress)
            .unwrap();

        let blocked = app
            .store
            .create_item(app.board.id, &sample_new_item("stuck"), Some(sprint.id))
            .unwrap();
        app.store
            .move_item(app.board.id, &blocked.key, Status::Ready)
            .unwrap();
        app.store
            .move_item(app.board.id, &blocked.key, Status::InProgress)
            .unwrap();
        app.store
            .block_item(app.board.id, &blocked.key, Some("need API key"), None)
            .unwrap();

        app.handle_key(KeyCode::Char('t'), KeyModifiers::NONE);

        let standup = app.view.standup.as_ref().expect("standup open");
        assert_eq!(standup.report.yesterday[0].key, reviewed.key);
        assert_eq!(standup.report.today[0].key, working.key);
        assert_eq!(standup.report.blockers[0].key, blocked.key);
        // The impediment log adds how long the block has stood and why.
        let block = standup.report.blockers[0].note.as_ref().expect("a note");
        assert_eq!(
            block.text(Wording::ENGLISH),
            "blocked by human for 0h: need API key"
        );
        assert!(!app.view.status_is_error);
    }

    #[test]
    fn t_names_the_machine_of_an_item_that_another_machine_works_on() {
        let mut app = test_app();
        let sprint = app.store.start_sprint(app.board.id, "s1", 7, None).unwrap();
        let dispatched = crate::store::dispatched_to_mini(&mut app.store, &app.board);
        let item = app
            .store
            .set_item_sprint(app.board.id, &dispatched.key, Some(sprint.id))
            .unwrap();
        app.store
            .set_goal_item(app.board.id, &item.key, true)
            .unwrap();

        app.handle_key(KeyCode::Char('t'), KeyModifiers::NONE);

        let standup = app.view.standup.as_ref().expect("standup open");
        assert_eq!(standup.report.today[0].key, item.key);
        assert_eq!(standup.report.today[0].machine.as_deref(), Some("mini"));
        let goal = standup.report.sprint_goal.as_ref().expect("sprint goal");
        assert_eq!(goal.open[0].machine.as_deref(), Some("mini"));
        let markdown = crate::service::render_standup_markdown(&standup.report);
        assert!(
            markdown.contains(&format!("**{}** ready — In Progress (on mini)", item.key)),
            "{markdown}"
        );
    }

    #[test]
    fn standup_scrolls_and_closes() {
        let mut app = test_app();
        app.handle_key(KeyCode::Char('t'), KeyModifiers::NONE);
        assert!(app.view.standup.is_some());

        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('j'), KeyModifiers::NONE);
        app.handle_key(KeyCode::PageDown, KeyModifiers::NONE);
        assert_eq!(app.view.standup.as_ref().map(|s| s.scroll.get()), Some(9));

        app.handle_key(KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(app.view.standup.as_ref().map(|s| s.scroll.get()), Some(6));

        app.handle_key(KeyCode::Home, KeyModifiers::NONE);
        assert_eq!(app.view.standup.as_ref().map(|s| s.scroll.get()), Some(0));

        // Scrolling up cannot go negative.
        app.handle_key(KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(app.view.standup.as_ref().map(|s| s.scroll.get()), Some(0));

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.standup.is_none());
        assert_eq!(app.view.status, "standup closed");
    }

    #[test]
    fn standup_refresh_rebuilds_the_snapshot() {
        let mut app = test_app();
        app.handle_key(KeyCode::Char('t'), KeyModifiers::NONE);
        assert!(app.view.standup.as_ref().unwrap().report.today.is_empty());

        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("new work"), None)
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::Ready)
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::InProgress)
            .unwrap();

        app.handle_key(KeyCode::Char('r'), KeyModifiers::NONE);

        let standup = app.view.standup.as_ref().expect("standup open");
        assert_eq!(standup.report.today[0].key, item.key);
        assert_eq!(standup.message.as_deref(), Some("standup refreshed"));
    }

    #[test]
    fn standup_writes_markdown_to_the_repository() {
        let repo = tempfile::tempdir().unwrap();
        let mut app = test_app();
        app.board.repo_root = Some(repo.path().display().to_string());
        let item = app
            .store
            .create_item(app.board.id, &sample_new_item("ship it"), None)
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::Ready)
            .unwrap();
        app.store
            .move_item(app.board.id, &item.key, Status::InProgress)
            .unwrap();

        app.handle_key(KeyCode::Char('t'), KeyModifiers::NONE);
        app.view.standup.as_ref().unwrap().scroll.set(7);
        app.handle_key(KeyCode::Char('w'), KeyModifiers::NONE);
        assert_eq!(app.view.standup.as_ref().unwrap().scroll.get(), 0);

        let name = format!("standup-{}.md", ZonedDateTime::now().strftime("%Y-%m-%d"));
        let path = repo.path().join(name);
        let markdown = std::fs::read_to_string(&path).expect("standup markdown written");
        assert!(markdown.contains("# Standup"));
        assert!(markdown.contains("ship it"));
        let message = app
            .view
            .standup
            .as_ref()
            .and_then(|standup| standup.message.as_deref())
            .expect("write feedback");
        assert!(message.starts_with("wrote "), "message: {message}");
        assert!(message.contains("standup-"), "message: {message}");
    }

    #[test]
    fn a_failed_undo_is_shown_with_both_reasons_and_what_stays() {
        let dir = tempfile::tempdir().expect("dir");
        let db = dir.path().join("scrum.db");
        let mut store = Store::open(&db).expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", Some(dir.path()))
            .expect("board");
        let sprint = store
            .start_sprint(board.id, "s1", 7, Some("ship"))
            .expect("sprint");
        // Its place is a directory, so writing the document fails after the board changed.
        let document = dir.path().join("docs/review/s1.md");
        std::fs::create_dir_all(&document).expect("document directory");
        let mut app = App::for_board(store, board, Config::default());
        app.reload();
        app.handle_key(KeyCode::Char('I'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('w'), KeyModifiers::NONE);
        assert!(
            app.view
                .sprint_review
                .as_ref()
                .and_then(|view| view.existing.as_deref())
                .is_some(),
            "asks before replacing"
        );
        rusqlite::Connection::open(&db)
            .expect("database")
            .execute_batch(
                "CREATE TRIGGER refuse_undo BEFORE UPDATE OF review_held_at ON sprint
                 WHEN NEW.review_held_at IS NULL
                 BEGIN SELECT RAISE(ABORT, 'undo refused'); END",
            )
            .expect("trigger");
        app.handle_key(KeyCode::Char('y'), KeyModifiers::NONE);

        let view = app.view.sprint_review.as_ref().expect("review stays open");
        let message = view.message.as_deref().expect("why it failed");
        assert!(message.contains("write"), "{message}");
        assert!(message.contains("os error"), "{message}");
        assert!(message.contains("undo refused"), "{message}");
        assert!(message.contains("Sprint Review of sprint s1"), "{message}");
        assert!(message.contains("recorded as held"), "{message}");
        for width in [120, 160, 200] {
            let rows = shown_on(&app, ratatui::layout::Rect::new(0, 0, width, 40));
            let visible = rows
                .replace('│', " ")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            for expected in [
                "write",
                "os error",
                "undo refused",
                "Sprint Review of sprint s1",
                "recorded as held",
            ] {
                assert!(
                    visible.contains(expected),
                    "{width} columns, {expected}:\n{rows}"
                );
            }
        }
        let held = app.store.sprint_by_id(sprint.id).unwrap().unwrap();
        assert!(held.review_held_at.is_some());
        assert!(document.is_dir());
    }

    /// What the board shows, with borders and line breaks flattened for checking.
    fn readable(app: &App, width: u16, height: u16) -> String {
        shown_on(app, ratatui::layout::Rect::new(0, 0, width, height))
            .replace('│', " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn review_messages_stay_visible_when_the_overlay_was_scrolled_down() {
        let dir = tempfile::tempdir().expect("dir");
        let db = dir.path().join("scrum.db");
        let mut store = Store::open(&db).expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", Some(dir.path()))
            .expect("board");
        let sprint = store
            .start_sprint(board.id, "s1", 7, Some("ship"))
            .expect("sprint");
        for number in 1..=20 {
            store
                .create_item(
                    board.id,
                    &sample_new_item(&format!("unfinished item {number}")),
                    Some(sprint.id),
                )
                .expect("item");
        }
        let mut app = App::for_board(store, board, Config::default());
        app.reload();
        app.handle_key(KeyCode::Char('I'), KeyModifiers::NONE);
        assert!(app.view.sprint_review.is_some(), "review opens");
        let scroll_down = |app: &mut App| {
            for _ in 0..10 {
                app.handle_key(KeyCode::Down, KeyModifiers::NONE);
            }
            shown_on(app, ratatui::layout::Rect::new(0, 0, 120, 24));
            assert!(
                app.view.sprint_review.as_ref().unwrap().scroll.get() > 0,
                "the review scrolled down"
            );
        };

        // Writing the document successfully shows the confirmation at the top.
        scroll_down(&mut app);
        app.handle_key(KeyCode::Char('w'), KeyModifiers::NONE);
        assert_eq!(app.view.sprint_review.as_ref().unwrap().scroll.get(), 0);
        let written = readable(&app, 120, 24);
        assert!(written.contains("wrote docs/review/s1.md"), "{written}");

        // Refreshing after scrolling down shows its message as well.
        scroll_down(&mut app);
        app.handle_key(KeyCode::Char('r'), KeyModifiers::NONE);
        let refreshed = readable(&app, 120, 24);
        assert!(refreshed.contains("sprint review refreshed"), "{refreshed}");

        // Keeping the document that exists already.
        scroll_down(&mut app);
        app.handle_key(KeyCode::Char('w'), KeyModifiers::NONE);
        assert!(app.view.sprint_review.as_ref().unwrap().existing.is_some());
        app.handle_key(KeyCode::Char('k'), KeyModifiers::NONE);
        let kept = readable(&app, 120, 24);
        assert!(
            kept.contains("the document stays as it is and counts as held"),
            "{kept}"
        );
    }
}
