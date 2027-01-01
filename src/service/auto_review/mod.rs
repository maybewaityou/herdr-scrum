//! Automatic Review: what happens between a Completion Report and the point
//! where a human is needed (ADR 0002), or, with `review.auto_done`, the point
//! where the item is accepted without one (ADR 0003).
//!
//! An item that was moved to Review explicitly is checked against the
//! Definition of Done and then judged by a Reviewer. What is not accepted goes
//! back for Rework, `review.max_rework` times in a row at most. So does an item that
//! was accepted without a human and then could not be merged without a change to it
//! ([`fail_merge`]).
//!
//! No process sees that through. Whoever moves the item, records a verdict or
//! syncs finds in the database how far it has come ([`AutoReview`]), and takes
//! it as far as it gets without waiting ([`Conductor::go_on`]). What takes long
//! is done in a Herdr tab: the checks by `item check`, starting a Reviewer, asking about its
//! quota, returning the item and accepting it by `item review continue` ([`run_steps`]).
//! An agent's sandbox may not let it reach Herdr; the tab is then opened by the
//! next sync.
//!
//! Any of these processes can be killed between two things that it writes down. While it lives,
//! it holds a lock ([`tab::Alive`]). Once that is free, the next sync finds one of these:
//!
//! | Step | Written down already | What the next sync does |
//! |---|---|---|
//! | checking | a check round without a result | the checks are run again, or the human hears why not ([`checks`]) |
//! | asking | no Reviewer | the human is told: one may be at work that nobody knows of |
//! | asking | the round of a Reviewer, maybe with its verdict | waits for it, or goes on with the verdict ([`Conductor::has_reviewer`]) |
//! | reviewing | the verdict | goes on with it |
//! | stopped without a verdict | the verdict, which came late | goes on with it |
//! | checking quota | nothing | takes the quota for unknown |
//! | returning, accepting | nothing; the item and the step change together | the human is told |
//! | none yet | the move to Review or a report | begins the review, once no Finalizer is in the checkout ([`take_up`]) |
//! | any, while a Finalizer merges the item | a report | looks at it once the merge is over ([`take_up`]) |

use std::collections::HashMap;
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::anyhow;
use jiff::{SignedDuration, Timestamp};

use super::boot::is_waiting;
use super::check_queue::{self, Runner};
use super::dod::{
    Checks, check_dir, check_dir_ready, clean_commit, head, is_clean, is_in_repository,
};
use super::finalize::not_accepted;
use super::moves::{MoveOptions, move_one};
use super::notify::{Undelivered, announce};
use super::queue;
use super::quota;
use super::refusal::{Refusal, is_cancelled_merge};
use super::release::LeftOpen;
use super::rework::{failed_checks, finalize_failure, rejection, rework_item};
use super::sessions::{OtherSessions, has_ended};
use super::start::{ReviewOptions, StartOptions, create_side_tab, item_label, request_review};
use super::worktree::mode_of_the_work_in;
use crate::config::{Config, ReviewSettings};
use crate::domain::{
    AgentStatus, AutoReview, AutoReviewStep, Board, CheckState, Enforce, EventKind, FinalizeState,
    Item, ItemChecks, ItemFinalize, ItemReview, Message, ReviewState, ReworkBy, ReworkKind,
    SettlesIn, Shortage, Status, StopCause, automatic_reworks, review_settle_grace, short_commit,
};
use crate::herdr::Herdr;
use crate::store::{
    AgentStateUpdate, FirstStep, NewRework, NextStep, Store, StoreError, TakeOver, Unmerged,
};

mod checks;
pub(super) mod tab;

use self::tab::Alive;

pub use self::checks::{CheckRequest, CheckRun, check_item};
pub(super) use self::checks::{end_abandoned, forget_runner, is_running, running_place};

/// What Automatic Review did for an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// The checks run in a tab.
    Checking { key: String, tab: String },
    /// No check had to run.
    AlreadyPassed { key: String, commit: Option<String> },
    /// A check round ended without a result, and nothing depends on it.
    Interrupted { key: String, note: String },
    /// A Reviewer is being started, by a tab.
    Asking { key: String, tab: String },
    /// The Reviewer has no verdict, and a tab finds out whether its quota is used up.
    CheckingQuota { key: String, tab: String },
    /// The item is being returned for Rework, by a tab.
    Returning { key: String, tab: String },
    /// The item is being accepted, by a tab.
    Accepting { key: String, tab: String },
    /// Its turn in the Merge Queue has come, and a tab starts its Finalizer.
    Merging { key: String, tab: String },
    /// It is next in the Merge Queue, and a tab starts a Finalizer that prepares it ahead, on
    /// top of the item that is being merged.
    Preparing {
        key: String,
        after: String,
        tab: String,
    },
    /// Its turn in the Start Queue has come, and a tab starts its agent.
    Starting { key: String, tab: String },
    /// Its turn in the Start Queue has come, and it is on its way to another Machine.
    Dispatched { key: String, machine: String },
    /// No tab could be opened. The next sync tries again.
    Waiting {
        key: String,
        what: &'static str,
        reason: String,
    },
    /// Its agent has reported while the item is being merged.
    AfterMerge { key: String },
    /// Its agent has reported after a merge that is over, and the Finalizer of that may still be
    /// in the checkout.
    AfterFinalizer { key: String },
    /// It is the human's turn.
    Stopped { key: String, why: String },
}

impl Notice {
    fn stopped(key: &str, review: &AutoReview) -> Self {
        Notice::Stopped {
            key: key.to_string(),
            why: review.stopped_because(),
        }
    }

    pub fn is_problem(&self) -> bool {
        matches!(
            self,
            Notice::Waiting { .. } | Notice::Interrupted { .. } | Notice::Stopped { .. }
        )
    }
}

impl Notice {
    /// The notice with a Machine shown otherwise than by its name, as on the board.
    pub fn text_with(&self, display: impl Fn(&str) -> String) -> String {
        match self {
            Notice::Dispatched { key, machine } => {
                format!(
                    "{key}: its turn to be started; dispatched to {}",
                    display(machine)
                )
            }
            _ => self.to_string(),
        }
    }

    /// The notice where there are no keys, as in a tab transcript or on the command line:
    /// a waiting agent is named with the commands that answer it and start it again.
    pub fn command_text(&self) -> String {
        match self {
            Notice::Stopped { key, why } => format!(
                "{key} needs you: {}",
                crate::domain::Waiting::commands_in(why, key)
            ),
            _ => self.to_string(),
        }
    }
}

impl fmt::Display for Notice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Notice::Checking { key, tab } => {
                write!(f, "{key}: running the DoD checks in tab {tab}")
            }
            Notice::AlreadyPassed { key, commit } => {
                write!(f, "{key}: the DoD checks have already passed")?;
                match commit {
                    Some(commit) => write!(f, " on commit {}", short_commit(commit)),
                    None => Ok(()),
                }
            }
            Notice::Interrupted { key, note } => {
                write!(
                    f,
                    "{key}: the DoD checks have no result: {note}; \
                     `item check {key}` runs them again"
                )
            }
            Notice::Asking { key, tab } => write!(f, "{key}: starting a Reviewer from tab {tab}"),
            Notice::CheckingQuota { key, tab } => write!(
                f,
                "{key}: its Reviewer has stopped without a verdict; checking its quota in tab {tab}"
            ),
            Notice::Returning { key, tab } => {
                write!(f, "{key}: returning it for Rework from tab {tab}")
            }
            Notice::Accepting { key, tab } => write!(f, "{key}: accepting it from tab {tab}"),
            Notice::Merging { key, tab } => {
                write!(
                    f,
                    "{key}: its turn to be merged; starting a Finalizer from tab {tab}"
                )
            }
            Notice::Preparing { key, after, tab } => {
                write!(
                    f,
                    "{key}: next after {after}; starting a Finalizer from tab {tab} \
                     that prepares it ahead"
                )
            }
            Notice::Starting { key, tab } => {
                write!(
                    f,
                    "{key}: its turn to be started; starting it from tab {tab}"
                )
            }
            Notice::Dispatched { key, machine } => {
                write!(f, "{key}: its turn to be started; dispatched to {machine}")
            }
            Notice::Waiting { key, what, reason } => {
                write!(f, "{key}: the next sync {what} ({reason})")
            }
            Notice::AfterMerge { key } => write!(
                f,
                "{key} is being merged; Automatic Review looks for new commits after that"
            ),
            Notice::AfterFinalizer { key } => write!(
                f,
                "{key}: Automatic Review begins once the Finalizer of its last merge is gone"
            ),
            Notice::Stopped { key, why } => write!(f, "{key} needs you: {why}"),
        }
    }
}

/// What a sync, a move or a verdict did for the Automatic Reviews and the queues of a
/// board. None of them fails because of that.
#[derive(Debug, Default)]
pub struct Progress {
    pub notices: Vec<Notice>,
    pub warnings: Vec<Message>,
}

impl Progress {
    pub fn append(&mut self, other: Progress) {
        self.notices.extend(other.notices);
        self.warnings.extend(other.warnings);
    }

    fn add(&mut self, key: &str, notice: anyhow::Result<Option<Notice>>) {
        match notice {
            Ok(notice) => self.notices.extend(notice),
            Err(error) => {
                let warning = super::warnings::auto_review_step_failed(key, &format!("{error:#}"));
                self.warnings.push(warning);
            }
        }
    }
}

/// Whether an explicit move to Review starts Automatic Review on this board.
pub fn is_on(config: &Config, board: &Board) -> bool {
    config.review_for(&board.slug).auto
}

/// Whether something still goes on with an Automatic Review, or the human has to know why
/// not. Where it is off, `review.auto_done` can only want what a Reviewer has approved to be
/// accepted, and only [`not_prepared`] stops one.
fn is_wanted(settings: &ReviewSettings, review: &AutoReview) -> bool {
    settings.auto
        || settings.auto_done && review.is_acceptance()
        || review.stop_cause == Some(StopCause::NotPrepared)
}

/// The Automatic Review of every item in Review on a board, by item id, without
/// those that nothing goes on with, see [`is_wanted`].
pub fn current(
    store: &Store,
    config: &Config,
    board: &Board,
) -> anyhow::Result<HashMap<i64, AutoReview>> {
    let settings = config.review_for(&board.slug);
    let mut reviews = store.current_auto_reviews(board.id)?;
    reviews.retain(|_, review| is_wanted(&settings, review));
    Ok(reviews)
}

/// Ask for the Automatic Review of an item that was just moved to Review
/// explicitly, or reported once more.
///
/// This only writes to the database, so that it cannot get lost: the process may
/// belong to an agent that stops at any moment. Whoever has moved the item has taken down in the
/// same step that its review is due ([`Store::due_reviews`]), so that even this may be cut short.
/// The notice says that it stops right here.
///
/// While the item is being merged, nothing starts: its Finalizer tests and merges what is in the
/// checkout. The report is taken down, and [`take_up`] looks at it once the merge is over. The same
/// holds after a merge that was cancelled or has failed, for as long as its Finalizer may still be
/// at work: until its tab is closed. Only a sync knows whether it is.
///
/// An item that was dispatched to this computer is judged on the Main Machine of its board.
pub(super) fn request(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
) -> anyhow::Result<Option<Notice>> {
    if is_on(config, board)
        && !store.is_received(item.id)?
        && let Some(merge) = last_merge(store, item.id)?
        && merge.tab_id.is_some()
    {
        store.review_is_due(item.id)?;
        let key = item.key.clone();
        return Ok(Some(Notice::AfterFinalizer { key }));
    }
    begin_due(store, board, config, item)
}

/// The merge of an item that stayed in Review after it, if it is over.
fn last_merge(store: &Store, item_id: i64) -> anyhow::Result<Option<ItemFinalize>> {
    let merge = store.current_finalize(item_id)?;
    Ok(merge.filter(|merge| !merge.is_open()))
}

/// Begin the Automatic Review of an item that is due, or find out that there is none to begin.
fn begin_due(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
) -> anyhow::Result<Option<Notice>> {
    let notice = try_begin_due(store, board, config, item)?;
    store.settle_due_review(item.id)?;
    Ok(notice)
}

fn try_begin_due(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
) -> anyhow::Result<Option<Notice>> {
    if store.is_received(item.id)? {
        return Ok(None);
    }
    if !is_on(config, board) {
        let current = store.current_auto_review(item.id)?;
        // Nobody reviews what its agent has done since the approval, unless the
        // human wants that.
        let accepting = current.filter(|it| it.step == AutoReviewStep::Accepting);
        let changed = accepting.filter(|it| match Checkout::of(store, board, config, item) {
            Ok(checkout) => checkout.may_differ_from(it.commit.as_deref()),
            Err(_) => true,
        });
        let next = NextStep::Stopped {
            cause: StopCause::NotAccepted,
            note: Some(AutoReview::REPORTED_AGAIN),
        };
        return match changed {
            Some(review) if store.step_auto_review(&review, next, false)? => {
                let stopped = store.current_auto_review(item.id)?;
                Ok(stopped.map(|review| Notice::stopped(&item.key, &review)))
            }
            _ => Ok(None),
        };
    }
    let after_merge = || {
        let key = item.key.clone();
        Ok(Some(Notice::AfterMerge { key }))
    };
    if store.report_during_merge(item.id)? {
        return after_merge();
    }
    match judge(store, board, config, item, None) {
        // It was accepted in this moment.
        Err(error) if is_being_merged(&error) && store.report_during_merge(item.id)? => {
            after_merge()
        }
        // It is Done since: whoever ended its merge has seen the report, and nothing was new.
        Err(error) if has_left_review(&error) => Ok(None),
        judged => judged,
    }
}

fn is_being_merged(error: &anyhow::Error) -> bool {
    let error = error.downcast_ref::<StoreError>();
    matches!(error, Some(StoreError::PendingFinalizeBlocksReview(_)))
}

fn has_left_review(error: &anyhow::Error) -> bool {
    let error = error.downcast_ref::<StoreError>();
    matches!(error, Some(StoreError::ItemNotInReview(_)))
}

/// Have an item judged whose review is due, unless that has been done or goes on already. If the
/// agent has reported it during a `merge` that is over, this is for that report. Of all processes
/// that come across either of them, one begins.
fn judge(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
    merge: Option<&ItemFinalize>,
) -> anyhow::Result<Option<Notice>> {
    let current = store.current_auto_review(item.id)?;
    let start = |store: &mut Store, commit: Option<&str>, first: FirstStep<'_>| match merge {
        Some(merge) => store.start_reported_review(merge, commit, first),
        None => store.start_due_review(item.id, commit, first),
    };
    let checkout = match Checkout::of(store, board, config, item) {
        Ok(checkout) => checkout,
        // The human has to know that nobody will judge it.
        Err(error) => {
            let (cause, why) = (StopCause::Failed, format!("{error:#}"));
            if current
                .is_some_and(|it| it.stop_cause == Some(cause) && it.note == Some(why.clone()))
            {
                return Ok(None);
            }
            let note = Some(why.as_str());
            let first = FirstStep::Stopped { cause, note };
            let review = start(store, None, first)?;
            return Ok(review.map(|review| Notice::stopped(&item.key, &review)));
        }
    };
    if current.is_some_and(|it| !checkout.may_differ_from(it.commit.as_deref())) {
        return Ok(None);
    }
    let returned_at = store.last_rework_commit(item.id)?;
    let clean = clean_commit(&checkout.dir);
    let first = if returned_at.is_some() && !checkout.may_differ_from(returned_at.as_deref()) {
        FirstStep::Stopped {
            cause: StopCause::NoNewCommit,
            note: None,
        }
    } else if config.dod_for(&board.slug).gate_active() {
        FirstStep::Checking {
            commit: clean.as_deref(),
        }
    } else {
        FirstStep::Asking
    };
    checks::give_up_stopped(store, board, item, config)?;
    let review = start(store, checkout.commit.as_deref(), first)?;
    let stopped = review.filter(|review| review.step == AutoReviewStep::Stopped);
    Ok(stopped.map(|review| Notice::stopped(&item.key, &review)))
}

/// Have judged what is due, because the process that should have begun was killed or a Finalizer
/// was in the way, and what agents have reported while their items were being merged, now that these
/// merges are over. Both wait until no Finalizer works in the checkout. [`advance_at`] goes on from
/// there.
fn take_up(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    agents: &[AgentStateUpdate],
    progress: &mut Progress,
) -> anyhow::Result<()> {
    let sessions = OtherSessions::new(herdr);
    // If its merge was cancelled, nobody has told the Finalizer.
    let is_gone = |merge: &ItemFinalize, session: Option<&str>| {
        let is_at_work = agents.iter().any(|agent| {
            let goes_on = [AgentStatus::Working, AgentStatus::Blocked].contains(&agent.status);
            goes_on && agent.is_finalizer_of(merge)
        });
        !is_at_work && sessions.is_ours(session)
    };
    for (key, id) in store.due_reviews(board.id)? {
        let is_free = match last_merge(store, id)? {
            Some(merge) => {
                let session = store.other_session_of_finalize(merge.id)?;
                is_gone(&merge, session.as_deref())
            }
            None => true,
        };
        if is_free
            && sessions.is_ours(store.other_session_of_item(id)?.as_deref())
            && let Some(item) = store.get_item(board.id, &key)?
        {
            let begun = begin_due(store, board, config, &item);
            progress.add(&key, begun);
        }
    }
    for (key, merge, session) in store.reports_after_merge(board.id)? {
        if is_gone(&merge, session.as_deref()) {
            let taken_up = take_up_report(store, board, config, &key, &merge);
            progress.add(&key, taken_up);
        }
    }
    Ok(())
}

/// See [`take_up`]. An item without anything new stays as the `merge` has left it: that work was
/// judged before.
fn take_up_report(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    merge: &ItemFinalize,
) -> anyhow::Result<Option<Notice>> {
    let Some(item) = store.get_item(board.id, key)? else {
        return Ok(None);
    };
    // Whoever prepares the worktree goes on with the item.
    let current = store.current_auto_review(item.id)?;
    let is_ready = current.is_none_or(|it| it.stop_cause != Some(StopCause::NotPrepared));
    // Nobody can tell after an error, so it may be new.
    let is_new = is_ready && !matches!(not_accepted(board, merge), Ok(None));
    let notice = match is_on(config, board) && is_new {
        true => judge(store, board, config, &item, Some(merge))?,
        false => None,
    };
    store.settle_report(merge.id)?;
    Ok(notice)
}

/// Leave an item to the human whose work has come from another Machine and whose worktree
/// could not be prepared, for the reason `why`. The notice says so, unless they know.
///
/// This does not depend on the settings of Automatic Review: without it, a human reviews the
/// item, and needs the worktree as well.
pub(super) fn not_prepared(
    store: &mut Store,
    item: &Item,
    why: &str,
) -> anyhow::Result<Option<Notice>> {
    let cause = StopCause::NotPrepared;
    let current = store.current_auto_review(item.id)?;
    if current.is_some_and(|it| it.stop_cause == Some(cause) && it.note.as_deref() == Some(why)) {
        return Ok(None);
    }
    let note = Some(why);
    let review = store.start_auto_review(item.id, None, FirstStep::Stopped { cause, note })?;
    Ok(Some(Notice::stopped(&item.key, &review)))
}

/// Take back [`not_prepared`], now that the worktree is ready.
pub(super) fn forget_not_prepared(store: &Store, item: &Item) -> anyhow::Result<()> {
    if let Some(review) = store.current_auto_review(item.id)?
        && review.stop_cause == Some(StopCause::NotPrepared)
    {
        store.end_auto_review(review.id)?;
    }
    Ok(())
}

/// Whether the merge of an item that was accepted without a human, by `review`, may
/// start now that it is its turn. If not, the item leaves the Merge Queue, and the
/// history says why.
pub(super) fn may_merge(
    store: &mut Store,
    board: &Board,
    config: &Config,
    item: &Item,
    review: &AutoReview,
) -> anyhow::Result<bool> {
    let mut conductor = Conductor::new(store, board, config);
    if !conductor.goes_on(review)? {
        return Ok(false);
    }
    let Some(why) = obstacle(conductor.store, board, config, item, review)? else {
        return Ok(true);
    };
    conductor.stop(review, StopCause::NotAccepted, Some(&why))?;
    Ok(false)
}

/// The same as far as it can be told before its turn, and without any consequence: whatever is
/// in the way may be gone by then.
pub(super) fn is_mergeable(
    store: &Store,
    board: &Board,
    config: &Config,
    item: &Item,
    review: &AutoReview,
) -> anyhow::Result<bool> {
    let settings = config.review_for(&board.slug);
    Ok(settings.auto_done && obstacle(store, board, config, item, review)?.is_none())
}

/// Leave an item to the human whose Finalizer did not start although it was accepted by
/// `review`. This changes nothing if somebody else has begun to deal with it.
pub(super) fn merge_did_not_start(
    store: &mut Store,
    review: &AutoReview,
    why: &str,
) -> anyhow::Result<()> {
    let (cause, note) = (StopCause::NotAccepted, Some(why));
    let next = NextStep::Stopped { cause, note };
    store.step_auto_review(review, next, false)?;
    Ok(())
}

/// The Automatic Review that has accepted an item without a human, while the item is not
/// merged yet.
pub(super) fn accepted_by(store: &Store, item: &Item) -> anyhow::Result<Option<AutoReview>> {
    let current = store.current_auto_review(item.id)?;
    Ok(current.filter(|review| review.step == AutoReviewStep::Accepting))
}

/// The state of an item's checkout.
struct Checkout {
    dir: PathBuf,
    commit: Option<String>,
    /// Whether the checkout may hold work that is not meant to be committed:
    /// without a worktree, agents are not told to.
    uncommitted: bool,
}

impl Checkout {
    fn of(store: &Store, board: &Board, config: &Config, item: &Item) -> anyhow::Result<Self> {
        let dir = checkout_dir(store, board, config, item)?;
        let own_worktree = board.repo_root.as_deref().map(Path::new) != Some(&dir);
        Ok(Self {
            commit: head(&dir),
            uncommitted: !own_worktree && clean_commit(&dir).is_none(),
            dir,
        })
    }

    /// Whether it may hold something that was not there at `commit`.
    fn may_differ_from(&self, commit: Option<&str>) -> bool {
        commit.is_none() || self.commit.as_deref() != commit || self.uncommitted
    }
}

/// Why an item that a Reviewer has approved is not accepted without a human all the
/// same, if it is not.
fn obstacle(
    store: &Store,
    board: &Board,
    config: &Config,
    item: &Item,
    review: &AutoReview,
) -> anyhow::Result<Option<String>> {
    match store.guard_dependencies(item) {
        Ok(()) => unreviewed(store, board, config, item, review),
        Err(open @ StoreError::OpenDependencies(_)) => Ok(Some(open.to_string())),
        Err(error) => Err(error.into()),
    }
}

/// Why the checkout of an item is not what its Reviewer approved, if it is not.
/// Nobody has judged anything else, so nothing else is accepted without a human.
fn unreviewed(
    store: &Store,
    board: &Board,
    config: &Config,
    item: &Item,
    review: &AutoReview,
) -> anyhow::Result<Option<String>> {
    let dir = match checkout_dir(store, board, config, item) {
        Ok(dir) => dir,
        // Without a repository there is nothing to compare either.
        Err(error) => {
            let is_refused = error.downcast_ref::<Refusal>().is_some();
            let is_known = review.commit.is_some();
            return Ok((is_refused || is_known).then(|| format!("{error:#}")));
        }
    };
    let Some(commit) = &review.commit else {
        // Without Git there is nothing to compare. In a repository without a commit,
        // nobody can tell what has changed since.
        return Ok(is_in_repository(&dir).then(|| AutoReview::UNKNOWN_COMMIT.to_string()));
    };
    if head(&dir).as_ref() != Some(commit) {
        return Ok(Some(
            AutoReview::CHANGED.replace("{}", short_commit(commit)),
        ));
    }
    Ok((!is_clean(&dir)?).then(|| AutoReview::UNCOMMITTED.to_string()))
}

/// Check once more that the Automatic Review `id` may accept an item, whose DoD
/// checks have taken a while.
pub(super) fn confirm(
    store: &Store,
    board: &Board,
    config: &Config,
    item: &Item,
    id: i64,
) -> anyhow::Result<()> {
    let review = store
        .current_auto_review(item.id)?
        .filter(|it| it.id == id && it.step == AutoReviewStep::Accepting)
        .ok_or_else(|| StoreError::AutoReviewOver(item.key.clone()))?;
    match obstacle(store, board, config, item, &review)? {
        Some(why) => Err(anyhow!(why)),
        None => Ok(()),
    }
}

fn checkout_dir(
    store: &Store,
    board: &Board,
    config: &Config,
    item: &Item,
) -> anyhow::Result<PathBuf> {
    check_dir(
        store,
        board,
        item,
        mode_of_the_work_in(store, board, config, item),
    )?
    .ok_or_else(|| anyhow!("the board has no repository checkout"))
}

/// Where the checks and agents of Automatic Review run, creating the worktree again if its
/// directory was deleted. Returns the warning that uncommitted changes are gone then.
fn checkout_dir_ready(
    store: &Store,
    board: &Board,
    config: &Config,
    item: &Item,
) -> anyhow::Result<(PathBuf, Option<Message>)> {
    check_dir_ready(
        store,
        board,
        item,
        mode_of_the_work_in(store, board, config, item),
    )?
    .ok_or_else(|| anyhow!("the board has no repository checkout"))
}

fn waits_for_checks(store: &Store, item_id: i64) -> anyhow::Result<bool> {
    let current = store.current_auto_review(item_id)?;
    Ok(current.is_some_and(|review| review.step == AutoReviewStep::Checking))
}

/// Name of the lock that shows that some process does a step.
pub(super) fn lock_name(review: i64) -> String {
    format!("auto-{review}")
}

/// Go on with the items in `keys`, which were just moved to Review.
pub(super) fn start_requested(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    keys: &[String],
) -> anyhow::Result<Progress> {
    let mut progress = Progress::default();
    checks::start_requested(store, herdr, board, config, keys, &mut progress)?;
    let mut conductor = Conductor::new(store, board, config);
    for key in keys {
        conductor.go_on(herdr, key, &[], &mut progress);
    }
    Ok(progress)
}

/// Every sync calls this: go on with everything that waits for a process, and
/// notice those that are gone. What is up to another Herdr session is left to that one,
/// unless it has ended. `agents` is what the sync has read from Herdr.
pub fn advance(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    agents: &[AgentStateUpdate],
) -> anyhow::Result<Progress> {
    advance_at(store, herdr, board, config, agents, Timestamp::now())
}

/// The same, judged as of `now`. The event hook passes the moment at which the sync read
/// the agents, and waits for the next look from the same moment, see [`reviewer_settles_in`].
pub fn advance_at(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    agents: &[AgentStateUpdate],
    now: Timestamp,
) -> anyhow::Result<Progress> {
    if config.settings_unreadable {
        return Ok(Progress::default());
    }
    let mut progress = Progress::default();
    take_up(store, herdr, board, config, agents, &mut progress)?;
    checks::advance(store, herdr, board, config, &mut progress)?;
    let reviews = store.open_auto_reviews(board.id)?;
    let sessions = OtherSessions::new(herdr);
    let mut conductor = Conductor::at(store, board, config, now);
    for (key, _, session) in &reviews {
        if sessions.is_ours(session.as_deref()) {
            conductor.go_on(herdr, key, agents, &mut progress);
        }
    }
    Ok(progress)
}

/// Go on with an item whose Reviewer has just recorded a verdict.
pub fn after_review(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    key: &str,
) -> anyhow::Result<Progress> {
    let mut progress = Progress::default();
    Conductor::new(store, board, config).go_on(herdr, key, &[], &mut progress);
    Ok(progress)
}

/// Whether Automatic Review waits for the verdict on `item`, and will do what
/// follows from it.
pub fn awaits_verdict(
    store: &Store,
    config: &Config,
    board: &Board,
    item: &Item,
) -> anyhow::Result<bool> {
    if !is_on(config, board) {
        return Ok(false);
    }
    let pending = store.current_review(item.id)?.map(|review| review.id);
    let current = store.current_auto_review(item.id)?;
    Ok(pending.is_some() && current.and_then(|review| review.review_id) == pending)
}

/// Go on with an item whose review was cancelled. `caller_pane` is the Herdr pane
/// the request comes from: the Reviewer may have given up, and otherwise it was
/// the human, who takes over.
pub(super) fn after_cancelled_review(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    key: &str,
    review: &ItemReview,
    caller_pane: Option<&str>,
) -> anyhow::Result<Progress> {
    if caller_pane.is_some() && caller_pane == review.reviewer_pane.as_deref() {
        return after_review(store, herdr, board, config, key);
    }
    let current = store.current_auto_review(review.item_id)?;
    if let Some(current) = current.filter(|it| it.review_id == Some(review.id)) {
        store.end_auto_review(current.id)?;
    }
    Ok(Progress::default())
}

/// What became of an item whose merge failed.
#[derive(Debug)]
pub struct FailedMerge {
    pub finalize: ItemFinalize,
    /// The Automatic Review that goes on with the item, or has stopped because no
    /// Rework is left. Without one, a human decides what comes next.
    pub next: Option<AutoReview>,
    pub progress: Progress,
}

/// Record that the Finalizer with the `token` could not merge an item. The next one in
/// the Merge Queue gets its turn.
///
/// With `needs_rework` that takes a change to the item, and its agent gets the `note`
/// as the reason, provided that Automatic Review is on and has accepted it.
#[allow(clippy::too_many_arguments)]
pub fn fail_merge(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    item: &Item,
    token: &str,
    note: Option<&str>,
    needs_rework: bool,
) -> anyhow::Result<FailedMerge> {
    let failed = record_failed_merge(store, herdr, board, config, item, token, note, needs_rework);
    let mut failed = failed?;
    let next = queue::advance(store, herdr, board, config);
    failed.progress.append(next);
    Ok(failed)
}

#[allow(clippy::too_many_arguments)]
fn record_failed_merge(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    item: &Item,
    token: &str,
    note: Option<&str>,
    needs_rework: bool,
) -> anyhow::Result<FailedMerge> {
    let said = note.map(str::trim).filter(|note| !note.is_empty());
    if needs_rework && said.is_none() {
        return Err(anyhow!(
            "a Rework needs a reason; say in the note what has to change"
        ));
    }
    let merging = store
        .current_finalize(item.id)?
        .filter(|round| needs_rework && is_on(config, board) && round.is_pending());
    let (Some(note), Some(merging)) = (said, merging) else {
        return Ok(FailedMerge {
            finalize: store.fail_finalize(board.id, &item.key, token, note)?,
            next: None,
            progress: Progress::default(),
        });
    };
    let commit = Checkout::of(store, board, config, item)
        .ok()
        .and_then(|checkout| checkout.commit);
    let unmerged = Unmerged {
        note,
        reason: &finalize_failure(&merging, Some(note), &config.agent_language()),
        commit: commit.as_deref(),
        max_rework: config.review_for(&board.slug).max_rework,
    };
    let (finalize, next) = store.fail_finalize_for_rework(board.id, &item.key, token, unmerged)?;
    let mut progress = Progress::default();
    match &next {
        Some(review) if review.step == AutoReviewStep::Stopped => {
            progress.notices.push(Notice::stopped(&item.key, review));
        }
        Some(_) => {
            Conductor::new(store, board, config).go_on(herdr, &item.key, &[], &mut progress);
        }
        None => {}
    }
    Ok(FailedMerge {
        finalize,
        next,
        progress,
    })
}

/// Leave an item to the human after all that a Reviewer has approved, and that was
/// about to be accepted, or returned because it could not be merged. Says which of
/// them it was, and is an error when it is too late.
pub(super) fn cancel_after_approval(store: &mut Store, item: &Item) -> anyhow::Result<TakeOver> {
    match store.take_over_review(item.id)? {
        TakeOver::Merging { finalizer } => Err(anyhow!(
            "{key} is already accepted and being merged by {finalizer}; run \
             `item finalize cancel {key}` to stop that and keep it in Review",
            key = item.key
        )),
        taken_over => Ok(taken_over),
    }
}

/// Go on with an item whose checks somebody has just run themselves.
pub fn after_checks_by_hand(
    store: &mut Store,
    herdr: &Herdr,
    board: &Board,
    config: &Config,
    key: &str,
) -> Progress {
    let mut progress = Progress::default();
    Conductor::new(store, board, config).go_on(herdr, key, &[], &mut progress);
    progress
}

/// Do what follows from the checks that this process ran in a tab.
pub fn after_checks(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    out: &mut dyn Write,
) -> anyhow::Result<()> {
    let item = store.get_item(board.id, key)?;
    let current = match &item {
        Some(item) => store.current_auto_review(item.id)?,
        None => None,
    };
    match current.filter(|review| review.step == AutoReviewStep::Checking) {
        Some(review) => run_steps(store, board, config, key, review.id, out),
        // Another process was faster.
        None => Ok(()),
    }
}

/// Do the steps that are due for an item in this process: `item review
/// continue`, which a tab was opened for.
pub fn run_steps(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    id: i64,
    out: &mut dyn Write,
) -> anyhow::Result<()> {
    let Some(_alive) = Alive::hold_in_turn(store, &lock_name(id))? else {
        return Err(anyhow!("another process is already at work on {key}"));
    };
    if config.settings_unreadable {
        if let Some(item) = store.get_item(board.id, key)?
            && let Some(review) = store
                .current_auto_review(item.id)?
                .filter(|review| review.id == id)
        {
            store.unclaim_auto_review(&review)?;
            let _ = writeln!(
                out,
                "{key} waits: config.toml cannot be read; Automatic Review goes on once the \
                 file is corrected"
            );
        }
        return Ok(());
    }
    Conductor::new(store, board, config).run_steps(key, id, out)
}

/// Whether the process that does the step in the tab of `review` exists.
pub(super) fn is_at_work(store: &Store, review: &AutoReview) -> bool {
    Alive::is_held(store, &lock_name(review.id))
}

/// Who asks what comes next.
#[derive(Debug, Clone, Copy)]
enum Caller<'a> {
    /// Any process that looks at the item, and what it knows about the agents.
    Passing(&'a [AgentStateUpdate]),
    /// The one that does the steps.
    Worker,
}

struct Conductor<'a> {
    store: &'a mut Store,
    board: &'a Board,
    config: &'a Config,
    /// Why the next Reviewer that this process starts is the fallback, if that is known already.
    shortage: Option<Shortage>,
    /// Whether the next Reviewer that this process starts is the configured one again, after it
    /// stopped without a verdict and its quota was there again.
    same_reviewer: bool,
    /// The moment at which this pass judges the agents, also for what follows from it.
    now: Timestamp,
}

impl<'a> Conductor<'a> {
    fn new(store: &'a mut Store, board: &'a Board, config: &'a Config) -> Self {
        Self::at(store, board, config, Timestamp::now())
    }

    fn at(store: &'a mut Store, board: &'a Board, config: &'a Config, now: Timestamp) -> Self {
        Self {
            store,
            board,
            config,
            shortage: None,
            same_reviewer: false,
            now,
        }
    }

    /// The item with its Automatic Review, while it is in Review.
    fn current(&self, key: &str) -> anyhow::Result<Option<(Item, AutoReview)>> {
        let item = self.store.get_item(self.board.id, key)?;
        let Some(item) = item.filter(|item| item.status == Status::Review) else {
            return Ok(None);
        };
        let review = self.store.current_auto_review(item.id)?;
        Ok(review.map(|review| (item, review)))
    }

    /// Take an item as far as it gets without waiting for anything.
    fn go_on(
        &mut self,
        herdr: &Herdr,
        key: &str,
        agents: &[AgentStateUpdate],
        progress: &mut Progress,
    ) {
        let notice = self.try_go_on(herdr, key, agents, &mut progress.warnings);
        progress.add(key, notice);
    }

    fn try_go_on(
        &mut self,
        herdr: &Herdr,
        key: &str,
        agents: &[AgentStateUpdate],
        warnings: &mut Vec<Message>,
    ) -> anyhow::Result<Option<Notice>> {
        let mut moved = false;
        loop {
            let Some((item, review)) = self.current(key)? else {
                return Ok(None);
            };
            if !self.goes_on(&review)? || self.has_to_wait(&item, &review)? {
                return Ok(None);
            }
            if self.leave_step(&item, &review, Caller::Passing(agents))? {
                moved = true;
                continue;
            }
            return match review.step {
                _ if review.is_waiting() => self.launch(herdr, &item, &review, warnings),
                // Whoever has stopped it says so.
                AutoReviewStep::Stopped if moved => Ok(Some(Notice::stopped(key, &review))),
                _ => Ok(None),
            };
        }
    }

    /// Whether the settings, which may have changed, still want the next step.
    fn goes_on(&mut self, review: &AutoReview) -> anyhow::Result<bool> {
        let settings = self.config.review_for(&self.board.slug);
        if review.step == AutoReviewStep::Accepting && !settings.auto_done {
            let next = NextStep::Approved;
            self.store.step_auto_review(review, next, false)?;
            return Ok(false);
        }
        Ok(is_wanted(&settings, review))
    }

    /// Whether an accepted item is in the Merge Queue, which takes it from here (see
    /// [`merge_queue`](super::merge_queue)), or checks that a human runs have to end
    /// first: the Done gate would refuse, and what they leave in the checkout may be gone
    /// in a moment.
    fn has_to_wait(&self, item: &Item, review: &AutoReview) -> anyhow::Result<bool> {
        if review.step != AutoReviewStep::Accepting {
            return Ok(false);
        }
        if self.store.queued_finalize(item.id)?.is_some() {
            return Ok(true);
        }
        if !review.is_waiting() {
            return Ok(false);
        }
        let round = self.store.current_check(item.id)?;
        Ok(round.is_some_and(|round| running_place(self.store, &round).is_some()))
    }

    /// Go to the next step if what the current one waits for has happened.
    /// `false` when it has not, or when another process was faster.
    fn leave_step(
        &mut self,
        item: &Item,
        review: &AutoReview,
        caller: Caller<'_>,
    ) -> anyhow::Result<bool> {
        let claimed = matches!(caller, Caller::Worker);
        match review.step {
            AutoReviewStep::Checking
            | AutoReviewStep::Asking
            | AutoReviewStep::CheckingQuota
            | AutoReviewStep::Returning
                if self.store.leave_to_human(review)? =>
            {
                Ok(true)
            }
            AutoReviewStep::Checking => self.leave_checking(item, review, claimed),
            AutoReviewStep::Asking if self.has_reviewer(review, claimed)? => {
                self.go_on_with_reviewer(review, claimed)
            }
            AutoReviewStep::Asking | AutoReviewStep::Returning
                if claimed || review.is_waiting() =>
            {
                match checkout_dir(self.store, self.board, self.config, item) {
                    Ok(_) => Ok(false),
                    // Waiting does not bring it back.
                    Err(error) => self.stop(review, StopCause::Failed, Some(&format!("{error:#}"))),
                }
            }
            AutoReviewStep::Accepting if claimed || review.is_waiting() => {
                if self.store.leave_to_human(review)? {
                    return Ok(true);
                }
                match obstacle(self.store, self.board, self.config, item, review)? {
                    Some(why) => self.stop(review, StopCause::NotAccepted, Some(&why)),
                    None => Ok(false),
                }
            }
            AutoReviewStep::CheckingQuota if self.is_judged(review)? => {
                self.leave_reviewing(item, review, caller)
            }
            AutoReviewStep::CheckingQuota if claimed || review.is_waiting() => {
                let can_go_on = self.may_fall_back(review)?.is_some()
                    && checkout_dir(self.store, self.board, self.config, item).is_ok();
                if can_go_on {
                    return Ok(false);
                }
                self.stop_without_verdict(review)
            }
            AutoReviewStep::Asking
            | AutoReviewStep::CheckingQuota
            | AutoReviewStep::Returning
            | AutoReviewStep::Accepting => {
                if !self.is_interrupted(review) {
                    return Ok(false);
                }
                Alive::forget(self.store, &lock_name(review.id));
                let (cause, what) = match review.step {
                    AutoReviewStep::Asking => (StopCause::Failed, AutoReview::ASKING_INTERRUPTED),
                    // Nobody knows more than before.
                    AutoReviewStep::CheckingQuota => return self.stop_without_verdict(review),
                    AutoReviewStep::Returning => {
                        (StopCause::Failed, AutoReview::RETURNING_INTERRUPTED)
                    }
                    // It had come as far as starting the Finalizer.
                    _ if self.store.leave_to_human(review)? => return Ok(true),
                    _ => (StopCause::NotAccepted, AutoReview::ACCEPTING_INTERRUPTED),
                };
                self.stop(review, cause, Some(what))
            }
            AutoReviewStep::Reviewing => self.leave_reviewing(item, review, caller),
            // The Reviewer has a verdict after all.
            AutoReviewStep::Stopped if self.is_judged(review)? => match review.review_id {
                Some(round) => Ok(self.store.resume_auto_review(round)?),
                None => Ok(false),
            },
            AutoReviewStep::Approved | AutoReviewStep::Stopped => Ok(false),
        }
    }

    /// Whether the process that has set out to do the step is gone, and has not done it.
    fn is_interrupted(&self, review: &AutoReview) -> bool {
        queue::is_gone(
            self.store,
            &lock_name(review.id),
            review.opened_at.as_deref(),
        )
    }

    /// Whether the Reviewer that `review` asks for is there already, or has even judged the
    /// item, while the process that has started it was killed before it could say so. As long as
    /// that one exists, it does that itself; if this one has `claimed` the step, it is gone.
    ///
    /// The round of a Reviewer that was cancelled or has exited is not it: that one may be from
    /// before another one was to be asked.
    fn has_reviewer(&self, review: &AutoReview, claimed: bool) -> anyhow::Result<bool> {
        let round = self.round_of(review)?;
        let is_there = round.is_some_and(|round| round.state != ReviewState::Cancelled);
        Ok(is_there && (claimed || self.is_interrupted(review)))
    }

    /// See [`Self::has_reviewer`]. Should it not have got its brief any more, it counts as
    /// stopped like any other one.
    fn go_on_with_reviewer(&mut self, review: &AutoReview, claimed: bool) -> anyhow::Result<bool> {
        if !claimed {
            Alive::forget(self.store, &lock_name(review.id));
        }
        let commit = self.round_of(review)?.and_then(|round| round.commit);
        let commit = commit.as_deref();
        let next = NextStep::Reviewing { commit };
        Ok(self.store.step_auto_review(review, next, true)?)
    }

    fn leave_checking(
        &mut self,
        item: &Item,
        review: &AutoReview,
        claimed: bool,
    ) -> anyhow::Result<bool> {
        let dod = self.config.dod_for(&self.board.slug);
        let Some(round) = self.store.current_check(item.id)? else {
            return Ok(self
                .store
                .step_auto_review(review, NextStep::Asking, claimed)?);
        };
        match round.state {
            CheckState::Pending | CheckState::Running => Ok(false),
            CheckState::Cancelled => {
                self.stop(review, StopCause::NoCheckResult, round.note.as_deref())
            }
            CheckState::Failed if dod.enforce == Enforce::Block => {
                let results = match self.store.latest_dod_check(item.id)? {
                    Some((_, results)) => results,
                    None => Vec::new(),
                };
                let failed: Vec<&str> = results
                    .iter()
                    .filter(|result| !result.passed)
                    .map(|result| result.text.as_str())
                    .collect();
                let summary = AutoReview::CHECKS_FAILED.replace("{}", &failed.join(", "));
                let reason = failed_checks(&results, &self.config.agent_language());
                let commit = round.commit.as_deref();
                self.decline(item, review, &reason, &summary, commit, claimed)
            }
            // Under `warn`, the Reviewer decides what a failed check means.
            CheckState::Passed | CheckState::Failed => {
                Ok(self
                    .store
                    .step_auto_review(review, NextStep::Asking, claimed)?)
            }
        }
    }

    fn leave_reviewing(
        &mut self,
        item: &Item,
        review: &AutoReview,
        caller: Caller<'_>,
    ) -> anyhow::Result<bool> {
        let Some(round) = self.round_of(review)? else {
            return Ok(false);
        };
        let agent = &round.reviewer_agent;
        match round.state {
            ReviewState::Pending => match caller {
                // An agent here can have the pane of a Reviewer in another session.
                Caller::Passing(agents)
                    if self.has_stopped(&round, review, agents)?
                        && self.store.other_session_of_review(round.id)?.is_none() =>
                {
                    self.leave_without_verdict(review)
                }
                _ => Ok(false),
            },
            ReviewState::Cancelled if round.has_exited() => self.leave_without_verdict(review),
            // It gave up itself, which takes some of its quota.
            ReviewState::Cancelled => self.stop(review, StopCause::NoVerdict, Some(agent)),
            ReviewState::Approved => {
                Ok(self
                    .store
                    .step_auto_review(review, NextStep::Approved, false)?)
            }
            ReviewState::Rejected => {
                let note = round.note.as_deref().and_then(|note| note.lines().next());
                let summary = match note {
                    Some(note) => AutoReview::REJECTED
                        .replacen("{}", agent, 1)
                        .replacen("{}", note, 1),
                    None => AutoReview::REJECTED_SILENTLY.replace("{}", agent),
                };
                let language = self.config.agent_language();
                let mut reason = rejection(&round, &language);
                if reason.is_empty() {
                    reason = if language.is_chinese() {
                        "Reviewer 没有说明原因。请对照验收标准逐条核对。"
                    } else {
                        "The Reviewer gave no reason. Check the work against every \
                         acceptance criterion."
                    }
                    .to_string();
                }
                let claimed = matches!(caller, Caller::Worker);
                self.decline(item, review, &reason, &summary, None, claimed)
            }
        }
    }

    /// Whether the Reviewer of a pending round has ended its turn, and not only until its tests
    /// are through. It may have a question, or wait to be told to go on.
    fn has_stopped(
        &self,
        round: &ItemReview,
        review: &AutoReview,
        agents: &[AgentStateUpdate],
    ) -> anyhow::Result<bool> {
        let agent = agents.iter().find(|agent| agent.is_reviewer_of(round));
        if !agent.is_some_and(|it| it.status.is_at_rest())
            || settles_in(review, self.now).is_some_and(|wait| wait.is_positive())
        {
            return Ok(false);
        }
        let tests = self.store.tests_of_reviewer(
            self.board.id,
            round,
            self.now,
            self.config.agent_test_limit(),
        )?;
        Ok(tests.excuse_for(self.now).is_none())
    }

    /// The review round that `review` waits for, or acts on.
    fn round_of(&self, review: &AutoReview) -> anyhow::Result<Option<ItemReview>> {
        Ok(match review.review_id {
            Some(id) => self.store.review_by_id(id)?,
            None => None,
        })
    }

    fn is_judged(&self, review: &AutoReview) -> anyhow::Result<bool> {
        let state = self.round_of(review)?.map(|round| round.state);
        Ok(matches!(
            state,
            Some(ReviewState::Approved | ReviewState::Rejected)
        ))
    }

    /// The kind of the Reviewer that `review` waits for, if the fallback reviews once more in
    /// case its quota is used up. That one has none: it would go on forever.
    fn may_fall_back(&self, review: &AutoReview) -> anyhow::Result<Option<String>> {
        let settings = self.config.review_for(&self.board.slug);
        if quota::fallback_of(&settings).is_none() {
            return Ok(None);
        }
        let round = self.round_of(review)?;
        let round = round.filter(|round| round.instead_of.is_none());
        let kind = round.and_then(|round| round.agent_kind);
        Ok(kind.filter(|kind| *kind == settings.agent))
    }

    /// The Reviewer is gone, or has stopped, without a verdict. Whether that is because of its
    /// quota takes seconds to find out. A sync must not wait for that, so a tab does.
    fn leave_without_verdict(&mut self, review: &AutoReview) -> anyhow::Result<bool> {
        if self.may_fall_back(review)?.is_none() {
            return self.stop_without_verdict(review);
        }
        let next = NextStep::CheckingQuota;
        Ok(self.store.step_auto_review(review, next, false)?)
    }

    fn stop_without_verdict(&mut self, review: &AutoReview) -> anyhow::Result<bool> {
        let agent = self.round_of(review)?.map(|round| round.reviewer_agent);
        self.stop(review, StopCause::NoVerdict, agent.as_deref())
    }

    /// The item is not good enough: return it, unless that was done often enough.
    fn decline(
        &mut self,
        item: &Item,
        review: &AutoReview,
        reason: &str,
        summary: &str,
        commit: Option<&str>,
        claimed: bool,
    ) -> anyhow::Result<bool> {
        let done = automatic_reworks(&self.store.events_for_item(item.id)?);
        if done >= self.config.review_for(&self.board.slug).max_rework as usize {
            return self.stop(review, StopCause::ReworkLimit, Some(summary));
        }
        let next = NextStep::Returning { reason, commit };
        Ok(self.store.step_auto_review(review, next, claimed)?)
    }

    fn stop(
        &mut self,
        review: &AutoReview,
        cause: StopCause,
        note: Option<&str>,
    ) -> anyhow::Result<bool> {
        let next = NextStep::Stopped { cause, note };
        Ok(self.store.step_auto_review(review, next, false)?)
    }

    /// Open a tab that does the step. `None` when another process does that.
    fn launch(
        &mut self,
        herdr: &Herdr,
        item: &Item,
        review: &AutoReview,
        warnings: &mut Vec<Message>,
    ) -> anyhow::Result<Option<Notice>> {
        let key = item.key.clone();
        let (what, label) = match review.step {
            AutoReviewStep::Asking => ("starts a Reviewer", "start review"),
            AutoReviewStep::CheckingQuota => ("checks the quota of its Reviewer", "check quota"),
            AutoReviewStep::Returning => ("returns it for Rework", "rework"),
            _ => ("accepts it", "accept"),
        };
        let waiting = |key, reason| Notice::Waiting { key, what, reason };
        // A human can move the item from any session. While its own exists, a tab here
        // would be out of place.
        if let Some(socket) = self.store.other_session_of_item(item.id)?
            && !has_ended(herdr, &socket)
        {
            let reason = "its agent runs in another Herdr session".to_string();
            return Ok(Some(waiting(key, reason)));
        }
        if !self.store.claim_auto_review(review)? {
            return Ok(None);
        }
        Ok(Some(
            match self.open_tab(herdr, item, review, label, warnings) {
                Ok(tab) => match review.step {
                    AutoReviewStep::Asking => Notice::Asking { key, tab },
                    AutoReviewStep::CheckingQuota => Notice::CheckingQuota { key, tab },
                    AutoReviewStep::Returning => Notice::Returning { key, tab },
                    _ => Notice::Accepting { key, tab },
                },
                Err(error) => {
                    self.store.release_auto_review(review)?;
                    waiting(key, format!("{error:#}"))
                }
            },
        ))
    }

    fn open_tab(
        &mut self,
        herdr: &Herdr,
        item: &Item,
        review: &AutoReview,
        what: &str,
        warnings: &mut Vec<Message>,
    ) -> anyhow::Result<String> {
        let (dir, recreated) = checkout_dir_ready(self.store, self.board, self.config, item)?;
        if let Some(warning) = recreated {
            warnings.push(warning);
        }
        let label = format!("{} · {what}", item_label(item));
        let mode = mode_of_the_work_in(self.store, self.board, self.config, item);
        let target = create_side_tab(self.store, herdr, self.board, item, mode, &dir, &label)?;
        if let Some(old) = &review.tab_id
            && self.store.auto_review_tab_is_here(review.id)?
        {
            // Its step is long done; only one tab is kept on record.
            let _ = super::board_pane::close_tab(herdr, old);
        }
        let tab = target.tab_id.as_deref();
        self.store
            .set_auto_review_tab(review.id, &target.workspace_id, tab)?;
        let id = review.id.to_string();
        tab::run(
            herdr,
            self.board,
            &target,
            &["item", "review", "continue", &item.key, "--id", &id],
        )?;
        Ok(target.tab_id.unwrap_or(target.pane_id))
    }

    /// Do one step after the other until there is something to wait for.
    fn run_steps(&mut self, key: &str, id: i64, out: &mut dyn Write) -> anyhow::Result<()> {
        let mut moved = false;
        loop {
            let current = self.current(key)?.filter(|(_, review)| review.id == id);
            let Some((item, review)) = current else {
                return Ok(());
            };
            if !self.goes_on(&review)? || self.store.queued_finalize(item.id)?.is_some() {
                return Ok(());
            }
            if self.leave_step(&item, &review, Caller::Worker)? {
                moved = true;
                continue;
            }
            let goes_on = match review.step {
                AutoReviewStep::Asking => self.ask(&item, &review, out)?,
                AutoReviewStep::CheckingQuota => self.check_quota(&review, out)?,
                AutoReviewStep::Returning => self.give_back(&item, &review, out)?,
                AutoReviewStep::Accepting => self.accept(&item, &review, out)?,
                AutoReviewStep::Stopped if moved => {
                    // The transcript is a service to whoever watches.
                    let notice = Notice::stopped(key, &review);
                    let _ = writeln!(out, "{}", notice.command_text());
                    let (store, board, config) = (&*self.store, self.board, self.config);
                    for warning in announce(store, board, config, Undelivered::Drop) {
                        let _ = writeln!(out, "warning: {warning}");
                    }
                    false
                }
                _ => false,
            };
            if !goes_on {
                return Ok(());
            }
            moved = true;
        }
    }

    /// Have the fallback review if the quota of the Reviewer is used up. If the quota is there
    /// again, have the configured Reviewer review once more: it may have run out while it was at
    /// work, and the board only came to look once the computer had slept for hours. Otherwise it
    /// has stopped for another reason, which is for the human to see.
    ///
    /// When the quota cannot be looked up, the last shortage that a review recorded on any board
    /// decides: while its renewal has not passed, the fallback reviews just the same.
    ///
    /// One that is only short of its quota could still have gone on.
    fn check_quota(&mut self, review: &AutoReview, out: &mut dyn Write) -> anyhow::Result<bool> {
        let Some(kind) = self.may_fall_back(review)? else {
            return self.stop_without_verdict(review);
        };
        let _ = writeln!(out, "\nchecking the quota of {kind}…");
        let quota = match quota::read(&kind) {
            Some(Ok(quota)) => quota,
            Some(Err(why)) => {
                let _ = writeln!(out, "it is not known: {why}");
                let recorded = self.store.last_shortage()?;
                let Some(shortage) = quota::recorded_shortage(recorded.as_ref(), &kind, self.now)
                else {
                    return self.stop_without_verdict(review);
                };
                return self.fall_back(review, &kind, shortage, out);
            }
            None => return self.stop_without_verdict(review),
        };
        match quota.shortage(&kind) {
            Some(shortage) if shortage.used_up => self.fall_back(review, &kind, shortage, out),
            // It is short, but could still have gone on.
            Some(_) => self.stop_without_verdict(review),
            None => {
                if self.store.ask_same_reviewer_again(review)? {
                    let _ = writeln!(out, "its quota is there again; asking {kind} once more");
                    self.same_reviewer = true;
                    Ok(true)
                } else {
                    self.stop_without_verdict(review)
                }
            }
        }
    }

    /// Cancel the round of `kind` and have the fallback review the same commit for `shortage`.
    fn fall_back(
        &mut self,
        review: &AutoReview,
        kind: &str,
        shortage: Shortage,
        out: &mut dyn Write,
    ) -> anyhow::Result<bool> {
        let _ = writeln!(out, "{}", shortage.message());
        // If it is too late for that, whoever was faster has decided what comes next.
        if self.store.ask_another_reviewer(review, kind)? {
            self.shortage = Some(shortage);
        }
        Ok(true)
    }

    fn ask(
        &mut self,
        item: &Item,
        review: &AutoReview,
        out: &mut dyn Write,
    ) -> anyhow::Result<bool> {
        let _ = writeln!(out, "\nstarting a Reviewer for {}…", item.key);
        let options = match self.shortage.take() {
            Some(known) => ReviewOptions::with_shortage(self.config, self.board, Some(known)),
            None if self.same_reviewer => ReviewOptions::from_config(self.config, self.board, None),
            None => {
                let recorded = self.store.last_shortage()?;
                ReviewOptions::for_next(self.config, self.board, recorded.as_ref())
            }
        };
        self.same_reviewer = false;
        let options = ReviewOptions {
            auto_review: Some(review.id),
            ..options
        };
        let checkout = Checkout::of(self.store, self.board, self.config, item);
        let commit = checkout.ok().and_then(|checkout| checkout.commit);
        let asked = request_review(self.store, self.board, item, &options);
        let outcome = match asked {
            Ok(outcome) => outcome,
            Err(error) => {
                let note = match format!("{error:#}") {
                    why if is_waiting(&error) => why,
                    why => AutoReview::NOT_STARTED.replace("{}", &why),
                };
                return self.stop(review, StopCause::Failed, Some(&note));
            }
        };
        let _ = writeln!(out, "{} reviews {}", outcome.agent_name, item.key);
        if let Some(warning) = &outcome.warning {
            let _ = writeln!(out, "warning: {warning}");
        }
        let next = NextStep::Reviewing {
            commit: commit.as_deref(),
        };
        Ok(self.store.step_auto_review(review, next, true)?)
    }

    fn give_back(
        &mut self,
        item: &Item,
        review: &AutoReview,
        out: &mut dyn Write,
    ) -> anyhow::Result<bool> {
        let key = &item.key;
        let _ = writeln!(out, "\nreturning {key} for Rework…");
        let unmerged_base = self.unmerged_base(item, review)?;
        let round = match review.review_id {
            Some(id) => self.store.review_by_id(id)?,
            None => None,
        };
        // An approved review is only returned when its merge failed; a
        // rejected one when the Reviewer said no; otherwise the checks failed.
        let (kind, agent_kind) = match round.as_ref().map(|round| round.state) {
            Some(ReviewState::Approved) => (ReworkKind::Merge, None),
            Some(ReviewState::Rejected) => (
                ReworkKind::Review,
                round.as_ref().and_then(|round| round.agent_kind.clone()),
            ),
            _ => (ReworkKind::Checks, None),
        };
        let options = StartOptions::from_config(self.config, self.board, None);
        let returned = options.and_then(|options| {
            let rework = NewRework {
                by: ReworkBy::AutomaticReview,
                kind: Some(kind),
                agent_kind: agent_kind.as_deref(),
                reason: review.reason.as_deref().unwrap_or_default(),
                commit: review.commit.as_deref(),
                unmerged_base: unmerged_base.as_deref(),
            };
            let (store, board, config) = (&mut *self.store, self.board, self.config);
            rework_item(store, board, config, key, rework, &options, &mut |step| {
                let _ = writeln!(out, "{key}: {step}");
            })
        });
        match returned {
            Ok(outcome) => {
                let status = outcome.item.column().label();
                let _ = match &outcome.handed_over_from {
                    Some(from) => writeln!(
                        out,
                        "{key} is {status} again, for another machine than {from}, which is away"
                    ),
                    None => {
                        let who = outcome.machine.as_ref().unwrap_or(&outcome.agent);
                        writeln!(out, "{key} is {status} again, with {who}")
                    }
                };
                for warning in &outcome.warnings {
                    let _ = writeln!(out, "warning: {warning}");
                }
                if let Some(started) = &outcome.started {
                    self.say_left_open(key, &started.left_open, out)?;
                }
                Ok(false)
            }
            Err(error) => {
                let note = refused_because(&error);
                let known = format!("{key} stays in Review: ");
                let note = note.strip_prefix(&known).unwrap_or(&note);
                self.stop(review, StopCause::Failed, Some(note))
            }
        }
    }

    /// The Base Branch that the item could not be merged into, if that is why
    /// `review` returns it: nothing else that is returned was approved. Without a
    /// branch of its own, the item has none.
    fn unmerged_base(&self, item: &Item, review: &AutoReview) -> anyhow::Result<Option<String>> {
        let round = match review.review_id {
            Some(id) => self.store.review_by_id(id)?,
            None => None,
        };
        if round.is_none_or(|round| round.state != ReviewState::Approved) {
            return Ok(None);
        }
        let failed = self.store.current_finalize(item.id)?;
        let failed = failed.filter(|round| round.state == FinalizeState::Failed);
        Ok(failed.and_then(|round| round.base_ref))
    }

    /// Accept an item the way a human does with `d`.
    fn accept(
        &mut self,
        item: &Item,
        review: &AutoReview,
        out: &mut dyn Write,
    ) -> anyhow::Result<bool> {
        let key = &item.key;
        let _ = writeln!(out, "\naccepting {key}…");
        // Accepting runs the checks that have not passed yet. Whether the checkout
        // can be used at all is for `move_one` to say.
        let dod = self.config.dod_for(&self.board.slug);
        let dir = (dod.gate_active())
            .then(|| checkout_dir(self.store, self.board, self.config, item).ok())
            .flatten();
        let checks = dir
            .clone()
            .map(|dir| Checks::plan(self.store, dod, item, dir));
        let _turn = if checks.is_some_and(|checks| checks.is_ok_and(|it| !it.all_passed())) {
            let store = &*self.store;
            // If nobody wants it any more, `move_one` finds that out as well.
            let mut is_wanted = || store.is_accepting(review.id).unwrap_or(true);
            let runner = Runner::Acceptance(item.id);
            let mut say = |ahead| checks::say_ahead(ahead, out);
            let checkout = dir.as_deref();
            match check_queue::take_turn(
                store,
                self.config,
                runner,
                checkout,
                &mut is_wanted,
                &mut say,
            ) {
                Ok(turn) => turn,
                Err(error) => {
                    let why = format!("{error:#}");
                    return self.stop(review, StopCause::NotAccepted, Some(&why));
                }
            }
        } else {
            None
        };
        let _checkout = dir.and_then(|dir| checks::take_turn(&dir, out).ok());
        let options = MoveOptions {
            accepting: Some(review.id),
            ..MoveOptions::default()
        };
        let (store, board, config) = (&mut *self.store, self.board, self.config);
        let outcome = match move_one(store, board, config, key, Status::Done, options) {
            Ok(outcome) => outcome,
            Err(error) if is_cancelled_merge(&error) => {
                let _ = writeln!(out, "{error:#}");
                return Ok(false);
            }
            // This changes nothing if somebody else has begun to deal with it.
            Err(error) => {
                let why = refused_because(&error);
                return self.stop(review, StopCause::NotAccepted, Some(&why));
            }
        };
        for warning in &outcome.warnings {
            let _ = writeln!(out, "warning: {warning}");
        }
        let _ = match (&outcome.finalize_started, &outcome.merge_queued) {
            (Some(finalizer), _) => {
                // The Finalizer goes on from here.
                self.store.end_auto_review(review.id)?;
                writeln!(out, "{} merges {key}", finalizer.agent_name)
            }
            // The Merge Queue does, and needs to know what was approved.
            (None, Some(queued)) => writeln!(out, "{key} is {}", queued.standing()),
            (None, None) => writeln!(out, "{key} is Done"),
        };
        for notice in &outcome.review_notices {
            let _ = writeln!(out, "{}", notice.command_text());
        }
        self.say_left_open(key, &outcome.left_open, out)?;
        Ok(false)
    }

    /// Say in which Herdr session the tab of an item stays open. The history has it
    /// too: the tab with this transcript closes before the human may have seen it.
    fn say_left_open(
        &mut self,
        key: &str,
        left_open: &LeftOpen,
        out: &mut dyn Write,
    ) -> anyhow::Result<()> {
        for message in left_open.messages() {
            let _ = writeln!(out, "warning: {message}");
            let (kind, note) = (EventKind::TabLeftOpen, message.to_string());
            self.store
                .record_item_event(self.board.id, key, kind, Some(&note))?;
        }
        Ok(())
    }
}

/// Why an item could not be returned or accepted. The TUI translates what
/// [`AutoReview`] has words for.
fn refused_because(error: &anyhow::Error) -> String {
    match error.downcast_ref::<Refusal>() {
        Some(Refusal::OpenDependencies { blockers, .. }) => {
            AutoReview::OPEN_DEPENDENCIES.replace("{}", &blockers.join(", "))
        }
        _ => format!("{error:#}"),
    }
}

/// How long the state of a Reviewer says nothing yet, as of `now`: a new one is idle until it
/// has read its brief, and what a sync knows about the agents may be a moment old. A negative
/// duration means that the grace is over already.
fn settles_in(review: &AutoReview, now: Timestamp) -> Option<SignedDuration> {
    let began: Timestamp = review.opened_at.as_deref()?.parse().ok()?;
    let settled = began + review_settle_grace();
    Some(now.duration_until(settled))
}

/// How long to wait before [`advance_at`] looks again whether the Reviewer in `pane_id` ended
/// without a verdict, if it seems to have: no event will follow then, nor when its tests are
/// through. It is worked out as of `now`, the same moment at which [`advance_at`] judged the
/// Reviewer. One whose grace is over is looked at again at once, not never, unless it has
/// stopped already.
pub fn reviewer_settles_in(
    store: &Store,
    config: &Config,
    board: &Board,
    pane_id: &str,
    agents: &[AgentStateUpdate],
    now: Timestamp,
) -> anyhow::Result<Option<SettlesIn>> {
    if !is_on(config, board) {
        return Ok(None);
    }
    let mut longest: Option<SettlesIn> = None;
    for (_, review, session) in store.open_auto_reviews(board.id)? {
        if review.step != AutoReviewStep::Reviewing || session.is_some() {
            continue;
        }
        let round = match review.review_id {
            Some(id) => store.review_by_id(id)?,
            None => None,
        };
        let Some(round) = round.filter(ItemReview::is_pending) else {
            continue;
        };
        let agent = agents.iter().find(|agent| agent.is_reviewer_of(&round));
        let pane = agent.map_or(&round.reviewer_pane, |agent| &agent.pane_id);
        let over = agent.is_none_or(|it| it.status.is_at_rest());
        if !over || pane.as_deref() != Some(pane_id) {
            continue;
        }
        let settles = settles_in(&review, now).map(|wait| wait.max(SignedDuration::ZERO));
        let wait = match agent {
            // Nobody waits for the tests of one that is gone.
            None => settles.map(|settle| SettlesIn {
                settle: Some(settle),
                ..SettlesIn::default()
            }),
            Some(_) => {
                let tests =
                    store.tests_of_reviewer(board.id, &round, now, config.agent_test_limit())?;
                let excuse = tests.excuse_for(now);
                match tests {
                    ItemChecks::Running => excuse.map(|excuse| SettlesIn {
                        checks_running: Some(settles.map_or(excuse, |it| it.max(excuse))),
                        ..SettlesIn::default()
                    }),
                    ItemChecks::Ended(_) => settles.max(excuse).map(|wait| SettlesIn {
                        checks_ended: Some(wait),
                        ..SettlesIn::default()
                    }),
                    ItemChecks::None => settles.map(|settle| SettlesIn {
                        settle: Some(settle),
                        ..SettlesIn::default()
                    }),
                }
            }
        };
        let Some(wait) = wait else {
            continue;
        };
        longest = Some(longest.map_or(wait, |it| it.joined(wait)));
    }
    Ok(longest)
}

#[cfg(test)]
mod tests;
