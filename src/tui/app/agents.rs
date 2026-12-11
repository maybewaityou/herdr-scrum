//! Starting agents on items in the background and collecting the results.

use std::sync::mpsc::TryRecvError;

use super::forms::{Dropdown, DropdownTarget, PromptForm, StartField, StartForm, StartMode};
use super::{App, SpawnKind, StartResult};
use crate::domain::Status;
use crate::herdr::Herdr;
use crate::service::{
    MoveOptions, ReviewOptions, StartOptions, StartOutcome, move_one, prompt_item,
    refresh_item_badges, request_review, start_item,
};
use crate::store::Store;
use crate::tui::ui;

impl App {
    /// Drain results from background starts and fold them into the board.
    pub fn poll_start_results(&mut self) {
        loop {
            match self.start_rx.try_recv() {
                Ok(result) => {
                    self.starting.remove(&result.key);
                    self.view.pending.remove(&result.key);
                    let warning_suffix = if result.warnings.is_empty() {
                        String::new()
                    } else {
                        format!(" · {}", result.warnings.join("; ").replace('\n', " "))
                    };
                    match result.outcome {
                        Ok(Some(outcome)) => {
                            let mut status = match result.kind {
                                SpawnKind::Start => {
                                    format!("started {} as {}", outcome.key, outcome.agent_name)
                                }
                                SpawnKind::Review => format!(
                                    "review started for {} as {}",
                                    outcome.key, outcome.agent_name
                                ),
                                SpawnKind::Finalize => format!(
                                    "finalize started for {} as {}",
                                    outcome.key, outcome.agent_name
                                ),
                            };
                            if let Some(error) = outcome.prompt_error {
                                status.push_str(&format!(" (prompt warning: {error})"));
                            }
                            if let Some(warning) = outcome.warning {
                                status.push_str(&format!(" · {warning}"));
                            }
                            status.push_str(&warning_suffix);
                            self.pending_status = Some(status);
                            self.pending_select = Some(outcome.key);
                            self.reload_requested = true;
                        }
                        Ok(None) => {
                            if let Ok(Some(item)) = self.store.get_item(self.board.id, &result.key)
                            {
                                refresh_item_badges(
                                    &Herdr::new(),
                                    &self.store,
                                    &item,
                                    self.config.workspace_mode(),
                                );
                            }
                            self.pending_status =
                                Some(format!("{} accepted as Done{warning_suffix}", result.key));
                            self.pending_select = Some(result.key);
                            self.reload_requested = true;
                        }
                        Err(error) => {
                            let prefix = match result.kind {
                                SpawnKind::Start => "start",
                                SpawnKind::Review => "review",
                                SpawnKind::Finalize => "finalize",
                            };
                            self.view.error(format!("{prefix}: {error}"));
                        }
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            }
        }
    }

    pub(super) fn open_start_form(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some((key, status)) = self
            .view
            .selected_item()
            .map(|item| (item.key.clone(), item.status))
        else {
            self.view.error(ui::tr("no item selected").to_string());
            return;
        };

        if status != Status::Ready {
            self.view.error(format!(
                "{key} is {}; move it to Ready first",
                ui::status_label(status)
            ));
            return;
        }

        let config = self.config.clone();
        let agent_kind = config
            .default_agent_kind
            .unwrap_or_else(|| "claude".to_string());
        self.view.start_form = Some(StartForm {
            item_key: key,
            agent_kind,
            dry_run: false,
            field: StartField::Agent,
            mode: StartMode::Start,
        });
    }

    /// Open the same agent form for an independent review. The item must be in
    /// Review, and a pending reviewer already owns the next finish call.
    pub(super) fn open_review_form(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some(item) = self.view.selected_item() else {
            self.view.error(ui::tr("no item selected").to_string());
            return;
        };
        let key = item.key.clone();
        if item.status != Status::Review {
            self.view.error(format!(
                "{key} is {}; only Review items can be reviewed",
                ui::status_label(item.status)
            ));
            return;
        }
        match self.store.current_review(item.id) {
            Ok(Some(review)) if review.is_pending() => {
                self.view.error(format!(
                    "{key} already has a pending review by {}; run `herdr-scrum item review cancel {key}` first",
                    review.reviewer_agent
                ));
                return;
            }
            Ok(_) => {}
            Err(error) => {
                self.view.error(format!("review: {error}"));
                return;
            }
        }
        match self.store.current_finalize(item.id) {
            Ok(Some(finalize)) if finalize.is_pending() => {
                self.view.error(format!(
                    "{key} has a pending finalize by {}; wait for it or cancel it first",
                    finalize.agent
                ));
                return;
            }
            Ok(_) => {}
            Err(error) => {
                self.view.error(format!("review: {error}"));
                return;
            }
        }

        let config = self.config.clone();
        let agent_kind = config.review_agent_kind();
        self.view.start_form = Some(StartForm {
            item_key: key,
            agent_kind,
            dry_run: false,
            field: StartField::Agent,
            mode: StartMode::Review,
        });
    }

    pub(super) fn open_agent_dropdown(&mut self) {
        let Some(form) = &self.view.start_form else {
            return;
        };
        let current = form.agent_index();
        self.view.dropdown = Some(Dropdown {
            target: DropdownTarget::AgentKind,
            title: "Agent",
            options: form.agent_options(),
            selected: current,
            current,
        });
    }

    pub(super) fn run_start(&mut self) {
        let Some(form) = self.view.start_form.clone() else {
            return;
        };
        let reviewing = form.mode == StartMode::Review;
        let verb = if reviewing { "review" } else { "start" };
        let agent_kind = form.agent_kind.trim().to_string();
        if agent_kind.is_empty() {
            self.view.error(format!("{verb}: agent kind is required"));
            return;
        }
        let Some(item) = self
            .store
            .get_item(self.board.id, &form.item_key)
            .ok()
            .flatten()
        else {
            self.view.error(format!("{verb}: item not found"));
            return;
        };

        let config = self.config.clone();
        let prompt_template = if reviewing {
            None
        } else {
            match config.start_prompt_template() {
                Ok(template) => template,
                Err(error) => {
                    self.view.error(format!("start: {error}"));
                    return;
                }
            }
        };
        let agent_args = config.agent_args_for(&agent_kind);
        let workspace_mode = config.workspace_mode();
        let start_options = StartOptions {
            agent_kind: agent_kind.clone(),
            agent_args: agent_args.clone(),
            dry_run: form.dry_run,
            workspace_mode,
            prompt_template,
            language: config.agent_language(),
            dod: config.dod_for(&self.board.slug).items.clone(),
        };
        let review_options = ReviewOptions {
            agent_kind,
            agent_args,
            dry_run: form.dry_run,
            workspace_mode,
            language: config.agent_language(),
            dod: config.dod_for(&self.board.slug).items.clone(),
        };

        if form.dry_run {
            self.view.start_form = None;
            let result = if reviewing {
                request_review(&mut self.store, &self.board, &item, &review_options)
            } else {
                start_item(&mut self.store, &self.board, &item, &start_options)
            };
            match result {
                Ok(outcome) => {
                    self.view.prompt_preview = Some(outcome.prompt);
                    match outcome.warning {
                        Some(warning) => {
                            self.view
                                .info(format!("dry run: prompt preview · {warning}"));
                        }
                        None => self.view.info("dry run: prompt preview".to_string()),
                    }
                }
                Err(error) => self.view.error(format!("{verb}: {error}")),
            }
            return;
        }

        if self.starting.contains_key(&item.key) {
            self.view.error(format!("{} is already starting", item.key));
            return;
        }

        // A real start waits for herdr to boot the agent (up to 30s). Close the
        // form now and run it on a worker so the board stays responsive and a
        // second Enter cannot start the same item twice. `pending` is set
        // immediately so the card shows the operation before SQLite changes.
        let kind = if reviewing {
            SpawnKind::Review
        } else {
            SpawnKind::Start
        };
        self.view.start_form = None;
        self.starting.insert(item.key.clone(), kind);
        self.view.pending.insert(item.key.clone(), kind);
        self.view.info(if reviewing {
            format!(
                "starting review for {} as {} (waiting for agent)…",
                item.key, review_options.agent_kind
            )
        } else {
            format!(
                "starting {} as {} (waiting for agent)…",
                item.key, start_options.agent_kind
            )
        });

        let tx = self.start_tx.clone();
        let key = item.key.clone();
        let board = self.board.clone();
        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<StartOutcome> {
                let mut store = Store::open_default()?;
                if reviewing {
                    request_review(&mut store, &board, &item, &review_options)
                } else {
                    start_item(&mut store, &board, &item, &start_options)
                }
            })();
            let _ = tx.send(StartResult {
                key,
                kind: if reviewing {
                    SpawnKind::Review
                } else {
                    SpawnKind::Start
                },
                outcome: result.map(Some).map_err(|error| format!("{error:#}")),
                warnings: Vec::new(),
            });
        });
    }

    /// Accept a Review item as Done.
    ///
    /// When `[finalize]` is configured, the worker starts a finalizer agent;
    /// otherwise it performs the ordinary move. `Ok(None)` from the worker
    /// means the move already happened without an agent.
    pub(super) fn spawn_done_flow(&mut self, key: String) {
        if self.guard_read_only() {
            return;
        }
        let Some(item) = self.store.get_item(self.board.id, &key).ok().flatten() else {
            self.view.error("done: item not found".to_string());
            return;
        };
        if item.status != Status::Review {
            self.view.error(format!(
                "{} is {}; Done can only be accepted from Review",
                key,
                ui::status_label(item.status)
            ));
            return;
        }
        if self.starting.contains_key(&key) {
            self.view.error(format!("{key} is already starting"));
            return;
        }

        // Show "finalizing…" on the card immediately; the DB round only
        // appears after herdr has created the tab and written the finalize row.
        self.starting.insert(key.clone(), SpawnKind::Finalize);
        self.view.pending.insert(key.clone(), SpawnKind::Finalize);
        self.view
            .info(format!("accepting {key} (merge/cleanup before Done)…"));

        let tx = self.start_tx.clone();
        let board = self.board.clone();
        let config = self.config.clone();
        std::thread::spawn(move || {
            // The move service runs the DoD gate (which may run slow checks)
            // and the finalize gate, so the whole accept stays off the UI
            // thread. `Ok(None)` means the item moved without an agent.
            let mut warnings = Vec::new();
            let result = (|| -> anyhow::Result<Option<StartOutcome>> {
                let mut store = Store::open_default()?;
                let outcome = move_one(
                    &mut store,
                    &board,
                    &config,
                    &key,
                    Status::Done,
                    MoveOptions::default(),
                )?;
                warnings = outcome.warnings;
                Ok(outcome.finalize_started)
            })();
            let _ = tx.send(StartResult {
                key: key.clone(),
                kind: SpawnKind::Finalize,
                outcome: result.map_err(|error| format!("{error:#}")),
                warnings,
            });
        });
    }

    pub(super) fn open_prompt_form(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some((key, agent)) = self
            .view
            .selected_item()
            .map(|item| (item.key.clone(), item.agent_name.clone()))
        else {
            self.view.error(ui::tr("no item selected").to_string());
            return;
        };

        if agent.is_none() {
            self.view.error(format!(
                "{key} has no linked agent; press s to start it or L to link one"
            ));
            return;
        }

        self.view.prompt_form = Some(PromptForm {
            item_key: key,
            text: String::new(),
        });
        self.view
            .info("prompt: type a message (Enter to send, Esc to cancel)".to_string());
    }

    pub(super) fn submit_prompt(&mut self) {
        let Some(form) = self.view.prompt_form.clone() else {
            return;
        };
        let board = self.board.clone();

        match prompt_item(&mut self.store, &board, &form.item_key, &form.text, None) {
            Ok(outcome) => {
                self.view.info(format!(
                    "sent {} chars to {} ({})",
                    outcome.chars, outcome.agent_name, outcome.key
                ));
                self.view.prompt_form = None;
                self.reload_requested = true;
            }
            Err(error) => self.view.error(format!("prompt: {error}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};

    use crate::tui::app::forms::{DropdownTarget, StartField, StartForm, StartMode};
    use crate::tui::app::test_support::*;
    use crate::tui::app::{SpawnKind, StartResult};

    #[test]
    fn prompt_requires_a_linked_agent() {
        let mut app = test_app();
        app.view = blocked_view();

        app.handle_key(KeyCode::Char('p'), KeyModifiers::NONE);

        assert!(app.view.prompt_form.is_none());
        assert!(app.view.status_is_error);
    }

    #[test]
    fn prompt_opens_for_a_linked_item_and_esc_cancels() {
        let mut app = test_app();
        app.view = blocked_view();
        app.view.items[0].agent_name = Some("scrum-s-7".to_string());

        app.handle_key(KeyCode::Char('p'), KeyModifiers::NONE);
        let form = app.view.prompt_form.as_ref().expect("prompt form");
        assert_eq!(form.item_key, "S-7");
        assert!(form.text.is_empty());

        app.handle_key(KeyCode::Char('h'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('i'), KeyModifiers::NONE);
        assert_eq!(app.view.prompt_form.as_ref().unwrap().text, "hi");

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.prompt_form.is_none());
        assert!(!app.should_quit);
    }

    #[test]
    fn polls_a_finished_background_start() {
        let mut app = test_app();
        app.starting.insert("S-1".to_string(), SpawnKind::Start);
        app.start_tx
            .send(StartResult {
                key: "S-1".to_string(),
                kind: SpawnKind::Start,
                outcome: Ok(Some(outcome("S-1"))),
                warnings: Vec::new(),
            })
            .unwrap();

        app.poll_start_results();

        assert!(app.starting.is_empty());
        assert_eq!(app.pending_select.as_deref(), Some("S-1"));
        assert!(app.reload_requested);
        assert_eq!(
            app.pending_status.as_deref(),
            Some("started S-1 as scrum-s-1")
        );
    }

    #[test]
    fn polls_a_finished_background_review() {
        let mut app = test_app();
        app.starting.insert("S-1".to_string(), SpawnKind::Start);
        app.start_tx
            .send(StartResult {
                key: "S-1".to_string(),
                kind: SpawnKind::Review,
                outcome: Ok(Some(outcome("S-1"))),
                warnings: Vec::new(),
            })
            .unwrap();

        app.poll_start_results();

        assert_eq!(
            app.pending_status.as_deref(),
            Some("review started for S-1 as scrum-s-1")
        );
    }

    #[test]
    fn polls_a_finalize_that_completed_without_an_agent() {
        let mut app = test_app();
        app.starting.insert("S-1".to_string(), SpawnKind::Start);
        app.start_tx
            .send(StartResult {
                key: "S-1".to_string(),
                kind: SpawnKind::Finalize,
                outcome: Ok(None),
                warnings: Vec::new(),
            })
            .unwrap();

        app.poll_start_results();

        assert!(app.starting.is_empty());
        assert!(app.reload_requested);
        assert_eq!(app.pending_select.as_deref(), Some("S-1"));
        assert_eq!(app.pending_status.as_deref(), Some("S-1 accepted as Done"));
    }

    #[test]
    fn polls_a_failed_background_start() {
        let mut app = test_app();
        app.starting.insert("S-1".to_string(), SpawnKind::Start);
        app.start_tx
            .send(StartResult {
                key: "S-1".to_string(),
                kind: SpawnKind::Start,
                outcome: Err("herdr timed out".to_string()),
                warnings: Vec::new(),
            })
            .unwrap();

        app.poll_start_results();

        assert!(app.starting.is_empty());
        assert_eq!(app.view.status, "start: herdr timed out");
        assert!(!app.reload_requested);
    }

    #[test]
    fn start_form_picks_the_agent_from_a_dropdown() {
        let mut app = test_app();
        app.view.start_form = Some(StartForm {
            item_key: "S-1".to_string(),
            agent_kind: "claude".to_string(),
            dry_run: false,
            field: StartField::Agent,
            mode: StartMode::Start,
        });

        // Enter on the Agent field opens the picker at the current kind.
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        let dropdown = app.view.dropdown.as_ref().expect("dropdown open");
        assert_eq!(dropdown.target, DropdownTarget::AgentKind);
        assert_eq!(dropdown.options[dropdown.selected], "claude");

        // Move to codex and confirm.
        let codex = dropdown
            .options
            .iter()
            .position(|option| option == "codex")
            .expect("codex option");
        app.view.dropdown.as_mut().unwrap().selected = codex;
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);

        assert!(app.view.dropdown.is_none());
        assert_eq!(
            app.view.start_form.as_ref().expect("form").agent_kind,
            "codex"
        );
    }
}
