//! Returning the selected Review item for Rework.

use super::agents::shortened;
use super::drafts::{self, FormDraft};
use super::forms::{ReworkField, ReworkForm, TextEditRequest, TextTarget};
use super::{App, FormField, Modal, SpawnKind, WorkerUpdate};
use crate::domain::ReworkBy;
use crate::service::{
    ReworkOutcome, StartOptions, rework_item, rework_recipient, suggested_reason,
};
use crate::store::{NewRework, Store};
use crate::tui::ui::{self, StatusText, status_text};

/// A reason that was sent off. It comes back into the form if the Rework
/// fails, so that nobody has to write it twice.
pub(super) struct ReworkDraft {
    /// What the form suggested. A later verdict makes the draft outdated.
    suggestion: String,
    text: String,
}

impl App {
    /// Ask for the reason, starting from what the Reviewer or the failed merge
    /// had to say.
    pub(super) fn open_rework_form(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some(item) = self.view.selected_item().cloned() else {
            self.view.error(status_text!("no item selected"));
            return;
        };
        if self.guard_busy(&item.key) {
            return;
        }
        // Find out now that the agent waits for an answer, not after the human
        // wrote the reason.
        let recipient = if self.is_joined() {
            self.rework_recipient_elsewhere(&item)
        } else {
            rework_recipient(&mut self.store, &self.board, &self.config, &item, false)
        };
        let recipient = match recipient {
            Ok(recipient) => recipient,
            Err(error) => {
                let why = shortened(&self.explain(&error));
                self.view.error(StatusText::verbatim(why));
                return;
            }
        };
        let language = self.config.agent_language();
        let suggestion = match suggested_reason(&self.store, &item, &language) {
            Ok(suggestion) => suggestion.unwrap_or_default(),
            Err(error) => {
                self.view
                    .error(status_text!("rework: {}", format_args!("{error:#}")));
                return;
            }
        };
        let text = match self.rework_drafts.get(&item.key) {
            Some(draft) if draft.suggestion == suggestion => draft.text.clone(),
            _ => suggestion.clone(),
        };
        let mut form = ReworkForm::new(item.key, suggestion, text, recipient);
        if let Some(FormDraft::Rework {
            item_key,
            text: saved,
        }) = self.saved_draft(&drafts::rework_key(&form.item_key))
            && item_key == form.item_key
        {
            // `opened_with` stays the text without a draft, so the restored one
            // is kept until the human changes it back to that.
            form.text = saved;
        }
        self.view.rework_form = Some(form);
        self.view.clear_form_problem(Modal::ReworkForm);
        self.long_text_request = None;
        self.view
            .info(status_text!("rework: check the reason, then send it"));
    }

    pub(super) fn request_rework_text(&mut self) {
        if let Some(form) = &self.view.rework_form {
            self.long_text_request = Some(TextEditRequest {
                target: TextTarget::Rework,
                initial: form.text.clone(),
            });
        }
    }

    pub(super) fn submit_rework(&mut self) {
        self.view.clear_form_problem(Modal::ReworkForm);
        let Some(form) = &mut self.view.rework_form else {
            return;
        };
        if form.text.trim().is_empty() {
            self.form_failed(
                Modal::ReworkForm,
                status_text!("rework: a reason is required"),
                Some(FormField::Rework(ReworkField::Reason)),
            );
            return;
        }
        if self.joined.is_some() {
            let form = form.clone();
            self.submit_rework_elsewhere(&form);
            return;
        }
        let key = form.item_key.clone();
        if self.guard_busy(&key) {
            return;
        }
        let Some(form) = self.view.rework_form.take() else {
            return;
        };
        self.rework_drafts.insert(
            key.clone(),
            ReworkDraft {
                suggestion: form.suggestion,
                text: form.text.clone(),
            },
        );
        self.discard_draft(&drafts::rework_key(&key));

        // A new agent can take minutes to prepare and boot, see `run_start`.
        self.starting.insert(key.clone(), SpawnKind::Rework);
        self.view
            .pending
            .insert(key.clone(), SpawnKind::Rework.into());
        self.view
            .info(status_text!("returning {} for rework…", key));

        let tx = self.start_tx.clone();
        let board = self.board.clone();
        let config = self.config.clone();
        let keymap = self.view.keymap.clone();
        let aliases = self.view.machine_aliases.clone();
        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<ReworkOutcome> {
                let mut store = Store::open_default()?;
                let options = StartOptions::from_config(&config, &board, None)?;
                let rework = NewRework {
                    commit: None,
                    unmerged_base: None,
                    by: ReworkBy::Human,
                    kind: Some(crate::domain::ReworkKind::Human),
                    agent_kind: None,
                    reason: &form.text,
                };
                rework_item(
                    &mut store,
                    &board,
                    &config,
                    &key,
                    rework,
                    &options,
                    &mut |step| {
                        let key = key.clone();
                        let _ = tx.send(WorkerUpdate::Preparing { key, step });
                    },
                )
            })();
            let result = result
                .map(Box::new)
                .map_err(|error| ui::explain_elsewhere(&aliases, &error, &keymap));
            let _ = tx.send(WorkerUpdate::Reworked { key, result });
        });
    }

    /// Show how a Rework went.
    pub(super) fn finish_rework(
        &mut self,
        key: String,
        result: Result<Box<ReworkOutcome>, String>,
    ) {
        self.starting.remove(&key);
        self.view.pending.remove(&key);
        self.reload_requested = true;
        match result {
            Ok(outcome) => {
                self.rework_drafts.remove(&key);
                // Ctrl-Z would otherwise undo a move from before the Rework
                // and take the item away from its agent.
                if self.last_move.as_ref().is_some_and(|undo| undo.key == key) {
                    self.last_move = None;
                }
                let agent = &outcome.agent;
                let mut status = if let Some(from) = &outcome.handed_over_from {
                    let shown = self.view.display_name(from);
                    status_text!(
                        "{} is Ready again and first in the start queue: {} is away, so another \
                         machine goes on with it",
                        key,
                        shown
                    )
                } else if let Some(machine) = &outcome.machine {
                    let shown = self.view.display_name(machine);
                    status_text!("{} is back In Progress; {} goes on with it", key, shown)
                } else if outcome.started.is_some() {
                    status_text!(
                        "{} is back In Progress; started {} with the reason",
                        key,
                        agent
                    )
                } else {
                    status_text!("{} is back In Progress; sent the reason to {}", key, agent)
                };
                for warning in &outcome.warnings {
                    let warning = ui::translate_in(&self.view, warning);
                    status.push(StatusText::verbatim(shortened(&warning)));
                }
                if let Some(started) = &outcome.started {
                    status.push_left_open(&started.left_open);
                }
                self.report(status, false);
                self.pending_select = Some(key);
            }
            Err(error) => {
                self.report(status_text!("rework {}: {}", key, shortened(&error)), true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};

    use super::*;
    use crate::domain::{Message, ReviewVerdict, Status, StopCause};
    use crate::service::Recipient;
    use crate::store::{EntryVerdicts, FirstStep, NewReview, NextStep};
    use crate::tui::app::item_moves::UndoMove;
    use crate::tui::app::test_support::*;

    /// S-1 is in Review and has no agent, so nothing here asks Herdr.
    fn app_in_review() -> App {
        let mut app = test_app();
        app.store
            .create_item(app.board.id, &sample_new_item("work"), None)
            .expect("item");
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            app.store
                .move_item(app.board.id, "S-1", status)
                .expect("move");
        }
        load_all_items(&mut app);
        app.select_item("S-1");
        app
    }

    fn reject(app: &mut App, note: &str) {
        let board = app.board.id;
        app.store
            .start_review(NewReview {
                auto_review: None,
                board_id: board,
                key: "S-1",
                reviewer_agent: "review-demo-s-1",
                agent_kind: "claude",
                instead_of: None,
                reviewer_pane: None,
                reviewer_workspace: None,
                reviewer_tab: None,
                token: "t",
                base_ref: None,
                head_ref: None,
                commit: None,
                settled: &[],
            })
            .expect("start review");
        let verdict = ReviewVerdict::Rejected;
        app.store
            .finish_review(
                board,
                "S-1",
                verdict,
                Some(note),
                "t",
                false,
                EntryVerdicts::default(),
            )
            .expect("reject");
    }

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(code, KeyModifiers::NONE);
    }

    fn text(app: &App) -> &str {
        &app.view.rework_form.as_ref().expect("rework form").text
    }

    #[test]
    fn w_opens_the_opinion_of_the_reviewer_for_editing() {
        let mut app = app_in_review();
        reject(&mut app, "The retry has no test.");

        press(&mut app, KeyCode::Char('w'));
        assert_eq!(text(&app), "The retry has no test.");
        let form = app.view.rework_form.as_ref().unwrap();
        assert_eq!(form.recipient, Recipient::New, "nobody is linked");

        press(&mut app, KeyCode::Backspace);
        for character in "!w".chars() {
            press(&mut app, KeyCode::Char(character));
        }
        assert_eq!(text(&app), "The retry has no test!w");

        // Enter opens the whole text in the editor.
        press(&mut app, KeyCode::Enter);
        let request = app.take_long_text_request().expect("editor");
        assert_eq!(request.initial, "The retry has no test!w");
        app.apply_long_text(request.target, edited("line one\nline two"));
        assert_eq!(text(&app), "line one\nline two");

        press(&mut app, KeyCode::Esc);
        assert_eq!(text(&app), "line one\nline two");
        press(&mut app, KeyCode::Esc);
        assert!(app.view.rework_form.is_none());
        let item = app.store.get_item(app.board.id, "S-1").unwrap().unwrap();
        assert_eq!(item.status, Status::Review);
    }

    #[test]
    fn a_reviewer_that_stopped_without_a_verdict_is_in_nobodys_way() {
        let mut app = app_in_review();
        let board = app.board.id;
        let item = app.store.get_item(board, "S-1").unwrap().unwrap();
        let asking = FirstStep::Asking;
        let review = app.store.start_auto_review(item.id, None, asking).unwrap();
        let round = app
            .store
            .start_review(NewReview {
                auto_review: Some(review.id),
                board_id: board,
                key: "S-1",
                reviewer_agent: "review-demo-s-1",
                agent_kind: "claude",
                instead_of: None,
                reviewer_pane: None,
                reviewer_workspace: None,
                reviewer_tab: None,
                token: "t",
                base_ref: None,
                head_ref: None,
                commit: None,
                settled: &[],
            })
            .expect("start review");
        press(&mut app, KeyCode::Char('w'));
        assert!(app.view.rework_form.is_none());
        assert_eq!(
            app.view.status,
            "S-1 is being reviewed by review-demo-s-1; wait for the verdict, \
             or press v to cancel the review"
        );
        press(&mut app, KeyCode::Char('v'));
        assert!(app.view.start_form.is_none() && app.view.round_dialog.is_some());
        press(&mut app, KeyCode::Esc);

        let next = NextStep::Stopped {
            cause: StopCause::NoVerdict,
            note: Some("review-demo-s-1"),
        };
        assert!(app.store.step_auto_review(&review, next, false).unwrap());
        press(&mut app, KeyCode::Char('w'));
        assert!(app.view.rework_form.is_some(), "{}", app.view.status);
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('v'));
        assert!(app.view.start_form.is_some(), "{}", app.view.status);
        press(&mut app, KeyCode::Esc);
        let round = app.store.review_by_id(round.id).unwrap().unwrap();
        assert!(round.is_pending(), "nothing was sent off");
    }

    #[test]
    fn an_empty_reason_is_not_sent() {
        let mut app = app_in_review();
        press(&mut app, KeyCode::Char('w'));
        press(&mut app, KeyCode::Tab);
        let field = |app: &App| app.view.rework_form.as_ref().map(|form| form.field);
        assert_eq!(field(&app), Some(ReworkField::Send));

        press(&mut app, KeyCode::Enter);

        assert_eq!(field(&app), Some(ReworkField::Reason));
        assert!(app.view.status_is_error, "{}", app.view.status);
        assert!(app.starting.is_empty());
    }

    #[test]
    fn only_a_review_item_that_is_not_busy_can_be_returned() {
        let mut app = app_in_review();
        app.starting.insert("S-1".to_string(), SpawnKind::Finalize);
        press(&mut app, KeyCode::Char('w'));
        assert!(app.view.rework_form.is_none());
        assert_eq!(app.view.status, "S-1: finalizing…");

        app.starting.clear();
        app.store
            .move_item(app.board.id, "S-1", Status::InProgress)
            .expect("move");
        load_all_items(&mut app);
        app.select_item("S-1");
        press(&mut app, KeyCode::Char('w'));
        assert!(app.view.rework_form.is_none());
        assert!(
            app.view.status.contains("S-1 is In Progress"),
            "{}",
            app.view.status
        );
    }

    /// What `submit_rework` leaves behind, without its worker.
    fn sent_off(app: &mut App, suggestion: &str, text: &str) {
        app.starting.insert("S-1".to_string(), SpawnKind::Rework);
        app.view
            .pending
            .insert("S-1".to_string(), SpawnKind::Rework.into());
        let draft = ReworkDraft {
            suggestion: suggestion.to_string(),
            text: text.to_string(),
        };
        app.rework_drafts.insert("S-1".to_string(), draft);
    }

    fn finish(app: &mut App, result: Result<Box<ReworkOutcome>, String>) {
        let key = "S-1".to_string();
        app.start_tx
            .send(WorkerUpdate::Reworked { key, result })
            .unwrap();
        app.poll_start_results();
    }

    #[test]
    fn a_failed_rework_keeps_what_was_written() {
        let mut app = app_in_review();
        reject(&mut app, "no tests");
        sent_off(&mut app, "no tests", "no tests for the retry");

        finish(&mut app, Err("herdr timed out".to_string()));

        assert!(app.starting.is_empty() && app.view.pending.is_empty());
        assert!(app.view.status_is_error && app.reload_requested);
        assert_eq!(app.view.status, "rework S-1: herdr timed out");
        press(&mut app, KeyCode::Char('w'));
        assert_eq!(text(&app), "no tests for the retry");
        press(&mut app, KeyCode::Esc);

        // A new verdict is about other work.
        reject(&mut app, "still no docs");
        press(&mut app, KeyCode::Char('w'));
        assert_eq!(text(&app), "still no docs");
    }

    #[test]
    fn a_finished_rework_names_the_agent_and_drops_the_draft() {
        let mut app = app_in_review();
        for (started, message) in [
            (None, "S-1 is back In Progress; sent the reason to agent-1"),
            (
                Some(outcome("S-1")),
                "S-1 is back In Progress; started agent-1 with the reason",
            ),
        ] {
            sent_off(&mut app, "", "no tests");
            app.last_move = Some(UndoMove {
                key: "S-1".to_string(),
                from: Status::Ready,
                to: Status::InProgress,
            });
            let item = app.store.get_item(app.board.id, "S-1").unwrap().unwrap();
            finish(
                &mut app,
                Ok(Box::new(ReworkOutcome {
                    machine: None,
                    handed_over_from: None,
                    item,
                    agent: "agent-1".to_string(),
                    started,
                    warnings: vec![Message::verbatim("2 items are In Progress")],
                })),
            );

            assert_eq!(
                app.view.status.to_string(),
                format!("{message} · 2 items are In Progress")
            );
            assert!(!app.view.status_is_error);
            assert_eq!(app.pending_select.take().as_deref(), Some("S-1"));
            assert!(app.rework_drafts.is_empty() && app.starting.is_empty());
            assert!(app.last_move.is_none(), "nothing left to undo");
        }
    }
}
