//! Starting agents on items and sending them messages in the background, and
//! collecting the results.

use std::collections::{BTreeMap, HashMap};
use std::sync::mpsc::TryRecvError;
use std::time::Instant;

use super::drafts::{self, FormDraft};
use super::forms::{
    Dropdown, DropdownTarget, PlannedOutcome, PlannedStart, PromptForm, StartField, StartForm,
    StartMode,
};
use super::view::PromptPreview;
use super::{
    App, BoardView, FormField, KeyAction, Keymap, Modal, SpawnKind, StartResult, WorkerUpdate,
};
use crate::domain::{ChangeAction, EventKind, Item, Message, QueuedStart, Status, short_commit};
use crate::herdr::Herdr;
use crate::service::quota;
use crate::service::{
    DispatchOutcome, LeftOpen, MoveOptions, MoveOutcome, PassedOn, PreparationStep,
    PromptNotRecorded, PromptOutcome, Prompted, QueuedAgent, ReviewOptions, StartOptions,
    StartOutcome, StartUpdate, agent_elsewhere, dispatch_queued, exceeded_by_work,
    is_cancelled_start, live_connection, look_around, move_one, preview_dispatches,
    preview_new_starts, queue_new_starts, refresh_item_badges, request_review, send_prompt,
    start_claimed, start_item,
};
use crate::store::{NewStarts, Store, StoreError};
use crate::tui::ui::{self, StatusText, status_text};

/// What a group of simultaneous starts came to.
///
/// They finish one after another, and the status line holds one message, so
/// showing each result would hide a failure behind the next success.
#[derive(Debug, Default)]
pub(super) struct StartReport {
    /// Item key and agent name.
    started: Vec<(String, String)>,
    /// The items that each other Machine was given.
    dispatched: Vec<(String, Vec<String>)>,
    /// Whether the status line has had those before all starts here were over.
    is_told: bool,
    notes: Vec<StatusText>,
    left_open: LeftOpen,
    errors: Vec<StatusText>,
}

impl StartReport {
    fn add(
        &mut self,
        key: String,
        outcome: Result<Option<StartOutcome>, String>,
        view: &BoardView,
    ) {
        match outcome {
            Ok(Some(outcome)) => {
                if let Some(error) = outcome.prompt_error {
                    let note = status_text!("{} prompt warning: {}", key, error);
                    self.notes.push(note);
                }
                if let Some(earlier_work) = &outcome.earlier_work {
                    self.note(StatusText::in_board(view, earlier_work));
                }
                if let Some(warning) = outcome.warning {
                    self.note(StatusText::in_board(view, &warning));
                }
                self.left_open.append(outcome.left_open);
                self.started.push((key, outcome.agent_name));
            }
            Ok(None) => {}
            Err(error) => self.fail(&key, &error),
        }
    }

    fn add_dispatched(
        &mut self,
        key: String,
        outcome: Result<DispatchOutcome, String>,
        view: &BoardView,
    ) {
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => return self.fail(&key, &error),
        };
        if let Some(earlier_work) = &outcome.earlier_work {
            self.note(StatusText::in_board(view, earlier_work));
        }
        if let Some(warning) = outcome.warning {
            let warning = StatusText::in_board(view, &warning).to_string();
            self.note(StatusText::verbatim(one_line(&warning)));
        }
        let mut machines = self.dispatched.iter_mut();
        match machines.find(|it| it.0 == outcome.machine) {
            Some((_, keys)) => keys.push(key),
            None => self.dispatched.push((outcome.machine, vec![key])),
        }
    }

    fn fail(&mut self, key: &str, error: &str) {
        let error = status_text!("start {}: {}", key, shortened(error));
        self.errors.push(error);
    }

    fn note(&mut self, note: StatusText) {
        if !self.notes.contains(&note) {
            self.notes.push(note);
        }
    }

    /// The item that it is about, if it is only one.
    fn only_item(&self) -> Option<&String> {
        let started = self.started.iter().map(|(key, _)| key);
        let mut keys = started.chain(self.dispatched.iter().flat_map(|(_, keys)| keys));
        keys.next().filter(|_| keys.next().is_none())
    }

    /// Failures come first: the status line may cut off the end.
    fn message(&self, view: &BoardView) -> StatusText {
        let mut parts = self.errors.clone();
        let dispatched = self.dispatched.iter();
        parts.extend(dispatched.map(|(machine, keys)| {
            status_text!(
                "dispatched to {}: {}",
                view.display_name(machine),
                keys.join(", ")
            )
        }));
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

/// [`queue_new_starts`] puts each item it refuses on its own line; the status bar
/// has only one.
fn one_line(error: &str) -> String {
    error.replace('\n', " · ")
}

/// What the form says about its items.
fn planned(starts: NewStarts) -> Vec<PlannedStart> {
    let new = starts.queued.into_iter();
    let new = new.map(|(item, queued)| (item.key, PlannedOutcome::Queued(queued)));
    let kept = starts.kept.into_iter();
    let kept = kept.map(|(key, queued)| (key, PlannedOutcome::Kept(queued)));
    new.chain(kept)
        .map(|(key, outcome)| PlannedStart { key, outcome })
        .collect()
}

/// What the worker that accepted an item has to say.
pub(super) fn accepted(
    key: String,
    moved: anyhow::Result<MoveOutcome>,
    aliases: &BTreeMap<String, String>,
    keymap: &Keymap,
) -> WorkerUpdate {
    let (outcome, warnings) = match moved {
        // Without a Finalizer, the item is Done by now.
        Ok(moved) => {
            let left_open = moved.left_open.messages();
            let warnings = moved.warnings.iter().chain(&left_open);
            let warnings = warnings
                .map(|it| StatusText::with_aliases(aliases, it).to_string())
                .collect();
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
        Err(error) => (
            Err(ui::explain_elsewhere(aliases, &error, keymap)),
            Vec::new(),
        ),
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
        ui::explain_in(&self.view, error, &self.view.keymap)
    }

    /// A notice of Automatic Review and the queues, with the aliases of the Machines.
    pub(super) fn notice(&self, notice: &crate::service::auto_review::Notice) -> StatusText {
        let text = notice.text_with(|name| self.view.display_name(name).to_string());
        let text = ui::waiting_keys_in_text(&text, &self.view.keymap);
        StatusText::verbatim(text)
    }

    /// A service message for the status line, with the aliases of the Machines.
    pub(super) fn message(&self, message: &Message) -> StatusText {
        StatusText::in_board(&self.view, message)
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
        let error = status_text!("{}: {}…", key, label);
        match self.view.active_modal() {
            Some(modal) if modal.is_form() => self.form_failed(modal, error, None),
            _ => self.view.error(error),
        }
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
                Ok(WorkerUpdate::PassedOn(sent)) => self.finish_passing_on(&sent),
                Ok(WorkerUpdate::FocusedElsewhere { key, result }) => {
                    self.finish_focus_elsewhere(&key, result);
                }
                Ok(WorkerUpdate::ChangedElsewhere {
                    key,
                    asking,
                    result,
                }) => self.finish_change(&key, &asking, result),
                Ok(WorkerUpdate::AnsweredLate { asking, result }) => {
                    self.finish_late_change(&asking, result);
                }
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
                    let mut status = status_text!(
                        "{} is accepted; {}",
                        key,
                        ui::translate_in(&self.view, &standing)
                    );
                    for warning in warnings {
                        status.push(StatusText::verbatim(warning.replace('\n', " ")));
                    }
                    self.report(status, false);
                    self.pending_select = Some(key);
                    self.reload_requested = true;
                }
                Ok(WorkerUpdate::Dispatched {
                    results,
                    waiting,
                    warnings,
                }) => {
                    self.finish_dispatch(results, waiting, &warnings);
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
                                status.push(StatusText::in_board(&self.view, &warning));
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
                                    self.workspace_mode_of(&item),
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

    fn is_under_way(&self, kind: SpawnKind) -> bool {
        self.starting.values().any(|other| *other == kind)
    }

    /// Add one finished start to the report, and show the report once no
    /// other start is under way.
    fn finish_start(&mut self, key: String, outcome: Result<Option<StartOutcome>, String>) {
        // The card of a success moves, and the history of a failure may have
        // grown.
        self.reload_requested = true;
        self.start_report.add(key, outcome, &self.view);
        if self.is_under_way(SpawnKind::Start) || self.is_under_way(SpawnKind::Dispatch) {
            return;
        }

        let mut report = std::mem::take(&mut self.start_report);
        let has_dispatched = !report.dispatched.is_empty() && !report.is_told;
        // They were cancelled, which the status line says already.
        if report.errors.is_empty() && report.started.is_empty() && !has_dispatched {
            return;
        }
        self.add_limit_warnings(&mut report);
        self.show_start_report(&report);
    }

    /// Warn about the In Progress limits that what a batch started or dispatched now exceeds.
    fn add_limit_warnings(&mut self, report: &mut StartReport) {
        let started = report.started.iter().map(|(key, _)| key.as_str());
        let dispatched = report.dispatched.iter();
        let dispatched = dispatched.flat_map(|(_, keys)| keys.iter().map(String::as_str));
        let items: Vec<Item> = started
            .chain(dispatched)
            .filter_map(|key| self.store.get_item(self.board.id, key).ok().flatten())
            .collect();
        let exceeded = exceeded_by_work(&self.store, &self.board, &self.config, &items);
        for limit in exceeded.unwrap_or_default() {
            report.note(StatusText::in_board(&self.view, &limit.warning()));
        }
    }

    /// Say which items were given to other Machines, and why others were not. A start on this
    /// computer can take minutes more, and what is said about that then has this as well.
    fn finish_dispatch(
        &mut self,
        results: Vec<(String, Result<DispatchOutcome, String>)>,
        waiting: Vec<String>,
        warnings: &[Message],
    ) {
        self.reload_requested = true;
        for (key, result) in results {
            self.starting.remove(&key);
            self.view.pending.remove(&key);
            self.start_report.add_dispatched(key, result, &self.view);
        }
        for key in &waiting {
            self.starting.remove(key);
            self.view.pending.remove(key);
        }
        if !waiting.is_empty() {
            let waiting = waiting.join(", ");
            let note = status_text!("queued to start by itself: {}", waiting);
            self.start_report.note(note);
        }
        for warning in warnings {
            let warning = StatusText::in_board(&self.view, warning).to_string();
            let warning = StatusText::verbatim(one_line(&warning));
            self.start_report.note(warning);
        }
        if self.is_under_way(SpawnKind::Dispatch) {
            return;
        }
        let mut report = std::mem::take(&mut self.start_report);
        if !self.is_under_way(SpawnKind::Start) {
            self.add_limit_warnings(&mut report);
            self.show_start_report(&report);
            return;
        }
        // While an overlay is open, both would wait for it to close.
        if !self.is_left && !self.has_modal() {
            self.show_start_report(&report);
            report.is_told = true;
        }
        self.start_report = report;
    }

    fn show_start_report(&mut self, report: &StartReport) {
        if let Some(key) = report.only_item() {
            self.pending_select = Some(key.clone());
        }
        self.report(report.message(&self.view), !report.errors.is_empty());
    }

    /// Ask how to start the marked items, or the selected one without marks.
    pub(super) fn open_start_form(&mut self) {
        if self.guard_read_only() {
            return;
        }
        let mut keys = self.marked_in_order();
        if keys.is_empty() {
            let Some(item) = self.view.selected_item().cloned() else {
                self.view.error(status_text!("no item selected"));
                return;
            };
            if self.show_start(&item) {
                return;
            }
            keys.push(item.key);
        }
        let agent = QueuedAgent::from_config(&self.config, None);
        let starts = match self.start_plan(&keys, &agent) {
            Ok(starts) => starts,
            Err(error) => {
                let why = one_line(&self.explain(&error));
                self.view.error(StatusText::verbatim(why));
                // A Machine may have connected or joined the board since the Hub was last asked.
                live_connection::wake(&self.store);
                return;
            }
        };
        if starts.queued.is_empty() {
            self.nothing_to_start(&starts.kept);
            return;
        }
        self.view.start_form = Some(StartForm {
            item_keys: keys,
            agent_kind: agent.kind,
            fallback: None,
            dry_run: false,
            field: StartField::Agent,
            mode: StartMode::Start,
            plan: planned(starts),
        });
        self.view.clear_form_problem(Modal::StartForm);
    }

    /// Say how to take items out of the Start Queue that are all in it already: whoever
    /// wants to start them may have had that in mind.
    fn nothing_to_start(&mut self, kept: &[(String, QueuedStart)]) {
        let why = match kept {
            [(key, queued)] if self.view.marked.is_empty() => {
                let (key, standing) = (key.clone(), queued.standing());
                let error = StoreError::WaitsToBeStarted { key, standing };
                StatusText::verbatim(self.explain(&error.into()))
            }
            // With marks, the key is about all of them.
            _ => status_text!(
                "all marked items are queued already; press Esc to clear the marks, \
                 then {} on an item to take it out",
                self.view.keymap.label(KeyAction::Start)
            ),
        };
        self.view.error(why);
    }

    /// The marked items as they stand on the board from top to bottom: that is the order
    /// in which they get into the Start Queue.
    pub(super) fn marked_in_order(&self) -> Vec<String> {
        let marked = &self.view.marked;
        let place = |key: &String| self.view.items.iter().position(|item| item.key == **key);
        let mut keys: Vec<String> = marked.iter().cloned().collect();
        keys.sort_by_cached_key(|key| (place(key).unwrap_or(usize::MAX), key.clone()));
        keys
    }

    /// Which of these items would start now and where, what the others would wait for, and
    /// which are in the Start Queue already.
    ///
    /// Asking the Hub would hold up the board, so this goes by what it has said last. The
    /// worker that dispatches them asks.
    fn start_plan(&mut self, keys: &[String], agent: &QueuedAgent) -> anyhow::Result<NewStarts> {
        preview_new_starts(&mut self.store, &self.board, &self.config, keys, agent)
    }

    /// Leave out the items of the form that were in the Start Queue already and have been
    /// started since, or have left Ready in another way. They are not to be started, so
    /// they must not keep the others from it.
    fn forget_started(&mut self) {
        let Some(form) = &mut self.view.start_form else {
            return;
        };
        let (store, board_id) = (&self.store, self.board.id);
        let can_start = |key: &str| match store.get_item(board_id, key) {
            Ok(item) => {
                item.is_some_and(|item| item.status == Status::Ready && item.archived_at.is_none())
            }
            // Whatever is wrong, confirming says so.
            Err(_) => true,
        };
        let was_queued = |key: &str| {
            let mut plan = form.plan.iter();
            plan.any(|planned| planned.is_kept() && planned.key == key)
        };
        let left = form.item_keys.iter();
        let left = left.filter(|key| !was_queued(key) || can_start(key));
        let left: Vec<String> = left.cloned().collect();
        // Without any item left, confirming says what has become of them.
        if !left.is_empty() {
            form.item_keys = left;
        }
    }

    /// What the form says about its items may have changed while it is open. If one may not
    /// be started any more, confirming says so.
    pub(super) fn refresh_start_form(&mut self) {
        self.forget_started();
        let form = self.view.start_form.as_ref();
        let Some(form) = form.filter(|form| form.mode == StartMode::Start) else {
            return;
        };
        let keys = form.item_keys.clone();
        let agent = QueuedAgent::from_config(&self.config, Some(form.agent_kind.clone()));
        let starts = self.start_plan(&keys, &agent);
        if let (Ok(starts), Some(form)) = (starts, &mut self.view.start_form) {
            form.plan = planned(starts);
        }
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
                ui::status_label(item.column())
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
        let settings = config.review_for(&self.board.slug);
        self.view.start_form = Some(StartForm {
            item_keys: vec![key],
            fallback: quota::fallback_of(&settings).map(str::to_string),
            agent_kind: settings.agent,
            dry_run: false,
            field: StartField::Agent,
            mode: StartMode::Review,
            plan: Vec::new(),
        });
        self.view.clear_form_problem(Modal::StartForm);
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

    /// Do what the open form asks for.
    pub(super) fn run_start(&mut self) {
        self.forget_started();
        let Some(form) = self.view.start_form.clone() else {
            return;
        };
        self.view.clear_form_problem(Modal::StartForm);
        match form.mode {
            StartMode::Start => self.run_queued_start(&form),
            StartMode::Review => self.run_review(&form),
        }
    }

    /// Start the agents of the items that can start now, and have the others wait. What is
    /// in the Start Queue already stays there as it is.
    fn run_queued_start(&mut self, form: &StartForm) {
        let kind = form.agent_kind.trim().to_string();
        if kind.is_empty() {
            self.form_failed(
                Modal::StartForm,
                status_text!("start: agent kind is required"),
                Some(FormField::Start(StartField::Agent)),
            );
            return;
        }
        // A worker of this board may be starting one that is in the queue.
        let queue = match self.store.start_queue(self.board.id) {
            Ok(queue) => queue,
            Err(error) => {
                self.start_failed(&error.into());
                return;
            }
        };
        let is_queued = |key: &String| queue.iter().any(|(queued, _)| queued == key);
        let mut new = form.item_keys.iter().filter(|key| !is_queued(key));
        if new.any(|key| self.guard_busy(key)) {
            return;
        }
        let agent = QueuedAgent { kind, args: None };
        if form.dry_run {
            match self.preview_start_prompts(form, &agent) {
                Ok((prompts, warning)) => {
                    self.view.start_form = None;
                    self.show_prompts(&prompts, warning);
                }
                Err(error) => self.start_failed(&error),
            }
            return;
        }

        // Something may have changed the items while the form was open.
        let (store, board, config) = (&mut self.store, &self.board, &self.config);
        let starts = queue_new_starts(store, board, config, &form.item_keys, &agent);
        let NewStarts { queued, kept } = match starts {
            Ok(starts) => starts,
            Err(error) => {
                self.start_failed(&error);
                return;
            }
        };
        self.view.start_form = None;
        // The cards say what the others wait for once they are read again.
        self.reload_requested = true;
        if queued.is_empty() {
            self.nothing_to_start(&kept);
            return;
        }
        // The form was about all of them.
        self.view.marked.clear();
        let mut starting = Vec::new();
        let mut dispatching: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        let mut waiting = Vec::new();
        for (item, queued) in &queued {
            let key = item.key.as_str();
            match queued.machine() {
                _ if !queued.is_starting() => waiting.push(key),
                Some(machine) => dispatching.entry(machine).or_default().push(key),
                None => starting.push(key),
            }
        }
        let mut parts = Vec::new();
        if !starting.is_empty() {
            parts.push(status_text!(
                "starting {} as {} (waiting for agent)…",
                starting.join(", "),
                agent.kind
            ));
        }
        for (machine, keys) in &dispatching {
            parts.push(status_text!(
                "dispatching {} to {}…",
                keys.join(", "),
                self.view.display_name(machine)
            ));
        }
        if !waiting.is_empty() {
            let waiting = waiting.join(", ");
            parts.push(status_text!("queued to start by itself: {}", waiting));
        }
        if !kept.is_empty() {
            let kept: Vec<&str> = kept.iter().map(|(key, _)| key.as_str()).collect();
            let kept = kept.join(", ");
            parts.push(status_text!("in the start queue already: {}", kept));
        }
        self.view.info(StatusText::joined(&parts, " · "));
        let dispatching: Vec<&str> = dispatching.into_values().flatten().collect();
        self.mark_starting(&dispatching, SpawnKind::Dispatch);
        if queued
            .iter()
            .any(|(_, queued)| queued.may_start_elsewhere())
        {
            self.dispatch(queued.clone());
        }
        if starting.is_empty() {
            return;
        }

        self.mark_starting(&starting, SpawnKind::Start);
        let (board, config) = (self.board.clone(), self.config.clone());
        let report = self.worker_report(SpawnKind::Start);
        std::thread::spawn(move || start_claimed(&board, &config, &queued, report));
    }

    /// Have a worker give those items to their Machines whose turn it is: it asks the Hub, and
    /// packs commits.
    fn dispatch(&self, queued: Vec<(Item, QueuedStart)>) {
        let (board, config) = (self.board.clone(), self.config.clone());
        let (tx, keymap) = (self.start_tx.clone(), self.view.keymap.clone());
        let aliases = self.view.machine_aliases.clone();
        std::thread::spawn(move || {
            let dispatched =
                Store::open_default()
                    .map_err(anyhow::Error::from)
                    .and_then(|mut store| {
                        look_around(&mut store, &board);
                        dispatch_queued(&mut store, &board, &config, &queued)
                    });
            let explain = |error| ui::explain_elsewhere(&aliases, &error, &keymap);
            let due = queued.iter().filter(|(_, queued)| queued.is_starting());
            let due = due.filter(|(_, queued)| queued.destination.is_some());
            let mut waiting: Vec<String> = due.map(|(item, _)| item.key.clone()).collect();
            let (results, warnings) = match dispatched {
                Ok(dispatched) => {
                    let results = dispatched.results.into_iter();
                    let results = results.map(|(key, result)| (key, result.map_err(explain)));
                    (results.collect::<Vec<_>>(), dispatched.warnings)
                }
                // It is about all of them.
                Err(error) => {
                    let why = explain(error);
                    let keys = std::mem::take(&mut waiting).into_iter();
                    (keys.map(|key| (key, Err(why.clone()))).collect(), vec![])
                }
            };
            let is_known = |key: &String| results.iter().any(|(known, _)| known == key);
            waiting.retain(|key| !is_known(key));
            let _ = tx.send(WorkerUpdate::Dispatched {
                results,
                waiting,
                warnings,
            });
        });
    }

    fn start_failed(&mut self, error: &anyhow::Error) {
        let why = one_line(&self.explain(error));
        self.form_failed(Modal::StartForm, status_text!("start: {}", why), None);
    }

    /// The briefs of the items that would start now, and what the others wait for.
    fn preview_start_prompts(
        &mut self,
        form: &StartForm,
        agent: &QueuedAgent,
    ) -> anyhow::Result<(Vec<String>, Option<Message>)> {
        let NewStarts { queued, kept } = self.start_plan(&form.item_keys, agent)?;
        let kind = Some(agent.kind.clone());
        let options = StartOptions {
            dry_run: true,
            ..StartOptions::from_config(&self.config, &self.board, kind)?
        };
        let (store, board, config) = (&mut self.store, &self.board, &self.config);
        let dispatches = preview_dispatches(store, board, config, &queued);
        let mut dispatches: HashMap<_, _> = dispatches.into_iter().collect();
        let mut prompts = Vec::with_capacity(queued.len() + kept.len());
        let mut warning = None;
        for (item, queued) in &queued {
            let chosen = queued.chosen_as_well();
            let chosen = chosen.map(|chosen| format!(" · {}", ui::translate(&chosen)));
            let chosen = chosen.unwrap_or_default();
            if let Some(outcome) = dispatches.remove(&item.key) {
                let outcome = outcome?;
                let plan = Message::new(
                    "starts now on {}, on branch {} from {} at {}",
                    [
                        outcome.machine,
                        outcome.branch,
                        outcome.base_branch,
                        short_commit(&outcome.base_commit).to_string(),
                    ],
                );
                let mut prompt = format!("{}: {}{chosen}", item.key, ui::translate(&plan));
                if let Some(earlier_work) = &outcome.earlier_work {
                    prompt = format!("{prompt}\n{}", ui::translate(earlier_work));
                }
                prompts.push(prompt);
                warning = warning.or(outcome.warning);
                continue;
            }
            if !queued.is_starting() {
                let outlook = ui::translate(&queued.outlook());
                prompts.push(format!("{}: {outlook}{chosen}", item.key));
                continue;
            }
            if queued.choice.is_some() {
                let outlook = ui::translate(&queued.outlook());
                prompts.push(format!("{}: {outlook}{chosen}", item.key));
            }
            // A dry run prepares nothing.
            let report = &mut |_| {};
            let outcome = start_item(&mut self.store, &self.board, item, &options, report)?;
            prompts.push(outcome.prompt);
            warning = warning.or(outcome.warning);
        }
        for (key, queued) in &kept {
            prompts.push(format!("{key}: {}", ui::translate(&queued.already())));
        }
        Ok((prompts, warning))
    }

    fn run_review(&mut self, form: &StartForm) {
        let agent_kind = form.agent_kind.trim().to_string();
        if agent_kind.is_empty() {
            self.form_failed(
                Modal::StartForm,
                status_text!("review: agent kind is required"),
                Some(FormField::Start(StartField::Agent)),
            );
            return;
        }
        let failed = |app: &mut Self, error: &anyhow::Error| {
            let why = one_line(&app.explain(error));
            app.form_failed(Modal::StartForm, status_text!("review: {}", why), None);
        };
        // Something may have changed the items while the form was open.
        let items = match self.review_target(&form.item_keys) {
            Ok(items) => items,
            Err(error) => {
                failed(self, &error);
                return;
            }
        };
        let options = ReviewOptions {
            dry_run: form.dry_run,
            ..ReviewOptions::from_config(&self.config, &self.board, Some(agent_kind))
        };

        if form.dry_run {
            self.view.start_form = None;
            let mut prompts = Vec::with_capacity(items.len());
            let mut warning = None;
            for item in &items {
                match request_review(&mut self.store, &self.board, item, &options) {
                    Ok(outcome) => {
                        prompts.push(outcome.prompt);
                        warning = warning.or(outcome.warning);
                    }
                    Err(error) => {
                        failed(self, &error);
                        return;
                    }
                }
            }
            self.show_prompts(&prompts, warning);
            return;
        }

        if items.iter().any(|item| self.guard_busy(&item.key)) {
            return;
        }
        self.view.start_form = None;
        let keys: Vec<&str> = items.iter().map(|item| item.key.as_str()).collect();
        for key in &keys {
            self.view.marked.remove(*key);
        }
        self.view.info(status_text!(
            "starting review for {} as {} (waiting for agent)…",
            keys.join(", "),
            options.agent_kind
        ));

        self.mark_starting(&keys, SpawnKind::Review);
        let board = self.board.clone();
        let config = self.config.clone();
        let is_chosen = form.fallback.is_none();
        let mut report = self.worker_report(SpawnKind::Review);
        std::thread::spawn(move || {
            // Only here: looking up a quota takes seconds.
            let options = match is_chosen {
                true => options,
                false => {
                    let recorded = Store::open_default()
                        .ok()
                        .and_then(|store| store.last_shortage().ok().flatten());
                    ReviewOptions::for_next(&config, &board, recorded.as_ref())
                }
            };
            for item in &items {
                let store = Store::open_default().map_err(anyhow::Error::from);
                let result =
                    store.and_then(|mut store| request_review(&mut store, &board, item, &options));
                report(&item.key, StartUpdate::Finished(result.map(Box::new)));
            }
        });
    }

    fn show_prompts(&mut self, prompts: &[String], warning: Option<Message>) {
        self.view.prompt_preview = Some(PromptPreview {
            text: prompts.join("\n\n---\n\n"),
            scroll: Default::default(),
        });
        let mut status = status_text!("dry run: prompt preview");
        if let Some(warning) = warning {
            status.push(StatusText::in_board(&self.view, &warning));
        }
        self.view.info(status);
    }

    /// Show at once, before SQLite changes, that a worker starts agents for these items.
    ///
    /// That prepares the worktree, which can take minutes, and waits for herdr to boot the
    /// agent (up to 30s). On a worker, the board stays usable meanwhile, and a second Enter
    /// cannot start the same item twice.
    fn mark_starting(&mut self, keys: &[&str], kind: SpawnKind) {
        for key in keys {
            self.starting.insert(key.to_string(), kind);
            self.view.pending.insert(key.to_string(), kind.into());
        }
    }

    /// How such a worker tells the board how far it is.
    fn worker_report(&self, kind: SpawnKind) -> impl FnMut(&str, StartUpdate) + Send + 'static {
        let tx = self.start_tx.clone();
        let keymap = self.view.keymap.clone();
        let aliases = self.view.machine_aliases.clone();
        move |key: &str, update: StartUpdate| {
            let key = key.to_string();
            let _ = tx.send(match update {
                StartUpdate::Preparing(step) => WorkerUpdate::Preparing { key, step },
                StartUpdate::Finished(result) => {
                    let outcome = match result {
                        Ok(outcome) => Ok(Some(*outcome)),
                        // Whoever cancelled it knows.
                        Err(error) if is_cancelled_start(&error) => Ok(None),
                        Err(error) => Err(ui::explain_elsewhere(&aliases, &error, &keymap)),
                    };
                    WorkerUpdate::Finished(Box::new(StartResult {
                        key,
                        kind,
                        outcome,
                        warnings: Vec::new(),
                    }))
                }
            });
        }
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
                ui::status_label(item.column())
            ));
            return;
        }
        if self.is_joined() {
            self.change_elsewhere(&key, ChangeAction::Accept);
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
        let aliases = self.view.machine_aliases.clone();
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
            let _ = tx.send(accepted(key, moved, &aliases, &keymap));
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

        let elsewhere = self.view.selected_item().cloned();
        let elsewhere = elsewhere.map(|item| agent_elsewhere(&self.store, &item));
        let is_elsewhere = match elsewhere.transpose() {
            Ok(dispatch) => dispatch.flatten().is_some(),
            Err(error) => {
                let why = self.explain(&error);
                self.view.error(StatusText::verbatim(why));
                return;
            }
        };
        if agent.is_none() && !is_elsewhere {
            self.view.error(status_text!(
                "{} has no linked agent; press s to start it or L to link one",
                key
            ));
            return;
        }

        let text = self.prompt_drafts.get(&key).cloned().unwrap_or_default();
        let mut form = PromptForm::new(key.clone(), text);
        if let Some(FormDraft::Prompt {
            item_key,
            text: saved,
        }) = self.saved_draft(&drafts::prompt_key(&key))
            && item_key == key
        {
            // `opened_with` stays the text without a draft, so the restored one
            // is kept until the human changes it back to that.
            form.text = saved;
        }
        self.view.prompt_form = Some(form);
        self.view.clear_form_problem(Modal::PromptForm);
        self.view.info(status_text!("prompt: type a message"));
    }

    pub(super) fn submit_prompt(&mut self) {
        self.view.clear_form_problem(Modal::PromptForm);
        let Some(form) = &self.view.prompt_form else {
            return;
        };
        if form.text.trim().is_empty() {
            self.form_failed(
                Modal::PromptForm,
                status_text!("prompt: a message is required"),
                None,
            );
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
        self.discard_draft(&drafts::prompt_key(&key));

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
            let sent = Store::open_default()
                .map_err(anyhow::Error::from)
                .and_then(|mut store| send_prompt(&mut store, &board, &key, &form.text, None));
            let _ = tx.send(match sent {
                Ok(Prompted::PassedOn(sent)) => WorkerUpdate::PassedOn(sent),
                Ok(Prompted::Arrived(outcome)) => {
                    let result = Ok(outcome);
                    WorkerUpdate::Prompted { key, result }
                }
                Err(error) => {
                    let result = Err(error);
                    WorkerUpdate::Prompted { key, result }
                }
            });
        });
    }

    /// A message is on its way to an agent on another Machine.
    fn finish_passing_on(&mut self, sent: &PassedOn) {
        self.starting.remove(&sent.key);
        self.view.pending.remove(&sent.key);
        self.reload_requested = true;
        self.prompt_drafts.remove(&sent.key);
        self.report(StatusText::in_board(&self.view, &sent.message()), false);
    }

    /// Say which messages did not get to an agent on another Machine since the last look. `p`
    /// brings back what was written, unless there is something newer.
    pub(super) fn report_undelivered_prompts(&mut self) {
        let before = self.last_undelivered;
        let since = before.unwrap_or(0);
        // What cannot be read now is still news with the next reload.
        let Ok(prompts) = self.store.undelivered_prompts_after(self.board.id, since) else {
            return;
        };
        self.last_undelivered = Some(prompts.last().map_or(since, |last| last.event_id));
        if before.is_none() {
            return;
        }
        let mut texts = Vec::new();
        for prompt in prompts {
            let note = EventKind::PromptNotDelivered.read_note(&prompt.note);
            let note = note.map_or(prompt.note, |note| {
                StatusText::in_board(&self.view, &note).to_string()
            });
            texts.push(status_text!("{}: {}", prompt.key, note));
            if let Some(text) = prompt.text {
                self.prompt_drafts.entry(prompt.key).or_insert(text);
            }
        }
        if !texts.is_empty() {
            self.report(StatusText::joined(&texts, " | "), true);
        }
    }

    /// Say what the agents of the board have left running since the last look, because it could
    /// not be ended, or because it may not be theirs.
    pub(super) fn report_leftovers(&mut self) {
        let before = self.last_leftovers;
        let since = before.unwrap_or(0);
        let Ok(kept) = self.store.leftovers_kept_after(self.board.id, since) else {
            return;
        };
        self.last_leftovers = Some(kept.last().map_or(since, |last| last.event_id));
        if before.is_none() || kept.is_empty() {
            return;
        }
        let texts = kept.into_iter().map(|kept| {
            let note = EventKind::LeftoversKept.read_note(&kept.note);
            let note = note.map_or(kept.note, |note| ui::translate(&note));
            status_text!("{}: {}", kept.key, note)
        });
        let texts: Vec<StatusText> = texts.collect();
        self.report(StatusText::joined(&texts, " | "), true);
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

    use super::{shortened, status_text};
    use crate::config::Config;
    use crate::domain::{Assignment, EventKind, Message, QueuedStart, Status, Waiting, event_note};
    use crate::service::{
        PreparationStep, PromptOutcome, QueueFor, QueuedAgent, Refusal, StartUpdate, prompt_item,
        queue_starts,
    };
    use crate::store::Store;
    use crate::tui::app::forms::{DropdownTarget, StartField, StartForm, StartMode};
    use crate::tui::app::test_support::*;
    use crate::tui::app::{App, Keymap, SpawnKind, StartResult, WorkerUpdate};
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
            .create_item(app.board.id, &sample_new_item("fourth"), None)
            .expect("item");
        mark(&mut app, &["S-1", "S-3", "S-4"]);

        app.handle_key(KeyCode::Char('s'), KeyModifiers::NONE);

        assert!(app.view.start_form.is_none());
        assert!(app.view.status_is_error);
        let status = &app.view.status;
        assert!(status.contains("S-3 is Backlog"), "{status}");
        assert!(status.contains("S-4 is Backlog"), "{status}");
        assert!(!status.contains('\n'), "{status}");
        assert_eq!(app.view.marked.len(), 3, "the marks stay for another try");
    }

    /// S-2 depends on S-1, and both are marked.
    #[test]
    fn the_start_form_says_which_items_have_to_wait() {
        let mut app = app_with_ready_items();
        app.store
            .add_dependency(app.board.id, "S-2", "S-1")
            .expect("dependency");
        load_all_items(&mut app);
        mark(&mut app, &["S-2", "S-1"]);
        let plan = |app: &App| {
            let form = app.view.start_form.as_ref().expect("start form");
            let plan = form.plan.iter();
            plan.map(|planned| format!("{} {}", planned.key, planned.outlook()))
                .collect::<Vec<_>>()
        };

        press(&mut app, KeyCode::Char('s'));
        assert_eq!(plan(&app), ["S-1 starts now", "S-2 waits for S-1"]);
        let queue = app.store.start_queue(app.board.id).expect("queue");
        assert!(queue.is_empty(), "nothing happens before it is confirmed");

        // It keeps up with the board while it is open.
        for status in [Status::InProgress, Status::Review, Status::Done] {
            app.store
                .move_item(app.board.id, "S-1", status)
                .expect("move");
        }
        app.refresh_start_form();
        assert_eq!(plan(&app), ["S-1 starts now", "S-2 waits for S-1"]);
        app.view.start_form.as_mut().expect("form").item_keys = vec!["S-2".to_string()];
        app.refresh_start_form();
        assert_eq!(plan(&app), ["S-2 starts now"]);

        // A dry run shows the briefs of those that start, and why the others do not.
        app.config = toml::from_str("[wip_limits]\nin_progress = 0\n").expect("config");
        app.view.start_form.as_mut().expect("form").dry_run = true;
        app.run_start();
        let preview = app.view.prompt_preview.take().expect("preview");
        assert_eq!(preview.text, "S-2: waits until In Progress has room");
        let queue = app.store.start_queue(app.board.id).expect("queue");
        assert!(queue.is_empty(), "a dry run queues nothing");
    }

    #[test]
    fn an_item_that_has_to_wait_is_queued_and_can_leave_the_queue_again() {
        let mut app = app_with_ready_items();
        app.store
            .add_dependency(app.board.id, "S-2", "S-1")
            .expect("dependency");
        load_all_items(&mut app);
        app.select_item("S-2");

        press(&mut app, KeyCode::Char('s'));
        let form = app.view.start_form.as_mut().expect("start form");
        assert!(form.only_queues());
        form.agent_kind = "codex".to_string();
        form.field = StartField::Start;
        press(&mut app, KeyCode::Enter);

        assert!(app.view.start_form.is_none(), "{}", app.view.status);
        assert_eq!(app.view.status, "queued to start by itself: S-2");
        assert!(!app.view.status_is_error && app.reload_requested);
        assert!(app.starting.is_empty(), "no worker starts it");
        let queue = app.store.start_queue(app.board.id).expect("queue");
        assert_eq!(queue[0].0, "S-2");
        assert_eq!(queue[0].1.agent, "codex");

        // The same key shows what it waits for.
        press(&mut app, KeyCode::Char('s'));
        assert!(app.view.start_form.is_none());
        let screen = screen(&app);
        for shown in [
            "Waiting to be started",
            "queued to start · waits for S-1",
            "codex",
            "stays Ready",
        ] {
            assert!(screen.contains(shown), "{shown}: {screen}");
        }
        press(&mut app, KeyCode::Char('f'));
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.view.status, "S-2: it stays in the queue");
        press(&mut app, KeyCode::Char('s'));
        press(&mut app, KeyCode::Char('c'));
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(
            app.view.status,
            "S-2: taken out of the queue; it stays Ready"
        );
        let queue = app.store.start_queue(app.board.id).expect("queue");
        assert!(queue.is_empty());
        let item = app.store.get_item(app.board.id, "S-2").unwrap().unwrap();
        assert_eq!(item.status, Status::Ready);
    }

    /// A board on which S-1 and S-2 have to wait for S-3, both marked. No agent starts, so
    /// nothing needs Herdr.
    fn app_with_marked_items_that_wait() -> App {
        let mut app = app_with_ready_items();
        for key in ["S-1", "S-2"] {
            app.store
                .add_dependency(app.board.id, key, "S-3")
                .expect("dependency");
        }
        load_all_items(&mut app);
        mark(&mut app, &["S-1", "S-2"]);
        app
    }

    /// Put an item into the queue, as another process does.
    fn queue_elsewhere(app: &mut App, key: &str) {
        let agent = QueuedAgent::from_config(&app.config, None);
        let (store, board, config) = (&mut app.store, &app.board, &app.config);
        queue_starts(
            store,
            board,
            config,
            &[key.to_string()],
            QueueFor::Usual,
            &agent,
        )
        .expect("queue");
    }

    /// The same for one whose agent some process is starting.
    fn start_elsewhere(app: &mut App, key: &str) {
        app.store
            .remove_dependency(app.board.id, key, "S-3")
            .expect("dependency");
        queue_elsewhere(app, key);
        assert!(queue(app)[0].1.is_starting());
    }

    fn queue(app: &App) -> Vec<(String, QueuedStart)> {
        app.store.start_queue(app.board.id).expect("queue")
    }

    /// The queue in short: the keys, and the agents.
    fn agents(app: &App) -> Vec<String> {
        let queue = queue(app).into_iter();
        queue
            .map(|(key, queued)| format!("{key} {}", queued.agent))
            .collect()
    }

    /// Start with codex, to tell it from what was in the queue before.
    fn confirm(app: &mut App) {
        let form = app.view.start_form.as_mut().expect("start form");
        form.agent_kind = "codex".to_string();
        form.field = StartField::Start;
        press(app, KeyCode::Enter);
    }

    #[test]
    fn what_is_queued_already_does_not_keep_the_other_marked_items_out() {
        let mut app = app_with_marked_items_that_wait();
        queue_elsewhere(&mut app, "S-1");
        let before = queue(&app);

        press(&mut app, KeyCode::Char('s'));
        let form = app.view.start_form.as_mut().expect("start form");
        assert_eq!(form.item_keys, ["S-1", "S-2"]);
        form.dry_run = true;
        let shown = screen(&app);
        for shows in [
            "Start S-2",
            "S-2  waits for S-3",
            "S-1  already queued · waits for S-3",
        ] {
            assert!(shown.contains(shows), "{shows}: {shown}");
        }
        app.run_start();
        let preview = app.view.prompt_preview.take().expect("preview");
        assert_eq!(
            preview.text,
            "S-2: waits for S-3\n\n---\n\nS-1: already queued · waits for S-3"
        );
        assert_eq!(queue(&app), before, "a dry run queues nothing");

        press(&mut app, KeyCode::Char('s'));
        confirm(&mut app);
        assert!(app.view.start_form.is_none(), "{}", app.view.status);
        assert_eq!(
            app.view.status,
            "queued to start by itself: S-2 · in the start queue already: S-1"
        );
        assert!(!app.view.status_is_error && app.starting.is_empty());
        assert!(app.view.marked.is_empty(), "`s` is about one item again");
        assert_eq!(agents(&app), ["S-1 claude", "S-2 codex"]);
        assert_eq!(queue(&app)[..1], before, "its place and its agent");
    }

    #[test]
    fn the_hint_about_marked_items_in_the_queue_leads_out_of_it() {
        let mut app = app_with_marked_items_that_wait();
        for key in ["S-1", "S-2"] {
            queue_elsewhere(&mut app, key);
        }
        app.select_item("S-2");

        press(&mut app, KeyCode::Char('s'));
        assert!(app.view.start_form.is_none() && app.view.round_dialog.is_none());
        let hint = "press Esc to clear the marks, then s on an item to take it out";
        assert!(app.view.status.ends_with(hint), "{}", app.view.status);
        assert!(app.view.status_is_error);

        for key in [KeyCode::Esc, KeyCode::Char('s')] {
            press(&mut app, key);
        }
        assert!(screen(&app).contains("Leave the queue"));
        for key in ['c', 'y'] {
            press(&mut app, KeyCode::Char(key));
        }
        assert_eq!(
            app.view.status,
            "S-2: taken out of the queue; it stays Ready"
        );
        assert_eq!(agents(&app), ["S-1 claude"]);
    }

    /// Each time once with a form that has noticed, and once with one that has not.
    #[test]
    fn the_queue_changes_while_the_start_form_is_open() {
        type Change = fn(&mut App);
        struct Case {
            what: &'static str,
            before: Change,
            meanwhile: Change,
            /// What is in the queue once the form is confirmed.
            queue: &'static [&'static str],
        }
        let cases = [
            Case {
                what: "S-1 enters the queue",
                before: |_| (),
                meanwhile: |app| queue_elsewhere(app, "S-1"),
                queue: &["S-1 claude", "S-2 codex"],
            },
            Case {
                what: "S-1 is being started, by this board",
                before: |_| (),
                meanwhile: |app| {
                    start_elsewhere(app, "S-1");
                    app.starting.insert("S-1".to_string(), SpawnKind::Start);
                },
                queue: &["S-1 claude", "S-2 codex"],
            },
            Case {
                what: "S-1 is taken out of the queue",
                before: |app| queue_elsewhere(app, "S-1"),
                meanwhile: |app| {
                    let id = queue(app)[0].1.id;
                    assert!(app.store.unqueue_start(id, None).expect("unqueue"));
                },
                queue: &["S-1 codex", "S-2 codex"],
            },
            Case {
                what: "the agent of S-1 is at work",
                before: |app| start_elsewhere(app, "S-1"),
                meanwhile: |app| {
                    app.store
                        .move_item(app.board.id, "S-1", Status::InProgress)
                        .expect("move");
                },
                queue: &["S-2 codex"],
            },
        ];
        for Case {
            what,
            before,
            meanwhile,
            queue,
        } in cases
        {
            for notices in [true, false] {
                let mut app = app_with_marked_items_that_wait();
                before(&mut app);
                press(&mut app, KeyCode::Char('s'));
                meanwhile(&mut app);
                if notices {
                    // It is read again more than once while the form is open.
                    app.refresh_start_form();
                    app.refresh_start_form();
                }
                let was_starting = app.starting.len();

                confirm(&mut app);

                let status = &app.view.status;
                assert!(app.view.start_form.is_none(), "{what}: {status}");
                assert!(!app.view.status_is_error, "{what}: {status}");
                assert_eq!(agents(&app), queue, "{what}, {notices}");
                assert_eq!(app.starting.len(), was_starting, "{what}: once");
                assert!(app.view.marked.is_empty(), "{what}");
            }
        }
    }

    /// All of them have entered the queue while the form was open.
    #[test]
    fn a_start_form_with_nothing_left_to_start_says_how_to_leave_the_queue() {
        let mut app = app_with_marked_items_that_wait();
        press(&mut app, KeyCode::Char('s'));
        for key in ["S-1", "S-2"] {
            queue_elsewhere(&mut app, key);
        }
        confirm(&mut app);
        assert!(app.view.start_form.is_none());
        assert!(
            app.view.status.contains("press Esc to clear the marks"),
            "{}",
            app.view.status
        );
        assert_eq!(agents(&app), ["S-1 claude", "S-2 claude"]);

        // Without marks, `s` is enough.
        let mut app = app_with_marked_items_that_wait();
        app.view.marked.clear();
        app.select_item("S-1");
        press(&mut app, KeyCode::Char('s'));
        queue_elsewhere(&mut app, "S-1");
        confirm(&mut app);
        assert_eq!(
            app.view.status,
            "S-1 is in the start queue already; press s to take it out of the queue"
        );
        press(&mut app, KeyCode::Char('s'));
        assert!(app.view.round_dialog.is_some());

        // Nothing is left of the form if its only item is at work by now.
        let mut app = app_with_marked_items_that_wait();
        mark(&mut app, &["S-1"]);
        press(&mut app, KeyCode::Char('s'));
        start_elsewhere(&mut app, "S-1");
        app.refresh_start_form();
        app.store
            .move_item(app.board.id, "S-1", Status::InProgress)
            .expect("move");
        app.refresh_start_form();
        confirm(&mut app);
        assert_eq!(
            app.view.status,
            "start: S-1 is In Progress; move it to Ready before starting"
        );
    }

    #[test]
    fn a_question_about_the_queue_ends_when_the_item_starts() {
        let mut app = app_with_ready_items();
        app.store
            .add_dependency(app.board.id, "S-2", "S-1")
            .expect("dependency");
        let keys = ["S-2".to_string()];
        let agent = QueuedAgent::from_config(&app.config, None);
        let (store, board) = (&mut app.store, &app.board);
        let queued =
            queue_starts(store, board, &app.config, &keys, QueueFor::Usual, &agent).expect("queue");
        let id = queued[0].1.id;
        load_all_items(&mut app);
        app.select_item("S-2");
        press(&mut app, KeyCode::Char('s'));
        press(&mut app, KeyCode::Char('c'));
        assert!(app.view.round_dialog.as_ref().expect("dialog").confirms);

        app.store
            .remove_dependency(app.board.id, "S-2", "S-1")
            .expect("dependency");
        assert!(app.store.claim_start(app.board.id, id, None, 0).unwrap());
        app.refresh_round_dialog();
        let dialog = app.view.round_dialog.as_ref().expect("dialog");
        assert!(!dialog.confirms && dialog.round.is_open());
        assert!(screen(&app).contains("Starting its agent"));

        // The start fails, and the dialog says so.
        assert!(app.store.fail_queued_start(id, "no such file").unwrap());
        app.refresh_round_dialog();
        let screen = screen(&app);
        assert!(screen.contains("its agent was not started"), "{screen}");
        press(&mut app, KeyCode::Char('c'));
        press(&mut app, KeyCode::Esc);
        assert!(app.view.round_dialog.is_none() && !app.should_quit);
    }

    /// Whoever cancelled it has been told so already.
    #[test]
    fn a_cancelled_start_is_not_reported_as_a_failure() {
        let mut app = test_app();
        app.starting.insert("S-1".to_string(), SpawnKind::Start);
        let mut report = app.worker_report(SpawnKind::Start);
        app.view.info(status_text!(
            "{}: taken out of the queue; it stays Ready",
            "S-1"
        ));
        let key = "S-1".to_string();
        let cancelled = Refusal::StartCancelled { key }.into();
        report("S-1", StartUpdate::Finished(Err(cancelled)));
        app.poll_start_results();
        assert!(app.starting.is_empty() && app.reload_requested);
        let status = &app.view.status;
        assert_eq!(*status, "S-1: taken out of the queue; it stays Ready");
        assert!(!app.view.status_is_error);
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
        let list = r#"{"result":{"agents":[{"agent":"claude","name":"dev","pane_id":"w1:p1","agent_status":"idle"}]}}"#;
        let agent = r#"{"result":{"agent":{"agent":"claude","name":"dev"}}}"#;
        herdr_running(
            dir.path(),
            &format!(
                "if [ \"$1 $2\" = \"agent list\" ]; then echo '{list}'; else echo '{agent}'; fi"
            ),
        );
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
    fn a_review_form_has_the_fallback_until_an_agent_is_chosen() {
        let mut app = app_with_ready_items();
        for status in [Status::InProgress, Status::Review] {
            let moved = app.store.move_item(app.board.id, "S-1", status);
            moved.expect("move");
        }
        load_all_items(&mut app);
        let config = "[review]\nagent = \"codex\"\nfallback_agent = \"pi\"\n";
        app.config = toml::from_str(config).expect("config");
        app.select_item("S-1");
        app.open_review_form();
        let form = app.view.start_form.as_ref().expect("form");
        assert_eq!(form.agent_kind, "codex");
        assert_eq!(form.fallback.as_deref(), Some("pi"));

        // Whoever picks an agent means it, even if it is the same.
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        let form = app.view.start_form.as_ref().expect("form");
        assert_eq!(form.agent_kind, "codex");
        assert_eq!(form.fallback, None);
    }

    #[test]
    fn start_form_picks_the_agent_from_a_dropdown() {
        let mut app = test_app();
        app.view.start_form = Some(StartForm {
            item_keys: vec!["S-1".to_string()],
            agent_kind: "claude".to_string(),
            fallback: None,
            dry_run: false,
            field: StartField::Agent,
            mode: StartMode::Start,
            plan: Vec::new(),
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

    /// Ending them takes seconds. By then, whoever has cancelled the item does something else.
    #[test]
    fn the_board_says_once_which_programs_of_an_agent_still_run() {
        let mut app = app_with_ready_items();
        let record = |app: &mut App, key: &str, template, programs: &str| {
            let note = Message::new(template, [programs.to_string()]).to_string();
            let kind = match template {
                event_note::LEFTOVERS_ENDED => EventKind::LeftoversEnded,
                _ => EventKind::LeftoversKept,
            };
            let recorded = app
                .store
                .record_item_event(app.board.id, key, kind, Some(&note));
            recorded.expect("record");
        };
        let unsure = event_note::LEFTOVERS_UNSURE;
        record(&mut app, "S-1", unsure, "yes (PID 7)");
        app.reload();
        assert_eq!(app.view.status, "", "it is in the history");

        record(&mut app, "S-1", event_note::LEFTOVERS_ENDED, "node (2)");
        app.reload();
        assert_eq!(app.view.status, "", "nobody has to do anything");

        record(&mut app, "S-1", unsure, "yes (PID 8)");
        record(&mut app, "S-2", event_note::LEFTOVERS_STUCK, "node (PID 9)");
        ui::in_chinese(|| app.reload());
        assert_eq!(
            app.view.status,
            "S-1：这些程序仍在运行，因为不能确定是这个工作项的 Agent 启动的：yes (PID 8) | \
             S-2：Agent 留下的这些程序结束不了，仍在运行：node (PID 9)"
        );
        assert!(app.view.status_is_error);

        app.view.clear_status();
        app.reload();
        assert_eq!(app.view.status, "");
    }

    #[test]
    fn a_notice_that_an_agent_waits_names_the_keys_from_the_config() {
        let mut app = test_app();
        let keys: std::collections::HashMap<String, String> = [("focus", "g"), ("review", "x")]
            .map(|(name, key)| (name.to_string(), key.to_string()))
            .into();
        app.view.keymap = Keymap::from_config(&keys);
        let waiting = Waiting {
            assignment: Assignment::Review,
            agent: "codex".to_string(),
            repo: "~/demo".to_string(),
        };
        let notice = crate::service::auto_review::Notice::Stopped {
            key: "S-1".to_string(),
            why: waiting.to_string(),
        };
        let text = app.notice(&notice);
        assert!(text.contains("(`g` on the board)"), "{text}");
        assert!(text.contains("(`x`)"), "{text}");
        assert!(!text.contains("(`f`"), "{text}");
        let chinese = ui::in_chinese(|| app.notice(&notice).to_string());
        assert!(chinese.contains("看板上按 `g`"), "{chinese}");
        assert!(chinese.contains("（`x`）"), "{chinese}");
    }
}
