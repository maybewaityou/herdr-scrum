//! Starting agents on items and sending them messages in the background, and
//! collecting the results.

use std::sync::mpsc::TryRecvError;
use std::time::Instant;

use super::forms::{Dropdown, DropdownTarget, PromptForm, StartField, StartForm, StartMode};
use super::view::PromptPreview;
use super::{App, Keymap, SpawnKind, StartResult, WorkerUpdate};
use crate::domain::{Item, Status};
use crate::herdr::Herdr;
use crate::service::{
    LeftOpen, MoveOptions, MoveOutcome, PreparationStep, PromptNotRecorded, PromptOutcome,
    ReviewOptions, StartOptions, StartOutcome, StartUpdate, move_one, prompt_item,
    refresh_item_badges, request_review, start_item, start_items, startable_items,
};
use crate::store::{Store, StoreError};
use crate::tui::ui::{self, StatusText, status_text};

/// What a group of simultaneous starts came to.
///
/// They finish one after another, and the status line holds one message, so
/// showing each result would hide a failure behind the next success.
#[derive(Debug, Default)]
pub(super) struct StartReport {
    /// Item key and agent name.
    started: Vec<(String, String)>,
    notes: Vec<StatusText>,
    left_open: LeftOpen,
    errors: Vec<StatusText>,
}

impl StartReport {
    fn add(&mut self, key: String, outcome: Result<Option<StartOutcome>, String>) {
        match outcome {
            Ok(Some(outcome)) => {
                if let Some(error) = outcome.prompt_error {
                    let note = status_text!("{} prompt warning: {}", key, error);
                    self.notes.push(note);
                }
                if let Some(warning) = outcome.warning.map(StatusText::verbatim)
                    && !self.notes.contains(&warning)
                {
                    self.notes.push(warning);
                }
                self.left_open.append(outcome.left_open);
                self.started.push((key, outcome.agent_name));
            }
            Ok(None) => {}
            Err(error) => self
                .errors
                .push(status_text!("start {}: {}", key, shortened(&error))),
        }
    }

    /// Failures come first: the status line may cut off the end.
    fn message(&self) -> StatusText {
        let mut parts = self.errors.clone();
        match self.started.as_slice() {
            [] => {}
            [(key, agent)] => parts.push(status_text!("started {} as {}", key, agent)),
            several => {
                let mut keys: Vec<&str> = several.iter().map(|(key, _)| key.as_str()).collect();
                keys.sort_unstable();
                parts.push(status_text!("started {}", keys.join(", ")));
            }
        }
        parts.extend(self.notes.iter().cloned());
        let mut message = StatusText::joined(&parts, " · ");
        message.push_left_open(&self.left_open);
        message
    }
}

/// The output of a failed setup can be long, and what went wrong tends to be at
/// its end. The history of the item has all of it.
pub(super) fn shortened(error: &str) -> String {
    match error.lines().collect::<Vec<_>>()[..] {
        [first, _, _, .., last] => format!("{first} … {last}"),
        _ => one_line(&error.replace(":\n", ": ")),
    }
}

/// `startable_items` puts each item it refuses on its own line; the status bar
/// has only one.
fn one_line(error: &str) -> String {
    error.replace('\n', " · ")
}

/// What the worker that accepted an item has to say.
pub(super) fn accepted(
    key: String,
    moved: anyhow::Result<MoveOutcome>,
    keymap: &Keymap,
) -> WorkerUpdate {
    let (outcome, warnings) = match moved {
        // Without a Finalizer, the item is Done by now.
        Ok(moved) => {
            let left_open = moved.left_open.messages();
            let left_open = left_open.iter().map(ui::translate);
            let warnings = moved.warnings.into_iter().chain(left_open).collect();
            if let Some(queued) = moved.merge_queued {
                let standing = queued.standing();
                return WorkerUpdate::Queued {
                    key,
                    standing,
                    warnings,
                };
            }
            (Ok(moved.finalize_started), warnings)
        }
        Err(error) => (Err(ui::explain(&error, keymap)), Vec::new()),
    };
    WorkerUpdate::Finished(Box::new(StartResult {
        key,
        kind: SpawnKind::Finalize,
        outcome,
        warnings,
    }))
}

impl App {
    /// An error for the status line, see [`ui::explain`].
    pub(super) fn explain(&self, error: &anyhow::Error) -> String {
        ui::explain(error, &self.view.keymap)
    }

    /// Show what a worker or a reload came to. The next key clears the status
    /// line, so while the human types into an overlay or looks at another board it has
    /// to wait.
    pub(super) fn report(&mut self, text: StatusText, failed: bool) {
        if self.is_left || self.has_modal() {
            self.waiting_reports.push((text, failed));
        } else {
            self.view.set_status(text, failed);
        }
    }

    /// Show the reports that waited for the overlay to close, after what
    /// closing it came to.
    pub(super) fn show_waiting_reports(&mut self) {
        if self.has_modal() {
            return;
        }
        for (text, failed) in std::mem::take(&mut self.waiting_reports) {
            self.view.status.push(text);
            self.view.status_is_error |= failed;
        }
    }

    /// Refuse a second operation on an item while a worker is busy with it.
    pub(super) fn guard_busy(&mut self, key: &str) -> bool {
        let Some(kind) = self.starting.get(key) else {
            return false;
        };
        let label = ui::tr(kind.label());
        self.view.error(status_text!("{}: {}…", key, label));
        true
    }

    /// Drain results from background starts and fold them into the board. Returns
    /// whether there were any.
    pub fn poll_start_results(&mut self) -> bool {
        let mut any = false;
        loop {
            let update = self.start_rx.try_recv();
            any |= update.is_ok();
            match update {
                Ok(WorkerUpdate::Preparing { key, step }) => self.show_step(&key, step),
                Ok(WorkerUpdate::Reworked { key, result }) => self.finish_rework(key, result),
                Ok(WorkerUpdate::Prompted { key, result }) => self.finish_prompt(key, result),
                Ok(WorkerUpdate::RetroDrafted { sprint_id, result }) => {
                    self.finish_retro_draft(sprint_id, result);
                }
                Ok(WorkerUpdate::Queued {
                    key,
                    standing,
                    warnings,
                }) => {
                    self.starting.remove(&key);
                    self.view.pending.remove(&key);
                    let mut status =
                        status_text!("{} is accepted; {}", key, ui::translate(&standing));
                    for warning in warnings {
                        status.push(StatusText::verbatim(warning.replace('\n', " ")));
                    }
                    self.report(status, false);
                    self.pending_select = Some(key);
                    self.reload_requested = true;
                }
                Ok(WorkerUpdate::Finished(result)) => {
                    self.starting.remove(&result.key);
                    self.view.pending.remove(&result.key);
                    if result.kind == SpawnKind::Start {
                        self.finish_start(result.key, result.outcome);
                        continue;
                    }
                    let finalizing = result.kind == SpawnKind::Finalize;
                    let warnings = result.warnings.join("; ").replace('\n', " ");
                    let warnings = (!warnings.is_empty()).then(|| StatusText::verbatim(warnings));
                    match result.outcome {
                        Ok(Some(outcome)) => {
                            let (key, agent) = (&outcome.key, &outcome.agent_name);
                            let mut status = if finalizing {
                                status_text!("finalize started for {} as {}", key, agent)
                            } else {
                                status_text!("review started for {} as {}", key, agent)
                            };
                            if let Some(error) = outcome.prompt_error {
                                status = status_text!("{} (prompt warning: {})", status, error);
                            }
                            if let Some(warning) = outcome.warning {
                                status.push(StatusText::verbatim(warning));
                            }
                            if let Some(warnings) = warnings {
                                status.push(warnings);
                            }
                            self.report(status, false);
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
                                    self.workspace_mode(),
                                );
                            }
                            let mut status = status_text!("{} accepted as Done", result.key);
                            if let Some(warnings) = warnings {
                                status.push(warnings);
                            }
                            self.report(status, false);
                            self.pending_select = Some(result.key);
                            self.reload_requested = true;
                        }
                        Err(error) => {
                            let status = if finalizing {
                                status_text!("finalize: {}", error)
                            } else {
                                status_text!("review: {}", error)
                            };
                            self.report(status, true);
                        }
                    }
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => return any,
            }
        }
    }

    fn show_step(&mut self, key: &str, step: PreparationStep) {
        if let Some(pending) = self.view.pending.get_mut(key) {
            pending.step = (step != PreparationStep::Done).then(|| (step, Instant::now()));
        }
    }

    /// Add one finished start to the report, and show the report once no
    /// other start is under way.
    fn finish_start(&mut self, key: String, outcome: Result<Option<StartOutcome>, String>) {
        // The card of a success moves, and the history of a failure may have
        // grown.
        self.reload_requested = true;
        self.start_report.add(key, outcome);
        if self.starting.values().any(|kind| *kind == SpawnKind::Start) {
            return;
        }

        let report = std::mem::take(&mut self.start_report);
        let failed = !report.errors.is_empty();
        if let [(key, _)] = report.started.as_slice() {
            self.pending_select = Some(key.clone());
        }
        self.report(report.message(), failed);
    }

    /// Ask how to start the marked items, or the selected one without marks.
    pub(super) fn open_start_form(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let mut keys: Vec<String> = self.view.marked.iter().cloned().collect();
        keys.sort();
        if keys.is_empty() {
            let Some(item) = self.view.selected_item() else {
                self.view.error(status_text!("no item selected"));
                return;
            };
            keys.push(item.key.clone());
        }
        if let Err(error) = startable_items(&self.store, &self.board, &keys, false) {
            let why = one_line(&self.explain(&error));
            self.view.error(StatusText::verbatim(why));
            return;
        }

        let config = self.config.clone();
        let agent_kind = config
            .default_agent_kind
            .unwrap_or_else(|| "claude".to_string());
        self.view.start_form = Some(StartForm {
            item_keys: keys,
            agent_kind,
            dry_run: false,
            field: StartField::Agent,
            mode: StartMode::Start,
        });
    }

    /// Open the same agent form for an independent review. The item must be in
    /// Review. If it is being reviewed already, show that instead.
    pub(super) fn open_review_form(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let Some(item) = self.view.selected_item().cloned() else {
            self.view.error(status_text!("no item selected"));
            return;
        };
        let key = item.key.clone();
        if item.status != Status::Review {
            self.view.error(status_text!(
                "{} is {}; only Review items can be reviewed",
                key,
                ui::status_label(item.status)
            ));
            return;
        }
        if self.show_review(&item) {
            return;
        }
        if let Err(error) = self.store.guard_unattended(&item) {
            let why = self.explain(&error.into());
            self.view.error(StatusText::verbatim(why));
            return;
        }

        let config = self.config.clone();
        let agent_kind = config.review_for(&self.board.slug).agent;
        self.view.start_form = Some(StartForm {
            item_keys: vec![key],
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
        let failed = |why: &str| {
            if reviewing {
                status_text!("review: {}", why)
            } else {
                status_text!("start: {}", why)
            }
        };
        let agent_kind = form.agent_kind.trim().to_string();
        if agent_kind.is_empty() {
            self.view.error(if reviewing {
                status_text!("review: agent kind is required")
            } else {
                status_text!("start: agent kind is required")
            });
            return;
        }
        // Something may have changed the items while the form was open.
        let loaded = if reviewing {
            self.review_target(&form.item_keys)
        } else {
            startable_items(&self.store, &self.board, &form.item_keys, false)
        };
        let items = match loaded {
            Ok(items) => items,
            Err(error) => {
                let why = one_line(&self.explain(&error));
                self.view.error(failed(&why));
                return;
            }
        };

        let config = self.config.clone();
        let start_options = if reviewing {
            StartOptions::default()
        } else {
            match StartOptions::from_config(&config, &self.board, Some(agent_kind.clone())) {
                Ok(options) => StartOptions {
                    dry_run: form.dry_run,
                    ..options
                },
                Err(error) => {
                    self.view
                        .error(status_text!("start: {}", one_line(&format!("{error:#}"))));
                    return;
                }
            }
        };
        let review_options = ReviewOptions {
            dry_run: form.dry_run,
            ..ReviewOptions::from_config(&config, &self.board, Some(agent_kind))
        };

        if form.dry_run {
            self.view.start_form = None;
            let mut prompts = Vec::with_capacity(items.len());
            let mut warning = None;
            for item in &items {
                let result = if reviewing {
                    request_review(&mut self.store, &self.board, item, &review_options)
                } else {
                    // A dry run prepares nothing.
                    let report = &mut |_| {};
                    start_item(&mut self.store, &self.board, item, &start_options, report)
                };
                match result {
                    Ok(outcome) => {
                        prompts.push(outcome.prompt);
                        warning = warning.or(outcome.warning);
                    }
                    Err(error) => {
                        let why = one_line(&self.explain(&error));
                        self.view.error(failed(&why));
                        return;
                    }
                }
            }
            self.view.prompt_preview = Some(PromptPreview {
                text: prompts.join("\n\n---\n\n"),
                scroll: Default::default(),
            });
            let mut status = status_text!("dry run: prompt preview");
            if let Some(warning) = warning {
                status.push(StatusText::verbatim(warning));
            }
            self.view.info(status);
            return;
        }

        if items.iter().any(|item| self.guard_busy(&item.key)) {
            return;
        }

        // A real start prepares the worktree, which can take minutes, and waits
        // for herdr to boot the agent (up to 30s). Close the form now and run it
        // on a worker so the board stays responsive and a second Enter cannot
        // start the same item twice. `pending` is set immediately so the card
        // shows the operation before SQLite changes.
        let kind = if reviewing {
            SpawnKind::Review
        } else {
            SpawnKind::Start
        };
        self.view.start_form = None;
        for item in &items {
            self.starting.insert(item.key.clone(), kind);
            self.view.pending.insert(item.key.clone(), kind.into());
            self.view.marked.remove(&item.key);
        }
        let keys: Vec<&str> = items.iter().map(|item| item.key.as_str()).collect();
        let keys = keys.join(", ");
        self.view.info(if reviewing {
            status_text!(
                "starting review for {} as {} (waiting for agent)…",
                keys,
                review_options.agent_kind
            )
        } else {
            status_text!(
                "starting {} as {} (waiting for agent)…",
                keys,
                start_options.agent_kind
            )
        });

        let tx = self.start_tx.clone();
        let board = self.board.clone();
        let keymap = self.view.keymap.clone();
        std::thread::spawn(move || {
            let report = |key: &str, update: StartUpdate| {
                let key = key.to_string();
                let _ = tx.send(match update {
                    StartUpdate::Preparing(step) => WorkerUpdate::Preparing { key, step },
                    StartUpdate::Finished(result) => {
                        WorkerUpdate::Finished(Box::new(StartResult {
                            key,
                            kind,
                            outcome: result
                                .map(|outcome| Some(*outcome))
                                .map_err(|error| ui::explain(&error, &keymap)),
                            warnings: Vec::new(),
                        }))
                    }
                });
            };
            if !reviewing {
                start_items(&board, &items, &start_options, report);
                return;
            }
            for item in &items {
                let result =
                    Store::open_default()
                        .map_err(anyhow::Error::from)
                        .and_then(|mut store| {
                            request_review(&mut store, &board, item, &review_options)
                        });
                report(&item.key, StartUpdate::Finished(result.map(Box::new)));
            }
        });
    }

    fn review_target(&self, keys: &[String]) -> anyhow::Result<Vec<Item>> {
        keys.iter()
            .map(|key| {
                self.store
                    .get_item(self.board.id, key)?
                    .ok_or_else(|| StoreError::ItemNotFound(key.clone()).into())
            })
            .collect()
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
            self.view.error(status_text!("done: item not found"));
            return;
        };
        if item.status != Status::Review {
            self.view.error(status_text!(
                "{} is {}; Done can only be accepted from Review",
                key,
                ui::status_label(item.status)
            ));
            return;
        }
        if self.guard_busy(&key) {
            return;
        }

        // Show "finalizing…" on the card immediately; the DB round only
        // appears after herdr has created the tab and written the finalize row.
        self.starting.insert(key.clone(), SpawnKind::Finalize);
        self.view
            .pending
            .insert(key.clone(), SpawnKind::Finalize.into());
        self.view.info(status_text!(
            "accepting {} (merge/cleanup before Done)…",
            key
        ));

        let tx = self.start_tx.clone();
        let board = self.board.clone();
        let config = self.config.clone();
        let keymap = self.view.keymap.clone();
        std::thread::spawn(move || {
            // The move service runs the DoD gate (which may run slow checks)
            // and the finalize gate, so the whole accept stays off the UI
            // thread.
            let moved = Store::open_default()
                .map_err(anyhow::Error::from)
                .and_then(|mut store| {
                    let options = MoveOptions::default();
                    move_one(&mut store, &board, &config, &key, Status::Done, options)
                });
            let _ = tx.send(accepted(key, moved, &keymap));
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
            self.view.error(status_text!("no item selected"));
            return;
        };
        if self.guard_busy(&key) {
            return;
        }

        if agent.is_none() {
            self.view.error(status_text!(
                "{} has no linked agent; press s to start it or L to link one",
                key
            ));
            return;
        }

        let text = self.prompt_drafts.get(&key).cloned().unwrap_or_default();
        self.view.prompt_form = Some(PromptForm::new(key, text));
        self.view.info(status_text!("prompt: type a message"));
    }

    pub(super) fn submit_prompt(&mut self) {
        let Some(form) = &self.view.prompt_form else {
            return;
        };
        if form.text.trim().is_empty() {
            self.view
                .error(status_text!("prompt: a message is required"));
            return;
        }
        let key = form.item_key.clone();
        if self.guard_busy(&key) {
            return;
        }
        let Some(form) = self.view.prompt_form.take() else {
            return;
        };
        self.prompt_drafts.insert(key.clone(), form.text.clone());

        // It can take Herdr up to 90s to say whether the message arrived.
        self.starting.insert(key.clone(), SpawnKind::Prompt);
        self.view
            .pending
            .insert(key.clone(), SpawnKind::Prompt.into());
        self.view
            .info(status_text!("sending the message for {}…", key));

        let tx = self.start_tx.clone();
        let board = self.board.clone();
        std::thread::spawn(move || {
            let result = Store::open_default()
                .map_err(anyhow::Error::from)
                .and_then(|mut store| prompt_item(&mut store, &board, &key, &form.text, None));
            let _ = tx.send(WorkerUpdate::Prompted { key, result });
        });
    }

    /// Show whether a message arrived. If it did not, `p` brings it back.
    fn finish_prompt(&mut self, key: String, result: anyhow::Result<PromptOutcome>) {
        self.starting.remove(&key);
        self.view.pending.remove(&key);
        self.reload_requested = true;
        let arrived = match &result {
            Ok(_) => true,
            Err(error) => error.is::<PromptNotRecorded>(),
        };
        if arrived {
            self.prompt_drafts.remove(&key);
        }
        match result {
            Ok(outcome) => {
                let status = status_text!(
                    "sent {} chars to {} ({})",
                    outcome.chars,
                    outcome.agent_name,
                    outcome.key
                );
                self.report(status, false);
            }
            Err(error) => {
                let why = shortened(&self.explain(&error));
                self.report(status_text!("prompt {}: {}", key, why), true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::shortened;
    use crate::config::Config;
    use crate::domain::{EventKind, Status};
    use crate::service::{PreparationStep, PromptOutcome, prompt_item};
    use crate::store::Store;
    use crate::tui::app::forms::{DropdownTarget, StartField, StartForm, StartMode};
    use crate::tui::app::test_support::*;
    use crate::tui::app::{App, SpawnKind, StartResult, WorkerUpdate};
    use crate::tui::ui;

    /// A board with S-1 and S-2 in Ready and S-3 in the backlog.
    fn app_with_ready_items() -> App {
        let mut app = test_app();
        for title in ["first", "second", "third"] {
            app.store
                .create_item(app.board.id, &sample_new_item(title), None)
                .expect("item");
        }
        for key in ["S-1", "S-2"] {
            app.store
                .move_item(app.board.id, key, Status::Ready)
                .expect("ready");
        }
        app
    }

    /// The board as text. It is wide enough for a card to keep its lines whole.
    fn screen(app: &App) -> String {
        let mut terminal = Terminal::new(TestBackend::new(300, 40)).expect("terminal");
        terminal
            .draw(|frame| ui::draw(frame, &app.view))
            .expect("draw");
        let cells = terminal.backend().buffer().content();
        cells.iter().map(|cell| cell.symbol()).collect()
    }

    fn mark(app: &mut App, keys: &[&str]) {
        app.view.marked = keys.iter().map(|key| key.to_string()).collect();
    }

    #[test]
    fn start_asks_once_for_every_marked_item() {
        let mut app = app_with_ready_items();
        mark(&mut app, &["S-2", "S-1"]);

        app.handle_key(KeyCode::Char('s'), KeyModifiers::NONE);

        let form = app.view.start_form.as_ref().expect("start form");
        assert_eq!(form.item_keys, ["S-1", "S-2"]);
        assert_eq!(form.mode, StartMode::Start);
    }

    #[test]
    fn start_and_review_use_the_boards_own_settings() {
        let mut app = app_with_ready_items();
        app.config = toml::from_str::<Config>(
            r#"
            [review]
            agent = "claude"

            [boards.demo]
            workspace_mode = "worktree"

            [boards.demo.review]
            agent = "codex"
            "#,
        )
        .expect("config");
        // Worktree mode warns about a directory without Git, and a preview
        // does not call Herdr, so the warning shows which mode was used.
        let repo = tempfile::tempdir().expect("tempdir");
        app.board.repo_root = Some(repo.path().display().to_string());
        load_all_items(&mut app);
        mark(&mut app, &["S-1"]);
        app.open_start_form();
        app.view.start_form.as_mut().expect("start form").dry_run = true;
        app.run_start();
        assert!(app.view.prompt_preview.is_some(), "{}", app.view.status);
        let status = &app.view.status;
        assert!(status.contains("worktree mode needs a Git"), "{status}");

        app.view.prompt_preview = None;
        for status in [Status::InProgress, Status::Review] {
            app.store
                .move_item(app.board.id, "S-1", status)
                .expect("move");
        }
        load_all_items(&mut app);
        app.select_item("S-1");
        app.open_review_form();
        let form = app.view.start_form.as_ref().expect("review form");
        assert_eq!(form.agent_kind, "codex");
    }

    #[test]
    fn start_refuses_a_batch_and_names_each_item_in_the_way() {
        let mut app = app_with_ready_items();
        app.store
            .add_dependency(app.board.id, "S-2", "S-1")
            .expect("dependency");
        mark(&mut app, &["S-1", "S-2", "S-3"]);

        app.handle_key(KeyCode::Char('s'), KeyModifiers::NONE);

        assert!(app.view.start_form.is_none());
        assert!(app.view.status_is_error);
        let status = &app.view.status;
        assert!(status.contains("S-2 is blocked by S-1"), "{status}");
        assert!(status.contains("S-3 is Backlog"), "{status}");
        assert!(!status.contains('\n'), "{status}");
        assert_eq!(app.view.marked.len(), 3, "the marks stay for another try");
    }

    #[test]
    fn a_failed_start_is_not_hidden_by_the_ones_that_work() {
        let mut app = test_app();
        for key in ["S-1", "S-2", "S-3"] {
            app.starting.insert(key.to_string(), SpawnKind::Start);
        }
        let finish = |app: &mut App, key: &str, outcome| {
            app.start_tx
                .send(WorkerUpdate::Finished(Box::new(StartResult {
                    key: key.to_string(),
                    kind: SpawnKind::Start,
                    outcome,
                    warnings: Vec::new(),
                })))
                .unwrap();
            app.poll_start_results();
        };

        finish(&mut app, "S-2", Err("herdr timed out".to_string()));
        finish(&mut app, "S-3", Ok(Some(outcome("S-3"))));
        assert!(app.view.status.is_empty(), "S-1 is still starting");
        assert!(app.reload_requested, "S-3 moves without waiting for S-1");

        finish(&mut app, "S-1", Ok(Some(outcome("S-1"))));
        assert_eq!(
            app.view.status,
            "start S-2: herdr timed out · started S-1, S-3"
        );
        assert!(app.view.status_is_error);
    }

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
        assert_eq!(app.view.prompt_form.as_ref().unwrap().text, "hi");
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.view.prompt_form.is_none());
        assert!(!app.should_quit);
    }

    /// S-1 is selected and has an agent.
    fn app_with_an_agent() -> App {
        let mut app = app_with_ready_items();
        give_an_agent(&mut app);
        app
    }

    fn give_an_agent(app: &mut App) {
        app.store
            .start_item_link(app.board.id, "S-1", "w1", "w1:p1", None, "dev")
            .expect("link");
        load_all_items(app);
        app.select_item("S-1");
    }

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(code, KeyModifiers::NONE);
    }

    /// What `submit_prompt` leaves behind, without its worker, and how it ends.
    fn send(app: &mut App, text: &str, result: anyhow::Result<PromptOutcome>) {
        let key = "S-1".to_string();
        app.prompt_drafts.insert(key.clone(), text.to_string());
        app.starting.insert(key.clone(), SpawnKind::Prompt);
        app.view
            .pending
            .insert(key.clone(), SpawnKind::Prompt.into());
        app.start_tx
            .send(WorkerUpdate::Prompted { key, result })
            .unwrap();
        app.poll_start_results();
        assert!(app.starting.is_empty() && app.view.pending.is_empty());
    }

    /// The message that `p` starts from.
    fn draft(app: &mut App) -> String {
        press(app, KeyCode::Char('p'));
        let form = app.view.prompt_form.clone().expect("prompt form");
        press(app, KeyCode::Esc);
        form.text
    }

    #[test]
    fn a_message_comes_back_until_the_agent_has_it() {
        let mut app = app_with_an_agent();
        let failed = || Err(anyhow::anyhow!("herdr did not answer within 90s"));
        send(&mut app, "hello", failed());
        assert_eq!(
            app.view.status,
            "prompt S-1: herdr did not answer within 90s"
        );
        assert!(app.view.status_is_error);
        assert_eq!(draft(&mut app), "hello");
        assert_eq!(draft(&mut app), "hello", "cancelling the form keeps it");

        // What was changed in it since then is asked about, and only that is lost.
        press(&mut app, KeyCode::Char('p'));
        press(&mut app, KeyCode::Char('!'));
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.view.prompt_form.as_ref().unwrap().text, "hello!");
        press(&mut app, KeyCode::Esc);
        assert_eq!(draft(&mut app), "hello");

        let outcome = PromptOutcome {
            key: "S-1".to_string(),
            agent_name: "dev".to_string(),
            chars: 5,
            preview: "hello".to_string(),
            captured: None,
            capture_error: None,
        };
        send(&mut app, "hello", Ok(outcome));
        assert_eq!(app.view.status, "sent 5 chars to dev (S-1)");
        assert!(!app.view.status_is_error && app.reload_requested);
        assert_eq!(draft(&mut app), "");
    }

    #[test]
    fn a_message_that_arrived_does_not_come_back_even_if_that_is_not_recorded() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("scrum.db");
        let mut app = test_app();
        app.store = Store::open(&path).expect("store");
        app.board = app
            .store
            .get_or_create_board("demo", "Demo", None)
            .expect("board");
        app.store
            .create_item(app.board.id, &sample_new_item("first"), None)
            .expect("item");
        app.store
            .move_item(app.board.id, "S-1", Status::Ready)
            .expect("ready");
        give_an_agent(&mut app);
        let agent = r#"{"result":{"agent":{"agent":"claude","name":"dev"}}}"#;
        herdr_running(dir.path(), &format!("echo '{agent}'"));
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER full BEFORE INSERT ON item_event
                 BEGIN SELECT RAISE(ABORT, 'disk full'); END",
            )
            .unwrap();
        let result = prompt_item(&mut app.store, &app.board, "S-1", "hello", None);

        send(&mut app, "hello", result);

        let status = &app.view.status;
        assert!(status.contains("was delivered to dev"), "{status}");
        assert!(app.view.status_is_error);
        assert_eq!(draft(&mut app), "");
    }

    #[test]
    fn an_empty_message_is_not_sent() {
        let mut app = app_with_an_agent();
        press(&mut app, KeyCode::Char('p'));
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.view.status, "prompt: a message is required");
        assert!(app.view.prompt_form.is_some() && app.starting.is_empty());
    }

    #[test]
    fn an_item_gets_one_message_at_a_time_and_nothing_else_meanwhile() {
        let mut app = app_with_an_agent();
        // The form was open before.
        press(&mut app, KeyCode::Char('p'));
        press(&mut app, KeyCode::Char('!'));
        app.starting.insert("S-1".to_string(), SpawnKind::Prompt);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.view.status, "S-1: messaging…");
        assert_eq!(app.view.prompt_form.as_ref().unwrap().text, "!");
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Esc);

        press(&mut app, KeyCode::Char('p'));
        assert_eq!(app.view.status, "S-1: messaging…");
        assert!(app.view.prompt_form.is_none());

        app.store
            .move_item(app.board.id, "S-1", Status::Review)
            .expect("review");
        load_all_items(&mut app);
        app.select_item("S-1");
        for (key, confirm) in [('v', KeyCode::Tab), ('d', KeyCode::Char('y'))] {
            press(&mut app, KeyCode::Char(key));
            press(&mut app, confirm);
            if let Some(form) = &mut app.view.start_form {
                form.field = StartField::Start;
                press(&mut app, KeyCode::Enter);
            }
            assert_eq!(app.view.status, "S-1: messaging…", "{key}");
            app.view.start_form = None;
        }
        assert_eq!(app.starting.len(), 1);
    }

    #[test]
    fn polls_a_finished_background_start() {
        let mut app = test_app();
        app.starting.insert("S-1".to_string(), SpawnKind::Start);
        app.start_tx
            .send(WorkerUpdate::Finished(Box::new(StartResult {
                key: "S-1".to_string(),
                kind: SpawnKind::Start,
                outcome: Ok(Some(outcome("S-1"))),
                warnings: Vec::new(),
            })))
            .unwrap();

        app.poll_start_results();

        assert!(app.starting.is_empty());
        assert_eq!(app.pending_select.as_deref(), Some("S-1"));
        assert!(app.reload_requested);
        assert_eq!(app.view.status, "started S-1 as scrum-s-1");
    }

    #[test]
    fn polls_a_finished_background_review() {
        let mut app = test_app();
        app.starting.insert("S-1".to_string(), SpawnKind::Start);
        app.start_tx
            .send(WorkerUpdate::Finished(Box::new(StartResult {
                key: "S-1".to_string(),
                kind: SpawnKind::Review,
                outcome: Ok(Some(outcome("S-1"))),
                warnings: Vec::new(),
            })))
            .unwrap();

        app.poll_start_results();

        assert_eq!(app.view.status, "review started for S-1 as scrum-s-1");
    }

    #[test]
    fn polls_a_finalize_that_completed_without_an_agent() {
        let mut app = test_app();
        app.starting.insert("S-1".to_string(), SpawnKind::Start);
        app.start_tx
            .send(WorkerUpdate::Finished(Box::new(StartResult {
                key: "S-1".to_string(),
                kind: SpawnKind::Finalize,
                outcome: Ok(None),
                warnings: Vec::new(),
            })))
            .unwrap();

        app.poll_start_results();

        assert!(app.starting.is_empty());
        assert!(app.reload_requested);
        assert_eq!(app.pending_select.as_deref(), Some("S-1"));
        assert_eq!(app.view.status, "S-1 accepted as Done");
    }

    #[test]
    fn polls_a_failed_background_start() {
        let mut app = test_app();
        app.starting.insert("S-1".to_string(), SpawnKind::Start);
        app.start_tx
            .send(WorkerUpdate::Finished(Box::new(StartResult {
                key: "S-1".to_string(),
                kind: SpawnKind::Start,
                outcome: Err("herdr timed out".to_string()),
                warnings: Vec::new(),
            })))
            .unwrap();

        app.poll_start_results();

        assert!(app.starting.is_empty());
        app.reload_if_changed();
        let status = &app.view.status;
        assert!(status.contains("start S-1: herdr timed out"), "{status}");
        assert!(app.view.status_is_error);
    }

    /// The worker has just added the failure to the item's history, which causes
    /// a reload.
    #[test]
    fn a_failed_setup_is_shown_on_one_line_and_kept_in_the_history() {
        let mut app = app_with_ready_items();
        app.reload();
        app.select_item("S-1");
        app.starting.insert("S-1".to_string(), SpawnKind::Start);
        let error = "`pnpm install` failed:\nfetching\nretrying\nno network";
        let kind = EventKind::PreparationFailed;
        app.store
            .record_item_event(app.board.id, "S-1", kind, Some(error))
            .expect("event");
        app.start_tx
            .send(WorkerUpdate::Finished(Box::new(StartResult {
                key: "S-1".to_string(),
                kind: SpawnKind::Start,
                outcome: Err(error.to_string()),
                warnings: Vec::new(),
            })))
            .unwrap();

        app.poll_start_results();
        app.reload_if_changed();

        let status = &app.view.status;
        assert!(
            status.contains("start S-1: `pnpm install` failed: … no network"),
            "{status}"
        );
        let events = app.view.events_for_selected();
        let note = events.last().and_then(|event| event.note.as_deref());
        assert_eq!(note, Some(error));
    }

    #[test]
    fn a_short_error_is_shown_whole() {
        assert_eq!(
            shortened("`make` failed:\nno rule\nstop"),
            "`make` failed: no rule · stop"
        );
    }

    #[test]
    fn the_card_follows_the_preparation_while_the_board_stays_usable() {
        let mut app = app_with_ready_items();
        app.reload();
        app.starting.insert("S-1".to_string(), SpawnKind::Start);
        app.view
            .pending
            .insert("S-1".to_string(), SpawnKind::Start.into());
        let card = |app: &mut App, step| {
            let key = "S-1".to_string();
            app.start_tx
                .send(WorkerUpdate::Preparing { key, step })
                .unwrap();
            app.poll_start_results();
            screen(app)
        };

        let screen = card(&mut app, PreparationStep::CopyFiles(3));
        assert!(screen.contains("copying ignored files (3)… 0s"), "{screen}");
        let screen = card(&mut app, PreparationStep::Setup("pnpm install".into()));
        assert!(screen.contains("running setup… 0s"), "{screen}");

        app.select_item("S-1");
        app.handle_key(KeyCode::Char('j'), KeyModifiers::NONE);
        assert_eq!(app.view.selected_item().expect("item").key, "S-2");
        let screen = self::screen(&app);
        assert!(screen.contains("starting S-1 (running setup)"), "{screen}");

        let screen = card(&mut app, PreparationStep::Done);
        assert!(screen.contains("starting…"), "{screen}");
        assert!(!screen.contains("running setup…"), "{screen}");
    }

    #[test]
    fn start_form_picks_the_agent_from_a_dropdown() {
        let mut app = test_app();
        app.view.start_form = Some(StartForm {
            item_keys: vec!["S-1".to_string()],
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
