//! The one place that moves items between statuses.
//!
//! A move is more than a status update: dependency guards, the Definition of
//! Done gate, the finalize gate, WIP and uncommitted-work warnings, and the
//! Herdr badge/tab side effects all belong to it. The CLI and the TUI used to
//! repeat this sequence and drifted apart; both now call [`move_one`],
//! [`move_many`], [`block_item`], [`unblock_item`] or [`report_completion`] and only render the
//! [`MoveOutcome`].

use std::slice;

use anyhow::anyhow;

use crate::config::{Config, WorkspaceMode};
use crate::domain::{
    AutoReview, Board, CheckState, DodCheckResult, Enforce, EventKind, Item, ItemFinalize, Message,
    NextStep, Status,
};
use crate::herdr::Herdr;
use crate::store::{IncomingReport, NewReport, Store, StoreError};

use super::auto_review::{self, Notice};
use super::badges::{refresh_after_link_change, refresh_item_badges, refresh_workspace_summary};
use super::check_queue::{self, Runner};
use super::dod::{Checks, OnFailure, PassedChecks};
use super::finalize::{FinalizeOptions, Merge, request_finalize, tip_to_accept};
use super::live_connection;
use super::messages::name_of;
use super::notify::{Undelivered, announce};
use super::queue;
use super::received;
use super::refusal::Refusal;
use super::release::{LeftOpen, release_managed_tab};
use super::report_back::report_back;
use super::start::StartOutcome;
use super::sync::HandBack;
use super::warnings as own_warnings;
use super::wip_limits::{ExceededLimit, exceeded_by_move, exceeded_by_work};
use super::workspaces::close_cancelled;
use super::worktree::{mode_of_the_work_in, uncommitted_review_warning};

#[derive(Debug, Clone, Copy, Default)]
pub struct MoveOptions {
    /// Skip the dependency guard, the DoD gate and the finalize gate.
    pub force: bool,
    /// Take back the last move. The item only goes back to where it was, so the
    /// dependency guard and the DoR gate do not apply, and nothing is bypassed.
    pub undo: bool,
    /// Leave Herdr alone (badges, tabs). Used by tests and dry contexts.
    pub skip_herdr: bool,
    /// For a move to Done: the Automatic Review that accepts the item. Without
    /// one, a human does.
    pub accepting: Option<i64>,
    /// If the item gets to Review, have no Automatic Review begin. For what another Machine asks
    /// for: that is not to start an agent (ADR 0008).
    pub unreviewed: bool,
    /// Told how many other runs of checks come first while the DoD gate waits for its turn,
    /// whenever that has changed.
    pub say_ahead: Option<fn(u32)>,
}

/// What a move did, for a front end to render.
#[derive(Debug, Default)]
pub struct MoveOutcome {
    /// Items after the move. Empty when a finalizer takes over, now or later.
    pub items: Vec<Item>,
    /// Non-fatal notices: WIP limits, uncommitted work, DoD failures in
    /// `warn` mode, a forced bypass.
    pub warnings: Vec<Message>,
    /// Set when Review -> Done started a finalizer instead of moving. The
    /// one-time token has already been stripped from its prompt.
    pub finalize_started: Option<StartOutcome>,
    /// Set when the item waits in the Merge Queue instead, because another one is being
    /// merged.
    pub merge_queued: Option<ItemFinalize>,
    /// DoD check runs performed by the gate, keyed by item.
    pub dod_checks: Vec<(String, Vec<DodCheckResult>)>,
    /// What Automatic Review did about items that entered Review, and whose turn it is to
    /// be merged.
    pub review_notices: Vec<Notice>,
    /// What the items had in another Herdr session.
    pub left_open: LeftOpen,
    /// The Main Machine that the report goes to and that goes on with the item, if this
    /// computer is not it.
    pub reported_to: Option<String>,
}

impl MoveOutcome {
    /// Add warnings that carry their English text and, where it is our own, a
    /// template that the TUI translates.
    pub(super) fn warn(&mut self, warnings: impl IntoIterator<Item = Message>) {
        for warning in warnings {
            #[cfg(test)]
            own_warnings::assert_known(&warning);
            self.warnings.push(warning);
        }
    }
}

/// Move one item, running every guard and side effect.
pub fn move_one(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    target: Status,
    options: MoveOptions,
) -> anyhow::Result<MoveOutcome> {
    move_one_telling(store, board, config, key, target, options, None)
}

/// Told that something has begun that can take minutes, and what: nothing that is known at once
/// speaks against the change any more. It may be told of several, one after the other.
pub(super) type Begun<'a, 'b> = &'a mut (dyn FnMut(NextStep) + 'b);

/// [`move_one`] for somebody who does not wait until it is over. To them, checks that are still to
/// run say nothing new if the item is refused in any case.
pub(super) fn move_one_telling(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    target: Status,
    options: MoveOptions,
    mut begun: Option<Begun<'_, '_>>,
) -> anyhow::Result<MoveOutcome> {
    let before = store
        .get_item(board.id, key)?
        .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
    let unguarded = options.force || options.undo;
    guard_blockers(store, board, &before.key, target, unguarded)?;

    guard_reported(store, &before, target)?;

    let mut outcome = MoveOutcome::default();
    if enters_ready(&before, target) && !options.undo {
        dor_gate(store, board, config, &before, options.force, &mut outcome)?;
    }
    if accepts_done(&before, target) {
        // Before the checks. For an Automatic Review, `confirm` looks after them.
        let accepted = match options.accepting {
            Some(_) => None,
            None => tip_to_accept(board, &before),
        };
        if options.accepting.is_none() {
            if !options.force {
                store.guard_decided_here(&before)?;
                store.guard_not_queued(&before)?;
            }
            // The checks may take minutes, in which a verdict must not return it, and
            // a Finalizer that had stopped must not merge it.
            store.take_over_item(before.id)?;
        }
        let telling = begun.as_deref_mut();
        dod_gate(
            store,
            board,
            config,
            &before,
            options,
            &mut outcome,
            telling,
        )?;
        if let Some(id) = options.accepting {
            auto_review::confirm(store, board, config, &before, id)?;
        }

        if !options.force
            && let Some(finalizer) = FinalizeOptions::from_config(config, board, None)
        {
            let finalizer = FinalizeOptions {
                auto_review: options.accepting,
                accepted,
                ..finalizer
            };
            let merge = request_merge_telling(
                store,
                board,
                config,
                &before,
                &finalizer,
                &mut outcome,
                begun,
            )?;
            match merge {
                Some(Merge::Started(mut started)) => {
                    // Never hand the finalizer's token back to a front end.
                    started.prompt.clear();
                    // The human hears it now, and not only the Finalizer after the merge.
                    outcome.left_open.append(started.left_open.clone());
                    outcome.finalize_started = Some(*started);
                    return Ok(outcome);
                }
                Some(Merge::Queued(queued)) => {
                    outcome.merge_queued = Some(*queued);
                    return Ok(outcome);
                }
                None => {}
            }
        }
    }

    let hand_back = begin_hand_back(store, slice::from_ref(&before), target, options);
    let mut after = match options.accepting {
        Some(id) => store.accept_reviewed(board.id, key, id)?,
        None if options.undo => store.undo_move(board.id, key, target)?,
        None if options.unreviewed => store.move_unreviewed(board.id, key, target)?,
        None => store.move_item(board.id, key, target)?,
    };
    if let Some(hand_back) = hand_back {
        let warnings = hand_back.finish(store, slice::from_mut(&mut after), config);
        outcome.warn(warnings);
    }
    if target == Status::Review && !options.unreviewed {
        request_auto_review(store, board, config, &after, &mut outcome);
    }
    settle_move(store, board, config, before, after, options, &mut outcome);
    start_auto_review(store, board, config, options, &mut outcome);
    if !options.skip_herdr {
        merge_next(store, board, config, &mut outcome);
    }
    announce_news(store, board, config, &mut outcome);
    Ok(outcome)
}

/// Have `item` merged, or wait for its turn: [`request_finalize`], and what follows from
/// it for the others in the Merge Queue.
pub fn request_merge(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
    options: &FinalizeOptions,
    outcome: &mut MoveOutcome,
) -> anyhow::Result<Option<Merge>> {
    request_merge_telling(store, board, config, item, options, outcome, None)
}

fn request_merge_telling(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
    options: &FinalizeOptions,
    outcome: &mut MoveOutcome,
    begun: Option<Begun<'_, '_>>,
) -> anyhow::Result<Option<Merge>> {
    let settings = config.finalize_for(&board.slug);
    let merge = request_finalize(store, board, item, &settings, options, begun);
    // If its Finalizer did not start, whoever was accepted meanwhile has waited for
    // nothing. It may also have found nobody at work, but others before it.
    if !options.dry_run && matches!(merge, Err(_) | Ok(Some(Merge::Queued(_)))) {
        merge_next(store, board, config, outcome);
    }
    merge
}

/// The item may have been the one that others waited for, in the Merge Queue or in the
/// Start Queue.
pub(super) fn merge_next(
    store: &mut Store,
    board: &Board,
    config: &Config,
    outcome: &mut MoveOutcome,
) {
    let next = queue::advance(store, &Herdr::new(), board, config);
    outcome.review_notices.extend(next.notices);
    outcome.warn(next.warnings);
}

/// Automatic Review may have stopped at once. An agent usually runs this, and its
/// sandbox may not let it notify anybody.
fn announce_news(store: &Store, board: &Board, config: &Config, outcome: &mut MoveOutcome) {
    let warnings = announce(store, board, config, Undelivered::LeaveToSync);
    outcome.warn(warnings);
}

/// A move to In Progress hands the items back to their agents, if they have any.
fn begin_hand_back(
    store: &Store,
    items: &[Item],
    target: Status,
    options: MoveOptions,
) -> Option<HandBack> {
    (target == Status::InProgress && !options.skip_herdr)
        .then(|| HandBack::begin(store, &Herdr::new(), items))
}

/// Declare a block. `caller_pane` is the Herdr pane the request comes from; see
/// [`Store::block_item`].
pub fn block_item(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    reason: Option<&str>,
    caller_pane: Option<&str>,
) -> Result<Item, StoreError> {
    let item = store.block_item(board.id, key, reason, caller_pane)?;
    // If it came from the Main Machine of its board, that has to hear of it.
    live_connection::wake(store);
    let mode = mode_of_the_work_in(store, board, config, &item);
    refresh_item_badges(&Herdr::new(), store, &item, mode);
    Ok(item)
}

/// End a declared block and hand the item back to its agent. `caller_pane` is
/// the Herdr pane the request comes from; see [`Store::unblock_item`].
pub fn unblock_item(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    note: Option<&str>,
    caller_pane: Option<&str>,
) -> anyhow::Result<MoveOutcome> {
    let herdr = Herdr::new();
    let before = store.get_item(board.id, key)?;
    let hand_back = HandBack::begin(store, &herdr, before.as_slice());
    let mut after = store.unblock_item(board.id, key, note, caller_pane)?;
    // As in `block_item`.
    live_connection::wake(store);
    let warnings = hand_back.finish(store, slice::from_mut(&mut after), config);

    let mode = mode_of_the_work_in(store, board, config, &after);
    refresh_item_badges(&herdr, store, &after, mode);
    refresh_workspace_summary(&herdr, store, board, config.workspace_mode_for(&board.slug));
    let mut outcome = MoveOutcome::default();
    outcome.warn(warnings);
    // The main machine keeps the count of an item that was dispatched to this computer.
    if after.status == Status::InProgress
        && store.received_dispatch(after.id)?.is_none()
        && let Ok(exceeded) = exceeded_by_work(store, board, config, slice::from_ref(&after))
    {
        outcome.warn(exceeded.iter().map(ExceededLimit::warning));
    }
    outcome.items.push(after);
    Ok(outcome)
}

/// Move one item to Review with its agent's Completion Report.
///
/// An item that is already in Review only gets the report. None of the guards
/// in [`move_one`] apply to a move to Review. `caller_pane` is the Herdr pane
/// the report comes from; see [`Store::report_completion`].
pub fn report_completion(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    report: NewReport<'_>,
    options: MoveOptions,
    caller_pane: Option<&str>,
) -> anyhow::Result<MoveOutcome> {
    let report = NewReport {
        summary: guard_summary(report.summary)?,
        ..report
    };
    let before = store
        .get_item(board.id, key)?
        .ok_or_else(|| anyhow!("item not found: {key}"))?;
    let mut outcome = MoveOutcome::default();
    if let Some(received) = store.received_dispatch(before.id)? {
        let after = report_back(
            store,
            board,
            config,
            &before,
            &received,
            report,
            caller_pane,
        )?;
        outcome.reported_to = Some(name_of(store, &received.main_machine)?);
        // Whatever else follows from a report happens there.
        settle_move(store, board, config, before, after, options, &mut outcome);
        return Ok(outcome);
    }
    let after = store.report_completion(board.id, key, report, caller_pane)?;
    // Also when it already is in Review: the agent went on and reports again.
    request_auto_review(store, board, config, &after, &mut outcome);
    after_report(store, board, config, before, after, options, &mut outcome);
    Ok(outcome)
}

/// The summary of a Completion Report, which has to say something.
pub(super) fn guard_summary(summary: &str) -> anyhow::Result<&str> {
    let summary = summary.trim();
    if summary.is_empty() {
        return Err(anyhow!("a Completion Report needs a summary"));
    }
    Ok(summary)
}

/// [`report_completion`] for work that was done on another Machine, once it is in the
/// worktree of the item here. If that is not ready, `unprepared` says why, and the item is
/// left to the human.
///
/// The report is recorded once, and what follows from it only happens if it has not yet, so
/// this can be repeated.
pub(super) fn report_incoming(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    report: IncomingReport<'_>,
    unprepared: Option<&str>,
) -> anyhow::Result<MoveOutcome> {
    let before = store
        .get_item(board.id, key)?
        .ok_or_else(|| anyhow!("item not found: {key}"))?;
    let after = store.report_incoming(board.id, key, report)?;
    let mut outcome = MoveOutcome::default();
    match unprepared {
        Some(why) => {
            let stopped = auto_review::not_prepared(store, &after, why)?;
            outcome.review_notices.extend(stopped);
        }
        None => {
            auto_review::forget_not_prepared(store, &after)?;
            store.review_is_due(after.id)?;
            request_auto_review(store, board, config, &after, &mut outcome);
            store.settle_incoming(after.id, report.message)?;
        }
    }
    let options = MoveOptions::default();
    after_report(store, board, config, before, after, options, &mut outcome);
    Ok(outcome)
}

/// What follows once a Completion Report is recorded and it is clear who judges the item.
fn after_report(
    store: &mut Store,
    board: &Board,
    config: &Config,
    before: Item,
    after: Item,
    options: MoveOptions,
    outcome: &mut MoveOutcome,
) {
    settle_move(store, board, config, before, after, options, outcome);
    start_auto_review(store, board, config, options, outcome);
    if !options.skip_herdr {
        merge_next(store, board, config, outcome);
    }
    announce_news(store, board, config, outcome);
}

/// Have Automatic Review judge an item, where it is on. The sync does not get
/// here: an agent that merely stopped has not said that its work is finished.
fn request_auto_review(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
    outcome: &mut MoveOutcome,
) {
    match auto_review::request(store, board, config, item) {
        Ok(stopped) => outcome.review_notices.extend(stopped),
        Err(error) => {
            let warning = own_warnings::auto_review_did_not_start(&item.key, &format!("{error:#}"));
            outcome.warn([warning]);
        }
    }
}

fn start_auto_review(
    store: &mut Store,
    board: &Board,
    config: &Config,
    options: MoveOptions,
    outcome: &mut MoveOutcome,
) {
    if options.skip_herdr || options.unreviewed || !auto_review::is_on(config, board) {
        return;
    }
    let keys: Vec<String> = outcome.items.iter().map(|item| item.key.clone()).collect();
    match auto_review::start_requested(store, &Herdr::new(), board, config, &keys) {
        Ok(progress) => {
            outcome.review_notices.extend(progress.notices);
            outcome.warn(progress.warnings);
        }
        Err(error) => {
            let warning = own_warnings::auto_review_failed(&format!("{error:#}"));
            outcome.warn([warning]);
        }
    }
}

/// What follows the status change of a single item: badges, tabs and warnings.
pub(super) fn settle_move(
    store: &Store,
    board: &Board,
    config: &Config,
    before: Item,
    after: Item,
    options: MoveOptions,
    outcome: &mut MoveOutcome,
) {
    if !options.skip_herdr {
        let herdr = Herdr::new();
        let mode = mode_of_the_work_in(store, board, config, &after);
        let left_open = &mut outcome.left_open;
        apply_link_side_effects(&herdr, store, board, Some(&before), &after, mode, left_open);
        refresh_workspace_summary(&herdr, store, board, config.workspace_mode_for(&board.slug));
    }
    tell_its_machine(store, &after);
    push_flow_warnings(store, board, config, &[before], after.status, outcome);
    outcome.items.push(after);
}

/// The Machine that has worked on an item hears soon that it is finished. The change itself has
/// written the message.
pub(super) fn tell_its_machine(store: &Store, item: &Item) {
    if item.machine.is_some() && matches!(item.status, Status::Done | Status::Cancelled) {
        live_connection::wake(store);
    }
}

/// An item that the Main Machine still waits for only gets into Review with a report, which is
/// all that the other one hears of it.
fn guard_reported(store: &Store, item: &Item, target: Status) -> anyhow::Result<()> {
    if target != Status::Review || item.status == Status::Review {
        return Ok(());
    }
    match received::current(store, item)? {
        Some(_) => {
            let key = item.key.clone();
            Err(Refusal::NeedsReport { key }.into())
        }
        None => Ok(()),
    }
}

/// Move several items to one status in a single transaction.
///
/// Every guard runs before anything moves, so a rejected item leaves the
/// whole batch untouched. Bulk Done is refused while a finalizer is
/// configured: each merge needs its own agent.
pub fn move_many(
    store: &mut Store,
    board: &Board,
    config: &Config,
    keys: &[String],
    target: Status,
    options: MoveOptions,
) -> anyhow::Result<MoveOutcome> {
    let mut unique: Vec<String> = Vec::new();
    for key in keys {
        if !unique.iter().any(|seen| seen == key) {
            unique.push(key.clone());
        }
    }
    if unique.is_empty() {
        return Err(anyhow!("no items to move"));
    }
    if target == Status::Done && !options.force && config.finalize_for(&board.slug).agent.is_some()
    {
        return Err(Refusal::BulkDone.into());
    }

    let mut before = Vec::with_capacity(unique.len());
    for key in &unique {
        let item = store
            .get_item(board.id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.clone()))?;
        guard_blockers(store, board, &item.key, target, options.force)?;
        guard_reported(store, &item, target)?;
        before.push(item);
    }

    let mut outcome = MoveOutcome::default();
    for item in &before {
        if enters_ready(item, target) {
            dor_gate(store, board, config, item, options.force, &mut outcome)?;
        }
        if accepts_done(item, target) {
            if !options.force {
                store.guard_decided_here(item)?;
                store.guard_not_queued(item)?;
            }
            store.take_over_item(item.id)?;
            dod_gate(store, board, config, item, options, &mut outcome, None)?;
        }
    }

    let hand_back = begin_hand_back(store, &before, target, options);
    let mut moved = store.move_items(board.id, &unique, target)?;
    if let Some(hand_back) = hand_back {
        outcome.warn(hand_back.finish(store, &mut moved, config));
    }
    if target == Status::Review {
        for item in &moved {
            request_auto_review(store, board, config, item, &mut outcome);
        }
    }
    if !options.skip_herdr {
        let herdr = Herdr::new();
        for item in &moved {
            let mode = mode_of_the_work_in(store, board, config, item);
            let previous = before.iter().find(|candidate| candidate.key == item.key);
            let left_open = &mut outcome.left_open;
            apply_link_side_effects(&herdr, store, board, previous, item, mode, left_open);
        }
        refresh_workspace_summary(&herdr, store, board, config.workspace_mode_for(&board.slug));
    }
    for item in &moved {
        tell_its_machine(store, item);
    }
    push_flow_warnings(store, board, config, &before, target, &mut outcome);
    outcome.items = moved;
    start_auto_review(store, board, config, options, &mut outcome);
    if !options.skip_herdr {
        merge_next(store, board, config, &mut outcome);
    }
    announce_news(store, board, config, &mut outcome);
    Ok(outcome)
}

/// Whether the DoD gate would run checks for a Review -> Done move, so a
/// front end can run it off the UI thread.
pub fn done_gate_runs_checks(config: &Config, board: &Board) -> bool {
    config.dod_for(&board.slug).gate_active()
}

/// Backlog -> Ready is where the Definition of Ready applies; rework that
/// goes back to Ready already passed it once.
fn enters_ready(item: &Item, target: Status) -> bool {
    target == Status::Ready && item.status == Status::Backlog
}

/// Unmet Definition of Ready rules for `item` on `board`.
pub fn readiness_problems(
    store: &Store,
    board: &Board,
    config: &Config,
    item: &Item,
) -> anyhow::Result<Vec<Message>> {
    let dor = config.dor_for(&board.slug);
    if !dor.is_active() {
        return Ok(Vec::new());
    }
    let open_blockers = if dor.require_dependencies_done {
        store.open_blockers(board.id, &item.key)?.len()
    } else {
        0
    };
    Ok(dor.problems_for(item, open_blockers))
}

/// The Definition of Ready gate for Backlog -> Ready. In a multi-item move
/// every item is checked before anything moves.
fn dor_gate(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
    force: bool,
    outcome: &mut MoveOutcome,
) -> anyhow::Result<()> {
    let problems = readiness_problems(store, board, config, item)?;
    if problems.is_empty() {
        return Ok(());
    }
    let note = format!(
        "moved to Ready with --force; {}",
        Message::join(&problems, ", ")
    );
    if force {
        store.record_item_event(board.id, &item.key, EventKind::DorBypassed, Some(&note))?;
        outcome.warn([own_warnings::not_ready_bypassed(&item.key, &problems)]);
        return Ok(());
    }
    match config.dor_for(&board.slug).enforce {
        Enforce::Block => Err(Refusal::NotReady {
            key: item.key.clone(),
            problems,
        }
        .into()),
        Enforce::Warn | Enforce::Off => {
            outcome.warn([own_warnings::not_ready(&item.key, &problems)]);
            Ok(())
        }
    }
}

fn accepts_done(item: &Item, target: Status) -> bool {
    target == Status::Done && item.status == Status::Review
}

/// An item may only go to In Progress once its dependencies are finished.
pub(crate) fn guard_blockers(
    store: &Store,
    board: &Board,
    key: &str,
    target: Status,
    force: bool,
) -> anyhow::Result<()> {
    if target != Status::InProgress || force {
        return Ok(());
    }
    let blockers = store.open_blockers(board.id, key)?;
    if blockers.is_empty() {
        return Ok(());
    }
    Err(Refusal::OpenDependencies {
        key: key.to_string(),
        blockers: blockers.into_iter().map(|item| item.key).collect(),
    }
    .into())
}

/// The Definition of Done gate for Review -> Done.
///
/// Entries the current reviewer marked unmet and entries whose `check` fails
/// count as failures. A check that has passed on the commit in the checkout, or on that of
/// the item's branch while it is not checked out, does not run again. The others wait for their
/// turn in the Check Queue. `warn` turns them into warnings; `block` rejects the move. `force`
/// skips the checks and records a `dod_bypassed` event.
fn dod_gate(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
    options: MoveOptions,
    outcome: &mut MoveOutcome,
    begun: Option<Begun<'_, '_>>,
) -> anyhow::Result<()> {
    let dod = config.dod_for(&board.slug);
    if dod.enforce == Enforce::Off || dod.is_empty() {
        return Ok(());
    }
    if options.force {
        store.record_item_event(
            board.id,
            &item.key,
            EventKind::DodBypassed,
            Some("moved to Done with --force; Definition of Done not checked"),
        )?;
        outcome.warn([own_warnings::dod_bypassed(&item.key)]);
        return Ok(());
    }

    if let Some(round) = store.current_check(item.id)?
        && auto_review::running_place(store, &round).is_some()
    {
        let key = item.key.clone();
        return Err(match round.state {
            CheckState::Pending => Refusal::ChecksQueued { key },
            _ => Refusal::ChecksRunning {
                key,
                tab: round.tab_id,
            },
        }
        .into());
    }

    let mut failures: Vec<Message> = Vec::new();
    if let Some(review) = store.current_review(item.id)? {
        for verdict in review.dod.iter().filter(|verdict| !verdict.met) {
            failures.push(own_warnings::reviewer_failure(
                &verdict.text,
                verdict.note.as_deref(),
            ));
        }
    }

    if dod.items.iter().any(|entry| entry.check().is_some()) {
        match super::dod::check_dir_ready(
            store,
            board,
            item,
            super::worktree::mode_of_the_work_in(store, board, config, item),
        ) {
            Err(error) => {
                let passed = PassedChecks::on_branch(store, &dod.items, board, item)?;
                if let Some(PassedChecks { results, .. }) = passed {
                    // Nothing is left to run, so it does not matter where that could be done.
                    store.record_dod_check(board.id, &item.key, &results)?;
                    outcome.dod_checks.push((item.key.clone(), results));
                } else if let Some(base) = super::dod::merged(config, board, item) {
                    outcome.warn([own_warnings::dod_skipped_merged(&item.key, &base)]);
                } else if dod.enforce == Enforce::Block {
                    return Err(error);
                } else {
                    let warning = match error.downcast_ref::<Refusal>() {
                        Some(Refusal::NoWorktree { key }) => own_warnings::dod_no_worktree(key),
                        Some(Refusal::WorktreeGone { key, reopen }) => {
                            Refusal::worktree_gone(key, reopen)
                        }
                        Some(Refusal::WorktreeElsewhere { key, switch }) => {
                            Refusal::worktree_elsewhere(key, switch)
                        }
                        Some(Refusal::InCheckoutOfOthers {
                            key,
                            branch,
                            place,
                            free,
                        }) => Refusal::in_checkout_of_others(key, branch, place, free),
                        Some(Refusal::WorktreeLocked {
                            key,
                            path,
                            reason,
                            unlock,
                        }) => Refusal::worktree_locked(key, path, reason.as_deref(), unlock),
                        _ => return Err(error),
                    };
                    outcome.warn([warning]);
                }
            }
            Ok(Some((dir, warning))) => {
                if let Some(warning) = warning {
                    outcome.warn([warning]);
                }
                let mut checks = Checks::plan(store, dod, item, dir.clone())?;
                if let Some(begun) = begun
                    && !checks.all_passed()
                {
                    if dod.enforce == Enforce::Block && !failures.is_empty() {
                        return Err(unmet(item, failures));
                    }
                    begun(NextStep::Checking);
                }
                // A human may take over while the checks of Automatic Review run.
                let mut wanted = || match options.accepting {
                    Some(id) => store.is_accepting(id).unwrap_or(true),
                    None => true,
                };
                // Automatic Review has waited for its turn already: it has the checkout for
                // itself by now, for which another run may be waiting.
                let _turn = if options.accepting.is_none() && !checks.all_passed() {
                    let runner = Runner::Acceptance(item.id);
                    let mut say = |ahead| options.say_ahead.into_iter().for_each(|say| say(ahead));
                    let turn = check_queue::take_turn(
                        store,
                        config,
                        runner,
                        Some(&dir),
                        &mut wanted,
                        &mut say,
                    )?;
                    // It may hold something else by now.
                    checks = Checks::plan(store, dod, item, dir)?;
                    turn
                } else {
                    None
                };
                // Accepting still gives every failure in one go: the item goes back to its
                // agent with all of them.
                let planned = checks.commit.clone();
                let ran = checks
                    .run(&mut std::io::sink(), &mut wanted, OnFailure::Continue)
                    .ok_or_else(|| StoreError::AutoReviewOver(item.key.clone()))?;
                let results = ran.results;
                // Somebody committed while the checks ran, so they are not about any commit.
                let moved =
                    planned.is_some() && results.iter().any(|result| result.commit != planned);
                store.record_dod_check(board.id, &item.key, &results)?;
                for result in results.iter().filter(|result| !result.passed) {
                    failures.push(own_warnings::dod_check_failure(result));
                }
                if moved {
                    failures.push(own_warnings::dod_checkout_moved(&item.key));
                }
                outcome.dod_checks.push((item.key.clone(), results));
            }
            Ok(None) => outcome.warn([own_warnings::dod_skipped_no_checkout(&item.key)]),
        }
    }

    if failures.is_empty() {
        return Ok(());
    }
    if options.accepting.is_some() && dod.enforce == Enforce::Block {
        // It becomes a notification, which has room for one line.
        let failures = Message::join(&failures, "; ");
        return Err(anyhow!(AutoReview::DOD_UNMET.replace("{}", &failures)));
    }
    match dod.enforce {
        Enforce::Block => Err(unmet(item, failures)),
        Enforce::Warn | Enforce::Off => {
            outcome.warn([own_warnings::dod_not_met(&item.key, &failures)]);
            Ok(())
        }
    }
}

fn unmet(item: &Item, failures: Vec<Message>) -> anyhow::Error {
    let key = item.key.clone();
    Refusal::DodUnmet { key, failures }.into()
}

/// Whether a move has dropped the link of an item.
fn is_unlinked(before: &Item, after: &Item) -> bool {
    before.workspace_id != after.workspace_id
        || before.tab_id != after.tab_id
        || before.pane_id != after.pane_id
}

/// Refresh badges for a moved item and close a shared tab the move released. A cancelled item
/// does not need the workspace of its worktree any more either.
fn apply_link_side_effects(
    herdr: &Herdr,
    store: &Store,
    board: &Board,
    before: Option<&Item>,
    after: &Item,
    configured: WorkspaceMode,
    left_open: &mut LeftOpen,
) {
    match before {
        Some(before) => {
            refresh_after_link_change(herdr, store, before, after, configured);
            if is_unlinked(before, after) {
                release_managed_tab(herdr, store, before, configured, left_open);
            }
        }
        None => refresh_item_badges(herdr, store, after, configured),
    }
    let is_cancelled = after.status == Status::Cancelled
        && before.is_none_or(|before| before.status != Status::Cancelled);
    if is_cancelled && configured == WorkspaceMode::Worktree {
        // The new one has no link any more, which says where its agent is.
        close_cancelled(herdr, store, board, before.unwrap_or(after));
    }
}

pub(super) fn push_flow_warnings(
    store: &Store,
    board: &Board,
    config: &Config,
    before: &[Item],
    target: Status,
    outcome: &mut MoveOutcome,
) {
    if let Ok(exceeded) = exceeded_by_move(store, board, config, before, target) {
        let warnings = exceeded.iter().map(ExceededLimit::warning);
        outcome.warn(warnings);
    }
    for item in before {
        let mode = mode_of_the_work_in(store, board, config, item);
        outcome.warn(uncommitted_review_warning(board, item, target, mode));
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::config::{DodConfig, NotificationsConfig, ReviewConfig};
    use crate::domain::agent_message::ToldStatus;
    use crate::domain::{ChosenAgent, DodItem, ItemKind, NewItem};
    use crate::service::bundle::tests::{commit, git, identify, path};
    use crate::service::{agent_statuses, notify};
    use crate::store::{dispatched_to_mini, received_from_mac};
    use crate::test_fake::write_fake;
    use jiff::Timestamp;

    pub fn new_item(title: &str) -> NewItem {
        NewItem {
            kind: ItemKind::Task,
            title: title.to_string(),
            description: None,
            acceptance: None,
            priority: 3,
            points: Some(2),
            difficulty: None,
            labels: vec![],
            external_ref: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            goal_item: false,
            machine: None,
        }
    }

    /// Make `repo` a repository in which the item `key` has a worktree with one commit.
    fn work_on(repo: &std::path::Path, key: &str) {
        let git = |args: &[&str]| git(repo, args);
        git(&["init", "-q", "-b", "main"]);
        identify(repo);
        git(&["commit", "-q", "--allow-empty", "-m", "init"]);
        let worktree = repo.join("../worktree");
        let branch = format!("scrum/demo/{}", key.to_lowercase());
        git(&["worktree", "add", "-q", "-b", &branch, path(&worktree)]);
        commit(&worktree, "work");
    }

    fn setup(repo: &std::path::Path) -> (Store, Board, Item) {
        setup_in(Store::open_in_memory().expect("store"), repo)
    }

    fn setup_in(mut store: Store, repo: &std::path::Path) -> (Store, Board, Item) {
        let board = store
            .get_or_create_board("demo", "Demo", Some(repo))
            .expect("board");
        let item = store
            .create_item(board.id, &new_item("work"), None)
            .expect("item");
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            store.move_item(board.id, &item.key, status).expect("move");
        }
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        (store, board, item)
    }

    fn config(enforce: Enforce, check: &str) -> Config {
        Config {
            dod: DodConfig {
                items: vec![
                    DodItem {
                        text: "tests pass".to_string(),
                        check: Some(check.to_string()),
                    },
                    DodItem {
                        text: "changelog".to_string(),
                        check: None,
                    },
                ],
                enforce,
                timeout_secs: Some(10),
                max_running: None,
            },
            ..Config::default()
        }
    }

    fn warnings(outcome: &MoveOutcome) -> String {
        Message::join(&outcome.warnings, "\n")
    }

    const OFFLINE: MoveOptions = MoveOptions {
        force: false,
        undo: false,
        skip_herdr: true,
        accepting: None,
        unreviewed: false,
        say_ahead: None,
    };

    #[test]
    fn block_rejects_a_failing_check_and_records_the_run() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut store, board, item) = setup(dir.path());
        let config = config(Enforce::Block, "echo nope; exit 1");

        let error = move_one(
            &mut store,
            &board,
            &config,
            &item.key,
            Status::Done,
            OFFLINE,
        )
        .expect_err("blocked");
        let message = format!("{error}");
        assert!(message.contains("tests pass"), "{message}");
        assert!(message.contains("nope"), "{message}");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::Review);
        let (_, results) = store.latest_dod_check(item.id).unwrap().expect("recorded");
        assert!(!results[0].passed);
    }

    /// All of that happens on the Main Machine of its board, with the same settings.
    #[test]
    fn an_item_from_another_machine_is_not_judged_accepted_or_announced_here() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).expect("mkdir");
        // The report takes its commits along in a file next to the database.
        let store = Store::open(&dir.path().join("scrum.db")).expect("store");
        let (mut store, board, own) = setup_in(store, &repo);
        let received = received_from_mac(&mut store, &board).key;
        work_on(&repo, &received);
        let log = dir.path().join("notified");
        let notifier = dir.path().join("notifier");
        let script = format!("#!/bin/sh\necho \"$2\" >> '{}'\n", log.display());
        write_fake(&notifier, &script);
        let config = Config {
            review: ReviewConfig {
                auto: Some(true),
                ..ReviewConfig::default()
            },
            notifications: NotificationsConfig {
                enabled: true,
                command: Some(notifier.to_string_lossy().into_owned()),
            },
            ..config(Enforce::Block, "true")
        };
        let get = |store: &Store, key: &str| store.get_item(board.id, key).unwrap().unwrap();
        store
            .link_item(board.id, &own.key, None, Some("w5:p1"), None, Some("dev"))
            .expect("link");
        for key in [&own.key, &received] {
            let pane = get(&store, key).pane_id;
            let report = NewReport {
                summary: "done",
                follow_ups: &[],
            };
            report_completion(
                &mut store,
                &board,
                &config,
                key,
                report,
                OFFLINE,
                pane.as_deref(),
            )
            .expect("report");
            assert_eq!(get(&store, key).status, Status::Review);
        }
        let judged = |store: &Store, key: &str| {
            let review = store.current_auto_review(get(store, key).id);
            review.expect("look up").is_some()
        };
        assert!(judged(&store, &own.key) && !judged(&store, &received));
        // Where Automatic Review is off, it is up to the human from here on.
        let config = Config {
            review: ReviewConfig::default(),
            ..config
        };
        announce_news(&store, &board, &config, &mut MoveOutcome::default());
        let turns = notify::your_turns(&store, &board, &config).expect("turns");
        assert!(turns.contains(&own.key) && !turns.contains(&received));
        let told = std::fs::read_to_string(&log).expect("notifications");
        assert!(
            told.contains(&own.key) && !told.contains(&received),
            "{told}"
        );

        let before = store.events_for_item(get(&store, &received).id).unwrap();
        let expected = format!(
            "{received} came from the main machine of its board, which accepts and merges it"
        );
        let refused = |error: anyhow::Error| assert_eq!(error.to_string(), expected);
        let done = Status::Done;
        let one = move_one(&mut store, &board, &config, &received, done, OFFLINE);
        refused(one.expect_err("refused"));
        let both = [own.key.clone(), received.clone()];
        let many = move_many(&mut store, &board, &config, &both, done, OFFLINE);
        refused(many.expect_err("refused"));
        let item = get(&store, &received);
        let claude = ChosenAgent {
            kind: "claude".to_string(),
            args: Vec::new(),
        };
        let finalizer = FinalizeOptions::from_config(&config, &board, Some(claude));
        let finalizer = finalizer.expect("a Finalizer");
        let settings = config.finalize_for(&board.slug);
        let merge = request_finalize(&mut store, &board, &item, &settings, &finalizer, None);
        refused(merge.expect_err("refused"));
        // No check has run for it either.
        let after = store.events_for_item(item.id).unwrap();
        assert_eq!(after.len(), before.len());
        assert!(store.queued_finalize(item.id).unwrap().is_none());

        let forced = MoveOptions {
            force: true,
            ..OFFLINE
        };
        move_one(&mut store, &board, &config, &received, done, forced).expect("forced");
        assert_eq!(get(&store, &received).status, Status::Done);
    }

    /// For the Main Machine it makes no difference where the work was done.
    #[test]
    fn an_item_at_another_machine_is_judged_and_accepted_here() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).expect("mkdir");
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", Some(&repo));
        let board = board.expect("board");
        let key = dispatched_to_mini(&mut store, &board).key;
        work_on(&repo, &key);
        let id = store.get_item(board.id, &key).unwrap().unwrap().id;
        let worktree = repo.with_file_name("worktree");
        store.record_worktree(id, &worktree).expect("record it");
        let config = Config {
            review: ReviewConfig {
                auto: Some(true),
                ..ReviewConfig::default()
            },
            ..config(Enforce::Block, "true")
        };
        for (target, is_open) in [(Status::Review, true), (Status::Done, false)] {
            move_one(&mut store, &board, &config, &key, target, OFFLINE).expect("move");
            assert_eq!(store.open_dispatch(id).unwrap().is_some(), is_open);
            // It is over once the item leaves Review.
            assert_eq!(store.current_auto_review(id).unwrap().is_some(), is_open);
        }
    }

    /// Herdr on this computer knows nothing of that agent, so nobody asks it.
    #[test]
    fn an_item_given_back_to_its_agent_at_another_machine_goes_by_what_that_said_last() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", Some(dir.path()));
        let board = board.expect("board");
        let key = dispatched_to_mini(&mut store, &board).key;
        let id = store.get_item(board.id, &key).unwrap().unwrap().id;
        let told = |store: &mut Store, status: ToldStatus| {
            let dispatch = store.open_dispatch(id).unwrap().expect("a dispatch");
            let handled = store.in_one_transaction(|handling| {
                handling.agent_is(&dispatch, status, Timestamp::now())
            });
            handled.expect("handle");
            agent_statuses(store, &board, &[], &Config::default())
                .unwrap()
                .remove(&id)
        };
        let to_work = |store: &mut Store| {
            let before = store.get_item(board.id, &key).unwrap();
            let hand_back = HandBack::begin(store, &Herdr::new(), before.as_slice());
            let moved = store.move_item(board.id, &key, Status::InProgress);
            let mut after = moved.expect("move");
            let warnings = hand_back.finish(store, slice::from_mut(&mut after), &Config::default());
            let warnings: Vec<String> = warnings.iter().map(ToString::to_string).collect();
            (after.status, warnings)
        };

        assert_eq!(told(&mut store, ToldStatus::Idle).as_deref(), Some("idle"));
        // It gets something to do now, so that it has stopped before means nothing.
        assert_eq!(to_work(&mut store), (Status::InProgress, vec![]));

        let status = told(&mut store, ToldStatus::Blocked);
        assert_eq!(status.as_deref(), Some("blocked"));
        let waits = format!("{key} is Blocked: its agent on mini is Waiting for Approval");
        assert_eq!(to_work(&mut store), (Status::Blocked, vec![waits]));

        assert_eq!(told(&mut store, ToldStatus::Gone), None);
        let gone = format!("{key} is in Review again: its agent on mini has exited");
        assert_eq!(to_work(&mut store), (Status::Review, vec![gone]));
    }

    #[test]
    fn force_bypasses_the_gate_and_leaves_an_event() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut store, board, item) = setup(dir.path());
        let config = config(Enforce::Block, "exit 1");
        let outcome = move_one(
            &mut store,
            &board,
            &config,
            &item.key,
            Status::Done,
            MoveOptions {
                force: true,
                ..OFFLINE
            },
        )
        .expect("forced");
        assert_eq!(outcome.items[0].status, Status::Done);
        assert!(warnings(&outcome).contains("bypassed"));
        let events = store.events_for_item(item.id).unwrap();
        assert!(events.iter().any(|event| event.is(EventKind::DodBypassed)));
    }

    #[test]
    fn warn_moves_and_reports_failures() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut store, board, item) = setup(dir.path());
        let config = config(Enforce::Warn, "exit 2");
        let outcome = move_one(
            &mut store,
            &board,
            &config,
            &item.key,
            Status::Done,
            OFFLINE,
        )
        .expect("move");
        assert_eq!(outcome.items[0].status, Status::Done);
        assert!(warnings(&outcome).contains("tests pass"));
        let status =
            super::super::dod::dod_status(&store, config.dod_for("demo"), &outcome.items[0])
                .expect("status");
        assert_eq!(status.entries[0].check_passed, Some(false));
    }

    #[test]
    fn passing_checks_move_without_warnings() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut store, board, item) = setup(dir.path());
        let config = config(Enforce::Block, "true");
        let outcome = move_one(
            &mut store,
            &board,
            &config,
            &item.key,
            Status::Done,
            OFFLINE,
        )
        .expect("move");
        assert_eq!(outcome.items[0].status, Status::Done);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        assert_eq!(outcome.dod_checks.len(), 1);
    }

    #[test]
    fn off_never_runs_checks() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut store, board, item) = setup(dir.path());
        let config = config(Enforce::Off, "exit 1");
        let outcome = move_one(
            &mut store,
            &board,
            &config,
            &item.key,
            Status::Done,
            OFFLINE,
        )
        .expect("move");
        assert!(outcome.dod_checks.is_empty());
    }

    #[test]
    fn move_many_checks_every_item_before_moving_any() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut store, board, first) = setup(dir.path());
        let second = store
            .create_item(board.id, &new_item("second"), None)
            .expect("item");
        for status in [Status::Ready, Status::InProgress, Status::Review] {
            store
                .move_item(board.id, &second.key, status)
                .expect("move");
        }
        let config = config(Enforce::Block, "exit 1");
        let keys = vec![first.key.clone(), second.key.clone()];
        move_many(&mut store, &board, &config, &keys, Status::Done, OFFLINE).expect_err("blocked");
        for key in &keys {
            let item = store.get_item(board.id, key).unwrap().unwrap();
            assert_eq!(item.status, Status::Review);
        }
    }

    #[test]
    fn dor_block_refuses_backlog_to_ready_until_refined() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", Some(dir.path()))
            .expect("board");
        let mut new = new_item("vague");
        new.points = None;
        let item = store.create_item(board.id, &new, None).expect("item");
        let config = Config {
            dor: crate::config::DorConfig {
                require_acceptance: true,
                require_points: true,
                enforce: Enforce::Block,
                ..Default::default()
            },
            ..Config::default()
        };
        let error = move_one(
            &mut store,
            &board,
            &config,
            &item.key,
            Status::Ready,
            OFFLINE,
        )
        .expect_err("not ready");
        let message = format!("{error}");
        assert!(message.contains("no acceptance criteria"), "{message}");
        assert!(message.contains("not estimated"), "{message}");

        let forced = move_one(
            &mut store,
            &board,
            &config,
            &item.key,
            Status::Ready,
            MoveOptions {
                force: true,
                ..OFFLINE
            },
        )
        .expect("forced");
        assert_eq!(forced.items[0].status, Status::Ready);
        let events = store.events_for_item(item.id).unwrap();
        assert!(events.iter().any(|event| event.is(EventKind::DorBypassed)));
    }

    /// Two items In Progress where one may be: an unblock makes it two, and says so.
    #[test]
    fn unblocking_past_the_limit_warns() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", Some(dir.path()))
            .expect("board");
        let first = store
            .create_item(board.id, &new_item("first"), None)
            .unwrap();
        let second = store
            .create_item(board.id, &new_item("second"), None)
            .unwrap();
        for item in [&first, &second] {
            store.move_item(board.id, &item.key, Status::Ready).unwrap();
            store
                .move_item(board.id, &item.key, Status::InProgress)
                .unwrap();
        }
        store.block_item(board.id, &second.key, None, None).unwrap();
        let config: Config = toml::from_str("[wip_limits]\nin_progress = 1").expect("config");
        let unblocked =
            unblock_item(&mut store, &board, &config, &second.key, None, None).expect("unblock");
        let warnings: Vec<String> = unblocked.warnings.iter().map(Message::to_string).collect();
        assert_eq!(warnings, ["In Progress has 2 item(s); the WIP limit is 1"]);

        // With room for it, there is nothing to say.
        let config: Config = toml::from_str("[wip_limits]\nin_progress = 2").expect("config");
        store.block_item(board.id, &second.key, None, None).unwrap();
        let unblocked =
            unblock_item(&mut store, &board, &config, &second.key, None, None).expect("unblock");
        assert!(unblocked.warnings.is_empty(), "{:?}", unblocked.warnings);
    }

    /// The main machine keeps the count of an item that was dispatched to this computer.
    #[test]
    fn an_unblock_at_another_machine_does_not_warn() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", Some(dir.path()))
            .expect("board");
        let key = received_from_mac(&mut store, &board).key;
        store.block_item(board.id, &key, None, None).unwrap();
        let config: Config = toml::from_str("[wip_limits]\nin_progress = 0").expect("config");
        let unblocked = unblock_item(
            &mut store,
            &board,
            &config,
            &key,
            None,
            Some(crate::test_dispatch::PANE),
        )
        .expect("unblock");
        assert_eq!(unblocked.items[0].status, Status::InProgress);
        assert!(unblocked.warnings.is_empty(), "{:?}", unblocked.warnings);
    }

    #[test]
    fn blockers_guard_in_progress() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut store = Store::open_in_memory().expect("store");
        let board = store
            .get_or_create_board("demo", "Demo", Some(dir.path()))
            .expect("board");
        let blocker = store.create_item(board.id, &new_item("a"), None).unwrap();
        let blocked = store.create_item(board.id, &new_item("b"), None).unwrap();
        store
            .add_dependency(board.id, &blocked.key, &blocker.key)
            .unwrap();
        store
            .move_item(board.id, &blocked.key, Status::Ready)
            .unwrap();
        let config = Config::default();
        let error = move_one(
            &mut store,
            &board,
            &config,
            &blocked.key,
            Status::InProgress,
            OFFLINE,
        )
        .expect_err("blocked");
        assert!(format!("{error}").contains("blocked by"));
    }

    /// A check that passed, and then the checkout moved to another commit: the result says
    /// nothing about the commit that would enter Done.
    #[test]
    fn a_commit_while_the_checks_run_is_not_a_pass() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).expect("mkdir");
        git(&repo, &["init", "-q", "-b", "main"]);
        identify(&repo);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
        let (mut store, board, item) = setup(&repo);
        let config = config(Enforce::Block, "git commit -q --allow-empty -m meanwhile");

        let error = move_one(
            &mut store,
            &board,
            &config,
            &item.key,
            Status::Done,
            OFFLINE,
        )
        .expect_err("the commit was not checked");
        let message = format!("{error}");
        assert!(message.contains("another commit"), "{message}");
        let item = store.get_item(board.id, &item.key).unwrap().unwrap();
        assert_eq!(item.status, Status::Review);
        let (_, results) = store.latest_dod_check(item.id).unwrap().expect("recorded");
        assert!(results[0].commit.is_none(), "not of any commit");
    }
}
