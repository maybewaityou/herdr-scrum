//! Report overlays: item detail, burndown, CFD, swimlanes, standup and
//! the Sprint Review.

use jiff::{SignedDuration, Timestamp, ZonedDateTime};

use super::App;
use super::view::{
    BurndownView, CfdView, ItemDetailView, SprintReviewView, StandupView, SwimlaneGroup,
    SwimlaneView,
};
use crate::domain::{Completion, ScrumEvent, Sprint};
use crate::service::increment::{
    SprintReview, add_feedback, build_sprint_review, render_sprint_review_markdown, review_doc_path,
};
use crate::service::sprint_events::{DocumentOutcome, write_document};
use crate::service::{attach_sprint_goal, build_standup_report, render_standup_markdown};
use crate::store::{ItemFilter, SprintFilter, StoreError};
use crate::tui::ui;

impl App {
    pub(super) fn open_burndown(&mut self) {
        let sprint = match self.store.current_sprint(self.board.id) {
            Ok(Some(sprint)) => sprint,
            Ok(None) => match self.store.last_closed_sprint(self.board.id) {
                Ok(Some(sprint)) => sprint,
                Ok(None) => {
                    self.view
                        .error(ui::tr("no active or closed sprint").to_string());
                    return;
                }
                Err(error) => {
                    self.view.error(format!("burndown: {error}"));
                    return;
                }
            },
            Err(error) => {
                self.view.error(format!("burndown: {error}"));
                return;
            }
        };

        match self.store.list_snapshots(sprint.id) {
            Ok(snapshots) => {
                self.view.burndown = Some(BurndownView { sprint, snapshots });
                self.view.info("burndown: Esc close".to_string());
            }
            Err(error) => self.view.error(format!("burndown: {error}")),
        }
    }

    pub(super) fn open_cfd(&mut self) {
        let sprint = match self.store.current_sprint(self.board.id) {
            Ok(Some(sprint)) => sprint,
            Ok(None) => match self.store.last_closed_sprint(self.board.id) {
                Ok(Some(sprint)) => sprint,
                Ok(None) => {
                    self.view
                        .error(ui::tr("no active or closed sprint").to_string());
                    return;
                }
                Err(error) => {
                    self.view.error(format!("cfd: {error}"));
                    return;
                }
            },
            Err(error) => {
                self.view.error(format!("cfd: {error}"));
                return;
            }
        };

        match self.store.cfd_points(&sprint, ZonedDateTime::now().date()) {
            Ok(points) => {
                self.view.cfd = Some(CfdView { sprint, points });
                self.view.info("cfd: Esc close".to_string());
            }
            Err(error) => self.view.error(format!("cfd: {error}")),
        }
    }

    pub(super) fn open_swimlane(&mut self) {
        self.view.swimlane = Some(SwimlaneView {
            items: self.view.items.clone(),
            group_by: SwimlaneGroup::Kind,
        });
        self.view.info("swimlane: g group · Esc close".to_string());
    }

    pub(super) fn open_standup(&mut self) {
        match self.standup_snapshot() {
            Ok(standup) => {
                self.view.standup = Some(standup);
                self.view
                    .info("standup: ↑/↓ scroll · r refresh · w write · Esc close".to_string());
            }
            Err(error) => self.view.error(format!("standup: {error}")),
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
        let now = Timestamp::now();
        let mut report = build_standup_report(
            &items,
            &events,
            &self.view.agent_status,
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
        );
        Ok(StandupView {
            report,
            scroll: 0,
            message: None,
        })
    }

    pub(super) fn refresh_standup(&mut self) {
        match self.standup_snapshot() {
            Ok(mut standup) => {
                standup.message = Some("standup refreshed".to_string());
                self.view.standup = Some(standup);
            }
            Err(error) => {
                if let Some(standup) = &mut self.view.standup {
                    standup.message = Some(format!("refresh: {error}"));
                }
            }
        }
    }

    pub(super) fn scroll_standup(&mut self, delta: i32) {
        if let Some(standup) = &mut self.view.standup {
            let next = i32::from(standup.scroll) + delta;
            standup.scroll = next.clamp(0, i32::from(u16::MAX)) as u16;
        }
    }

    /// Snapshot the selected item (plus its events) into the detail overlay.
    /// Rendering clamps the scroll offset, so End can simply ask for u16::MAX.
    pub(super) fn open_item_detail(&mut self) {
        let Some(item) = self.view.selected_item().cloned() else {
            self.view.error(ui::tr("no item selected").to_string());
            return;
        };
        if let Err(error) = self.ensure_selected_events() {
            self.view.error(format!("events: {error}"));
        }
        let events = self.view.events.get(&item.id).cloned().unwrap_or_default();
        let stamp = self.detail_stamp_for(item.id);
        self.view.item_detail = Some(ItemDetailView {
            item,
            events,
            scroll: 0,
        });
        self.detail_stamp = Some(stamp);
        self.view
            .info("details: ↑/↓ scroll · Esc close".to_string());
    }

    pub(super) fn scroll_item_detail(&mut self, delta: i32) {
        if let Some(detail) = &mut self.view.item_detail {
            let next = i32::from(detail.scroll) + delta;
            detail.scroll = next.clamp(0, i32::from(u16::MAX)) as u16;
        }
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
                    finalize.state.as_str(),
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
            .map(|round| format!("{}:{}", round.id, round.state.as_str()))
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
                self.view.error(format!("{key} is no longer available"));
                return;
            }
            Err(error) => {
                self.view.error(format!("refresh: {error}"));
                return;
            }
        };
        let events = match self.store.events_for_item(item.id) {
            Ok(events) => events,
            Err(error) => {
                self.view.error(format!("refresh: {error}"));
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
            self.view.info("details refreshed".to_string());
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
                self.view.sprint_review = Some(SprintReviewView {
                    review,
                    scroll: 0,
                    feedback_input: None,
                    existing: None,
                    retro_next,
                    message: None,
                });
                self.view.info(
                    "sprint review: ↑/↓ scroll · a add feedback · w write · Esc close".to_string(),
                );
            }
            Err(error) => self.view.error(format!("sprint review: {error:#}")),
        }
    }

    pub(super) fn add_review_feedback(&mut self, text: &str) {
        let Some(view) = &self.view.sprint_review else {
            return;
        };
        let sprint = &view.review.sprint;
        let result = add_feedback(&mut self.store, &self.board, sprint, text);
        let message = match result {
            Ok(item) => {
                self.reload_requested = true;
                format!("{} added to the Product Backlog", item.key)
            }
            Err(error) => format!("feedback: {error:#}"),
        };
        self.refresh_sprint_review(Some(message));
    }

    pub(super) fn refresh_sprint_review(&mut self, message: Option<String>) {
        let Some(view) = &self.view.sprint_review else {
            return;
        };
        let snapshot = self.sprint_review_snapshot(&view.review.sprint);
        if let Some(view) = &mut self.view.sprint_review {
            match snapshot {
                Ok(review) => {
                    view.review = review;
                    view.message = message.or_else(|| Some("sprint review refreshed".to_string()));
                }
                Err(error) => view.message = Some(format!("refresh: {error:#}")),
            }
        }
    }

    pub(super) fn write_sprint_review(&mut self, overwrite: bool) {
        let Some(view) = &mut self.view.sprint_review else {
            return;
        };
        let review = &view.review;
        let Some(path) = review_doc_path(&self.board, &review.sprint) else {
            view.message =
                Some(ui::tr("not written: the board has no repository root").to_string());
            return;
        };
        let outcome = write_document(
            &mut self.store,
            &review.sprint,
            ScrumEvent::SprintReview,
            &path,
            overwrite,
            |_| Ok(render_sprint_review_markdown(review)),
        );
        let shown = self.shown_path(&path);
        match outcome {
            Ok(DocumentOutcome::Written) => {
                let message = ui::fill("wrote {}", std::slice::from_ref(&shown));
                self.after_sprint_review(message, Some(shown));
            }
            Ok(DocumentOutcome::Kept) => {
                if let Some(view) = &mut self.view.sprint_review {
                    view.existing = Some(shown);
                }
            }
            Err(error) => {
                if let Some(view) = &mut self.view.sprint_review {
                    view.message = Some(format!("write: {error:#}"));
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
                let message = ui::tr("the document stays as it is and counts as held");
                self.after_sprint_review(message.to_string(), None);
            }
            Err(error) => view.message = Some(format!("write: {error}")),
        }
    }

    /// The Sprint Review was held. After the end of a sprint the Retrospective
    /// is next; otherwise the overlay stays open.
    fn after_sprint_review(&mut self, message: String, wrote: Option<String>) {
        match &mut self.view.sprint_review {
            Some(view) if !view.retro_next => view.message = Some(message),
            _ => self.finish_sprint_review(message, wrote),
        }
    }

    /// Close the overlay, and go on to the Retrospective if that is next.
    pub(super) fn finish_sprint_review(&mut self, message: String, wrote: Option<String>) {
        if let Some(view) = self.view.sprint_review.take() {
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
            Ok(()) => format!("wrote {}", path.display()),
            Err(error) => format!("write: {error}"),
        };
        if let Some(standup) = &mut self.view.standup {
            standup.message = Some(message);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use crossterm::event::{KeyCode, KeyModifiers};
    use jiff::ZonedDateTime;

    use crate::domain::Status;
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
        assert_eq!(detail.scroll, 0);

        // Scrolling is clamped at zero and does not mutate the board.
        app.handle_key(KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(app.view.item_detail.as_ref().unwrap().scroll, 0);
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        app.handle_key(KeyCode::PageDown, KeyModifiers::NONE);
        assert_eq!(app.view.item_detail.as_ref().unwrap().scroll, 11);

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
            scroll: 11,
        });

        // A background task finishes while the overlay is open.
        app.store
            .move_item(app.board.id, &item.key, Status::Ready)
            .expect("move");

        app.handle_key(KeyCode::Char('r'), KeyModifiers::NONE);

        let detail = app.view.item_detail.as_ref().expect("detail stays open");
        assert_eq!(detail.item.status, Status::Ready);
        assert_eq!(detail.events.len(), 2, "move event is picked up");
        assert_eq!(detail.scroll, 11, "the scroll offset is preserved");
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
            scroll: 0,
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
            scroll: 0,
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
        assert_eq!(
            standup.report.blockers[0].note.as_deref(),
            Some("blocked by human for 0h: need API key")
        );
        assert!(!app.view.status_is_error);
    }

    #[test]
    fn standup_scrolls_and_closes() {
        let mut app = test_app();
        app.handle_key(KeyCode::Char('t'), KeyModifiers::NONE);
        assert!(app.view.standup.is_some());

        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('j'), KeyModifiers::NONE);
        app.handle_key(KeyCode::PageDown, KeyModifiers::NONE);
        assert_eq!(app.view.standup.as_ref().map(|s| s.scroll), Some(9));

        app.handle_key(KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(app.view.standup.as_ref().map(|s| s.scroll), Some(6));

        app.handle_key(KeyCode::Home, KeyModifiers::NONE);
        assert_eq!(app.view.standup.as_ref().map(|s| s.scroll), Some(0));

        // Scrolling up cannot go negative.
        app.handle_key(KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(app.view.standup.as_ref().map(|s| s.scroll), Some(0));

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
        app.handle_key(KeyCode::Char('w'), KeyModifiers::NONE);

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
}
