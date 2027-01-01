//! Completion Reports that other Machines have sent to this one, the Main Machine, on their way
//! into Review.
//!
//! A report stays a message that waits until it is dealt with. So whatever ends a process,
//! nothing is lost, and what the Machine has written about the item after it waits as well.
//! Every step with the Hub calls [`begin`], which opens a tab for each report that has arrived:
//! `item take-in` ([`run`]) gets the commits out of the Bundle and has
//! [`take_in`](super::incoming::take_in) do the rest. That can take minutes, because it prepares
//! the worktree, and neither the messages nor other reports have to wait for it.
//!
//! What goes wrong is recorded with the message, and the next step tries again after a pause.
//! A human can also do so at once ([`take_in_by_hand`]).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::anyhow;
use jiff::Timestamp;

use super::MoveOutcome;
use super::auto_review::tab::{self, Alive};
use super::bundle::{Bundle, BundleError, Destination, receive};
use super::incoming::{guard_report, prepare_again, take_in};
use super::live_connection;
use super::messages::files::Files;
use super::messages::name_of;
use super::notify::{notification_title, notify};
use super::queue::is_gone;
use super::refusal::Refusal;
use super::start::{create_side_tab, item_label};
use super::start_queue::repository;
use crate::config::Config;
use crate::domain::{
    Board, DodCheckResult, Failure, FailureKind, Incoming, Item, Message, Outcome, REPORT,
    ReportPayload, Status, event_note, short_commit,
};
use crate::herdr::Herdr;
use crate::hub::is_sha256;
use crate::store::{IncomingReport, NewReport, Store, StoreError};

/// What has become of a report.
#[derive(Debug)]
pub enum TakenIn {
    /// The item is in Review with it.
    InReview(Box<MoveOutcome>),
    /// It has no effect, for this reason, which is in the history as well.
    NotUsed(String),
}

/// A report that is not dealt with yet.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ArrivedReport {
    /// The Machine that it is from.
    pub machine: String,
    pub sent_at: String,
    /// Why it could not be dealt with the last time.
    pub problem: Option<String>,
}

/// Name of the lock that shows that some process deals with a report.
fn lock_name(attempt: i64) -> String {
    format!("report-{attempt}")
}

/// Whether the process of an attempt exists.
pub(super) fn is_at_work(store: &Store, attempt: i64) -> bool {
    Alive::is_held(store, &lock_name(attempt))
}

/// What a message of the kind [`REPORT`] contains. `None` if that is not what the protocol says.
pub(super) fn payload(message: &Incoming) -> Option<ReportPayload> {
    let report: ReportPayload = serde_json::from_value(message.payload.clone()).ok()?;
    (!report.summary.trim().is_empty()).then_some(report)
}

/// The reports whose turn it is and whose commits are here: at most one for each item, and only
/// if nothing that was written before it still waits.
fn next_reports(store: &Store) -> anyhow::Result<Vec<Incoming>> {
    let files = Files::of(store)?;
    let has_file = |message: &Incoming| {
        let file = message.file.as_deref();
        file.is_none_or(|name| is_sha256(name) && files.has(name))
    };
    let mut topics = HashSet::new();
    let mut waiting = store.waiting_messages()?;
    waiting.retain(|message| {
        topics.insert(message.topic()) && message.kind == REPORT && has_file(message)
    });
    Ok(waiting)
}

fn next_report_of(store: &Store, item: &Item) -> anyhow::Result<Option<Incoming>> {
    for message in next_reports(store)? {
        if store
            .item_of_message(&message)?
            .is_some_and(|it| it.id == item.id)
        {
            return Ok(Some(message));
        }
    }
    Ok(None)
}

/// The reports for the items of a board that are not dealt with yet, per item id, for whoever
/// looks at the items.
pub fn arrived_reports(
    store: &Store,
    board: &Board,
) -> anyhow::Result<HashMap<i64, ArrivedReport>> {
    let mut arrived = HashMap::new();
    // Only a file has messages.
    if store.path().is_none() {
        return Ok(arrived);
    }
    for message in next_reports(store)? {
        let item = store.item_of_message(&message)?;
        if let Some(item) = item.filter(|item| item.board_id == board.id) {
            let report = ArrivedReport {
                machine: name_of(store, &message.from)?,
                sent_at: message.sent_at,
                problem: message.problem.map(|problem| problem.text),
            };
            arrived.insert(item.id, report);
        }
    }
    Ok(arrived)
}

/// The keys of the items of a board that are not in Review yet because their report has to wait.
/// It is up to the human to see to it, although the next step also tries again.
pub(super) fn held_up(store: &Store, board: &Board) -> anyhow::Result<Vec<String>> {
    let mut held_up = Vec::new();
    if store.path().is_none() {
        return Ok(held_up);
    }
    for message in next_reports(store)? {
        if message.problem.is_some()
            && let Some(item) = store.item_of_message(&message)?
            && item.board_id == board.id
            && matches!(item.status, Status::InProgress | Status::Blocked)
        {
            held_up.push(item.key);
        }
    }
    Ok(held_up)
}

/// Have the reports dealt with that have arrived, each in a tab of its own.
pub(super) fn begin(store: &mut Store, config: &Config) {
    // If the database cannot be read, the step meets the same problem and says so.
    for message in next_reports(store).unwrap_or_default() {
        // What cannot be recorded about one says nothing about the others.
        let _ = begin_one(store, config, &message);
    }
}

fn begin_one(store: &mut Store, config: &Config, message: &Incoming) -> anyhow::Result<()> {
    let Some((board, item)) = subject(store, message)? else {
        return Ok(());
    };
    let problem = message.problem.as_ref();
    if end_interrupted(store, &item)?
        || problem.is_some_and(|problem| !problem.wait(Timestamp::now()).is_zero())
    {
        return Ok(());
    }
    let Some(attempt) = store.begin_report_attempt(item.id, &message.id)? else {
        return Ok(());
    };
    if let Err(error) = open_tab(store, config, &board, &item, message, attempt) {
        // Whoever has failed to run a command in a tab has closed it.
        store.forget_report_attempt(attempt)?;
        let tells = config.notifications.enabled;
        has_to_wait(store, config, &board, &item, message, &error, tells)?;
    }
    Ok(())
}

fn subject(store: &Store, message: &Incoming) -> Result<Option<(Board, Item)>, StoreError> {
    let Some(item) = store.item_of_message(message)? else {
        return Ok(None);
    };
    let board = store.board_by_id(item.board_id)?;
    Ok(board.map(|board| (board, item)))
}

/// End the last attempt for an item if its process is gone. Returns whether it is still at it.
fn end_interrupted(store: &Store, item: &Item) -> anyhow::Result<bool> {
    let Some(attempt) = store.report_attempt(item.id)? else {
        return Ok(false);
    };
    let lock = lock_name(attempt.id);
    if !is_gone(store, &lock, Some(&attempt.begun_at)) {
        return Ok(true);
    }
    store.end_report_attempt(attempt.id)?;
    Alive::forget(store, &lock);
    Ok(false)
}

fn open_tab(
    store: &mut Store,
    config: &Config,
    board: &Board,
    item: &Item,
    message: &Incoming,
    attempt: i64,
) -> anyhow::Result<()> {
    let repo = repository(board)?;
    if is_current(store, item, message)? {
        // It would only find out the same.
        guard_report(store, item)?;
    }
    let herdr = Herdr::new();
    let label = format!("{} · take in", item_label(item));
    let mode = config.workspace_mode_for(&board.slug);
    let target = create_side_tab(store, &herdr, board, item, mode, repo, &label)?;
    let tab = target.tab_id.as_deref();
    store.set_report_attempt_tab(attempt, &target.workspace_id, tab)?;
    let attempt_id = attempt.to_string();
    tab::run(
        &herdr,
        board,
        &target,
        &["item", "take-in", &item.key, "--attempt", &attempt_id],
    )
}

/// Whether the item is still at the Machine that has sent the message, with the same Dispatch.
fn is_current(store: &Store, item: &Item, message: &Incoming) -> Result<bool, StoreError> {
    let open = store.open_dispatch(item.id)?;
    Ok(open.is_some_and(|open| {
        Some(open.id.as_str()) == message.dispatch() && open.machine_id == message.from
    }))
}

/// Deal with the report that a tab was opened for: `item take-in --attempt`. `None` if that is
/// not needed any more.
pub fn run(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    attempt: i64,
) -> anyhow::Result<Option<TakenIn>> {
    // Nobody looks at the tab.
    let tells = config.notifications.enabled;
    finish(store, board, config, key, attempt, tells)
}

fn finish(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    attempt: i64,
    tells: bool,
) -> anyhow::Result<Option<TakenIn>> {
    let item = find(store, board, key)?;
    // Once this is released, the next sync closes the tab.
    let _alive = Alive::hold_in_turn(store, &lock_name(attempt))?.ok_or_else(|| at_it(key))?;
    let open = store.report_attempt(item.id)?;
    let Some(open) = open.filter(|open| open.id == attempt) else {
        return Ok(None);
    };
    let report = next_report_of(store, &item)?.filter(|message| message.id == open.message);
    let dealt = report.map(|message| {
        let dealt = try_to(store, board, config, &item, &message, tells);
        if let Err(error) = &dealt {
            has_to_wait(store, config, board, &item, &message, error, tells)?;
        }
        dealt
    });
    store.end_report_attempt(attempt)?;
    // What was written after it can have its turn, and so can what is to be sent.
    live_connection::wake(store);
    dealt.transpose()
}

/// Deal at once with the report for an item that has arrived, however long the pause would still
/// be. If the item is in Review with one already, and only its worktree could not be prepared,
/// prepare that again and go on.
pub fn take_in_by_hand(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
) -> anyhow::Result<TakenIn> {
    let item = find(store, board, key)?;
    let Some(message) = next_report_of(store, &item)? else {
        let outcome = prepare_again(store, board, config, &item)?;
        let outcome = outcome.ok_or_else(|| {
            anyhow!("nothing that another machine has done for {key} waits to be taken in")
        })?;
        return Ok(TakenIn::InReview(Box::new(outcome)));
    };
    if end_interrupted(store, &item)? {
        return Err(at_it(key));
    }
    let attempt = store.begin_report_attempt(item.id, &message.id)?;
    let attempt = attempt.ok_or_else(|| at_it(key))?;
    // They read here what is wrong.
    let dealt = finish(store, board, config, key, attempt, false)?;
    dealt.ok_or_else(|| at_it(key))
}

fn find(store: &Store, board: &Board, key: &str) -> Result<Item, StoreError> {
    let item = store.get_item(board.id, key)?;
    item.ok_or_else(|| StoreError::ItemNotFound(key.to_string()))
}

fn at_it(key: &str) -> anyhow::Error {
    anyhow!("another process is taking in the work for {key}")
}

/// Why the commits of a report are not on the item's branch.
enum Failed {
    /// The Dispatch has ended.
    Late,
    /// No attempt can succeed with this Bundle.
    Unusable(BundleError),
    /// Another attempt may succeed.
    Now(anyhow::Error),
}

impl From<BundleError> for Failed {
    fn from(error: BundleError) -> Self {
        match error {
            BundleError::Failed(error) => Self::Now(error),
            BundleError::Damaged { .. }
            | BundleError::NotABundle
            | BundleError::OtherCommit { .. }
            | BundleError::MissingCommits(_) => Self::Unusable(error),
        }
    }
}

impl From<anyhow::Error> for Failed {
    fn from(error: anyhow::Error) -> Self {
        match error.downcast_ref() {
            Some(StoreError::DispatchOver(_)) => Self::Late,
            _ => Self::Now(error),
        }
    }
}

/// What a report has brought, and where.
struct Arrived<'a> {
    repo: &'a Path,
    report: &'a ReportPayload,
    /// The Bundle and its SHA-256.
    file: Option<(PathBuf, &'a str)>,
}

impl Arrived<'_> {
    fn receive(&self, to: Destination<'_>) -> Result<(), BundleError> {
        let bundle = self
            .file
            .as_ref()
            .map(|(file, sha256)| Bundle { file, sha256 });
        receive(self.repo, bundle, &self.report.commit, to)?;
        Ok(())
    }
}

/// Deal with a report that this process has got to itself. It can be interrupted anywhere, and
/// has the same effect when it is repeated: only its last step takes the message away. `tells`
/// is whether the human hears of a report that is of no use.
fn try_to(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
    message: &Incoming,
    tells: bool,
) -> anyhow::Result<TakenIn> {
    let from = name_of(store, &message.from)?;
    let report = payload(message).ok_or_else(|| anyhow!("the report cannot be read"))?;
    let files = Files::of(store)?;
    let file = message.file.as_deref();
    let arrived = Arrived {
        repo: repository(board)?,
        report: &report,
        file: file.map(|name| (files.path(name), name)),
    };

    let taken_in = if is_current(store, item, message)? {
        into_review(store, board, config, item, message, &arrived, &from)
    } else {
        Err(Failed::Late)
    };
    match taken_in {
        Ok(outcome) => {
            store.handle_message(&message.id, |_| Ok(Outcome::Done))?;
            Ok(TakenIn::InReview(Box::new(outcome)))
        }
        Err(Failed::Late) => keep(store, item, message, &arrived, &from),
        Err(Failed::Unusable(error)) => {
            let note = unusable(&from, &error);
            let key = &item.key;
            let text = format!("{key}: {note}; have its agent report again");
            not_used(store, item, message, &note, Outcome::Problem(text))?;
            if tells {
                let shown = unusable(config.display_name(&from), &error);
                let shown = format!("{key}: {shown}; have its agent report again");
                tell(config, board, &shown);
            }
            Ok(TakenIn::NotUsed(note))
        }
        Err(Failed::Now(error)) => Err(error),
    }
}

fn into_review(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
    message: &Incoming,
    arrived: &Arrived<'_>,
    from: &str,
) -> Result<MoveOutcome, Failed> {
    let ReportPayload {
        dispatch,
        summary,
        commit,
        checks,
        follow_ups,
        ..
    } = arrived.report;
    arrived.receive(Destination::Item(&item.key))?;
    let checks = checks.iter().cloned().map(|check| check.on(commit, from));
    let checks: Vec<DodCheckResult> = checks.collect();
    let report = IncomingReport {
        message: &message.id,
        dispatch,
        report: NewReport {
            summary,
            follow_ups,
        },
        checks: &checks,
    };
    Ok(take_in(store, board, config, &item.key, commit, report)?)
}

/// Keep what an earlier Dispatch has brought, without any effect on the item.
fn keep(
    store: &mut Store,
    item: &Item,
    message: &Incoming,
    arrived: &Arrived<'_>,
    from: &str,
) -> anyhow::Result<TakenIn> {
    let report = arrived.report;
    let to = Destination::Late {
        key: &item.key,
        dispatch: &report.dispatch,
    };
    let note = match arrived.receive(to) {
        Ok(()) => {
            let values = [
                from.to_string(),
                short_commit(&report.commit).to_string(),
                to.reference(),
                report.summary.trim().to_string(),
            ];
            Message::new(event_note::LATE_REPORT, values).to_string()
        }
        Err(BundleError::Failed(error)) => return Err(error),
        Err(error) => unusable(from, &error),
    };
    let outcome = Outcome::Ignored("it belongs to an earlier dispatch".to_string());
    not_used(store, item, message, &note, outcome)?;
    Ok(TakenIn::NotUsed(note))
}

fn unusable(from: &str, error: &BundleError) -> String {
    let values = [from.to_string(), error.to_string()];
    Message::new(event_note::UNUSABLE_REPORT, values).to_string()
}

fn not_used(
    store: &mut Store,
    item: &Item,
    message: &Incoming,
    note: &str,
    outcome: Outcome,
) -> Result<(), StoreError> {
    store.handle_message(&message.id, |handling| {
        handling.report_is_not_used(item.id, note)?;
        Ok(outcome)
    })?;
    Ok(())
}

/// Record why a report could not be dealt with, and until when to leave it alone. The human
/// hears of each reason once, if this `tells` them.
fn has_to_wait(
    store: &mut Store,
    config: &Config,
    board: &Board,
    item: &Item,
    message: &Incoming,
    error: &anyhow::Error,
    tells: bool,
) -> anyhow::Result<()> {
    let (key, from) = (&item.key, name_of(store, &message.from)?);
    let waiting = |from: &str| format!("the report of {key} from {from} has to wait: {error:#}");
    let text = waiting(&from);
    let before = message.problem.as_ref();
    let is_news = before.is_none_or(|before| before.text != text);
    let problem = Failure::after(before, Timestamp::now(), text, FailureKind::Temporary);
    store.message_has_to_wait(&message.id, &problem)?;
    if tells && is_news && !is_over_soon(error) {
        tell(config, board, &waiting(config.display_name(&from)));
    }
    Ok(())
}

/// Whether it only waits for something that ends by itself.
fn is_over_soon(error: &anyhow::Error) -> bool {
    let merge = matches!(error.downcast_ref(), Some(StoreError::BeingMerged { .. }));
    let worktree = matches!(
        error.downcast_ref(),
        Some(Refusal::WorktreesBusy { .. } | Refusal::BeingPrepared { .. })
    );
    merge || worktree
}

fn tell(config: &Config, board: &Board, text: &str) {
    // `hub status` and `item show` have it as well.
    let title = notification_title(Some(&board.name));
    let _ = notify(&config.notifications, &title, text);
}
