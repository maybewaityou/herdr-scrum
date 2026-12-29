//! Cancelling what goes on for an item, or waits for its turn: the review or the merge of
//! one that stays in Review, or the start of one that stays Ready.

use super::auto_review::{self, Progress};
use super::live_connection;
use super::machine_choice::machine_rules;
use super::notify::{Undelivered, announce};
use super::queue;
use super::refusal::Refusal;
use crate::config::Config;
use crate::domain::dispatch::Dispatch;
use crate::domain::{
    Board, Item, ItemFinalize, ItemReview, Message, QueuedStart, ReviewState, StartState,
};
use crate::herdr::Herdr;
use crate::store::{Store, StoreError, TakeOver};

/// What there was to cancel about the review of an item.
#[derive(Debug)]
pub enum CancelledReview {
    /// The review itself.
    Round(ItemReview),
    /// It was approved already. Now the item is not accepted, or returned because it
    /// could not be merged, without the human.
    Kept {
        kept: TakeOver,
        approved: ItemReview,
    },
}

/// Cancel the review of an item, or what is about to follow from its approval.
/// An item that the human has accepted keeps its place in the Merge Queue: that is for
/// [`cancel_merge`]. `caller_pane` is the Herdr pane the request comes from: the Reviewer
/// may give up.
pub fn cancel_review(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    note: Option<&str>,
    caller_pane: Option<&str>,
) -> anyhow::Result<(CancelledReview, Progress)> {
    let item = store
        .get_item(board.id, key)?
        .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
    if let Some(approved) = store.current_review(item.id)?
        && approved.state == ReviewState::Approved
    {
        let kept = auto_review::cancel_after_approval(store, &item)?;
        if kept != TakeOver::Nothing {
            let kept = CancelledReview::Kept { kept, approved };
            // It may just have been its turn to be merged.
            let next = queue::advance(store, &Herdr::new(), board, config);
            return Ok((kept, next));
        }
    }
    // What is still in the Merge Queue was accepted by the human, which this does not undo.
    store.guard_not_queued(&item)?;
    let review = store.cancel_review(board.id, key, note, caller_pane)?;
    let progress = settle_review(store, board, config, key, &review, caller_pane)?;
    Ok((CancelledReview::Round(review), progress))
}

/// Cancel the merge of an item, or take it out of the Merge Queue. The next one gets its
/// turn if the item was being merged.
pub fn cancel_merge(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    note: Option<&str>,
) -> anyhow::Result<(ItemFinalize, Progress)> {
    let cancelled = store.cancel_finalize(board.id, key, note)?;
    let next = queue::advance(store, &Herdr::new(), board, config);
    Ok((cancelled, next))
}

/// The start of an agent that a human has called off.
#[derive(Debug)]
pub struct CancelledStart {
    /// Whether it was the item's turn already, and somebody was starting the agent.
    pub was_starting: bool,
    /// The other Machine that the item is still assigned to.
    pub machine: Option<String>,
}

/// Take an item out of the Start Queue, also while its agent is being started. One that is on
/// its way to another Machine has left the queue; its Dispatch is over then, and the other
/// Machine stops whatever it has begun. The item stays Ready and assigned, and the next one gets
/// its place.
pub fn cancel_start(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
) -> anyhow::Result<(CancelledStart, Progress)> {
    let item = store
        .get_item(board.id, key)?
        .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
    let queued = store.queued_start(&item)?;
    let cancelled = match queued {
        Some(queued) if store.unqueue_start(queued.id, None)? => CancelledStart {
            was_starting: queued.is_starting(),
            machine: queued.destination.map(|destination| destination.machine),
        },
        // It may have been dispatched in this moment.
        _ => {
            let dispatch = cancel_dispatch(store, &item)?.ok_or(Refusal::NotInStartQueue {
                key: item.key.clone(),
            })?;
            CancelledStart {
                was_starting: true,
                machine: Some(dispatch.machine),
            }
        }
    };
    let next = queue::advance(store, &Herdr::new(), board, config);
    Ok((cancelled, next))
}

/// [`cancel_dispatch`] by the key of the item. Returns whether there was anything to call off.
fn cancel_dispatch_of(store: &mut Store, board: &Board, key: &str) -> Result<bool, StoreError> {
    let item = store.get_item(board.id, key)?;
    let item = item.ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
    Ok(cancel_dispatch(store, &item)?.is_some())
}

/// Call off an item that is on its way to another Machine, as long as no agent has started
/// there. `None` if there is nothing to call off. The other Machine need not be reached: whatever
/// it says about the Dispatch has no effect any more.
fn cancel_dispatch(store: &mut Store, item: &Item) -> Result<Option<Dispatch>, StoreError> {
    let cancelled = store.cancel_dispatch(item)?;
    if cancelled.is_some() {
        live_connection::wake(store);
    }
    Ok(cancelled)
}

/// What follows once a review is cancelled.
fn settle_review(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    review: &ItemReview,
    caller_pane: Option<&str>,
) -> anyhow::Result<Progress> {
    let herdr = Herdr::new();
    let mut progress = auto_review::after_cancelled_review(
        store,
        &herdr,
        board,
        config,
        key,
        review,
        caller_pane,
    )?;
    let undelivered = announce(store, board, config, Undelivered::LeaveToSync);
    progress.warnings.extend(undelivered);
    Ok(progress)
}

/// One review or merge of an item, or the start of its agent, which the board shows before
/// it is cancelled.
#[derive(Debug, Clone)]
pub enum Round {
    Review(ItemReview),
    Merge(ItemFinalize),
    Start(QueuedStart),
    /// The start of an agent on another Machine, for as long as that has not said whether it
    /// works.
    Dispatch {
        dispatch: Dispatch,
        is_open: bool,
    },
}

impl Round {
    /// Who does it, or will. Empty for a merge whose turn has not come, and for what goes on at
    /// another Machine.
    pub fn agent(&self) -> &str {
        match self {
            Self::Review(review) => &review.reviewer_agent,
            Self::Merge(finalize) => &finalize.agent,
            Self::Start(queued) => &queued.agent,
            Self::Dispatch { .. } => "",
        }
    }

    /// The other Machine where an agent starts.
    pub fn machine(&self) -> Option<&str> {
        match self {
            Self::Review(_) | Self::Merge(_) => None,
            Self::Start(queued) => queued.machine(),
            Self::Dispatch { dispatch, .. } => Some(&dispatch.machine),
        }
    }

    /// Whether the human can go to that agent.
    pub fn has_agent(&self) -> bool {
        match self {
            Self::Review(_) => self.is_open(),
            Self::Merge(finalize) => finalize.is_pending(),
            Self::Start(_) | Self::Dispatch { .. } => false,
        }
    }

    pub fn requested_at(&self) -> String {
        match self {
            Self::Review(review) => review.requested_at.clone(),
            Self::Merge(finalize) => finalize.requested_at.clone(),
            Self::Start(queued) => {
                let since = queued.starting_since.as_ref();
                since.unwrap_or(&queued.queued_at).clone()
            }
            Self::Dispatch { dispatch, .. } => dispatch.dispatched_at.to_string(),
        }
    }

    /// Whether there is something to cancel: also what waits for its turn.
    pub fn is_open(&self) -> bool {
        match self {
            Self::Review(review) => review.is_pending(),
            Self::Merge(finalize) => finalize.is_open(),
            Self::Start(queued) => queued.is_open(),
            Self::Dispatch { is_open, .. } => *is_open,
        }
    }

    /// Whether it is a merge that has no Finalizer yet, or a start that waits.
    pub fn is_queued(&self) -> bool {
        match self {
            Self::Review(_) | Self::Dispatch { .. } => false,
            Self::Merge(finalize) => finalize.is_queued(),
            Self::Start(queued) => queued.is_open() && !queued.is_starting(),
        }
    }

    /// How it stands. The UI translates it.
    pub fn standing(&self) -> Message {
        match self {
            Self::Review(review) => Message::new(review.state.label(), []),
            Self::Merge(finalize) if finalize.is_queued() => finalize.standing(),
            Self::Merge(finalize) => Message::new(finalize.state.label(), []),
            Self::Start(queued) => queued.standing(),
            Self::Dispatch { dispatch, is_open } => {
                let template = match dispatch.started_at {
                    Some(_) => "its agent works on {}",
                    None if *is_open => "starting on {}",
                    None => "not on its way to {} any more",
                };
                Message::new(template, [dispatch.machine.clone()])
            }
        }
    }

    /// The same round as it is now, which others may have ended. Once an item is dispatched from
    /// the queue, its start goes on at the other Machine.
    pub fn reload(
        &mut self,
        store: &Store,
        board: &Board,
        config: &Config,
    ) -> Result<(), StoreError> {
        match self {
            Self::Review(review) => {
                if let Some(now) = store.review_by_id(review.id)? {
                    *review = now;
                }
            }
            Self::Merge(finalize) => {
                if let Some(now) = store.finalize_by_id(finalize.id)? {
                    *finalize = now;
                }
            }
            Self::Start(queued) => {
                let rules = machine_rules(store, board, config)?;
                if let Some(now) = store.queued_start_by_id(queued.id, &rules)? {
                    *queued = now;
                }
                let dispatch = match queued.state {
                    StartState::Started => store.open_dispatch(queued.item_id)?,
                    _ => None,
                };
                if let Some(dispatch) = dispatch.filter(Dispatch::is_starting) {
                    let is_open = true;
                    *self = Self::Dispatch { dispatch, is_open };
                }
            }
            Self::Dispatch { dispatch, is_open } => {
                let now = store.open_dispatch(dispatch.item_id)?;
                let now = now.filter(|now| now.id == dispatch.id);
                *is_open = now.as_ref().is_some_and(Dispatch::is_starting);
                *dispatch = now.unwrap_or_else(|| dispatch.clone());
            }
        }
        Ok(())
    }
}

/// What came of [`cancel_round`].
#[derive(Debug)]
pub struct CancelledRound {
    /// As it is now.
    pub round: Round,
    /// `false` if it was over before, and nothing has changed.
    pub cancelled: bool,
    pub warnings: Vec<Message>,
}

/// Cancel the `round` that a human has seen, as [`cancel_review`] and [`cancel_merge`]
/// do. If it is over by now, they did not mean what goes on instead: the merge after an
/// approval, or another review.
pub fn cancel_round(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    mut round: Round,
) -> anyhow::Result<CancelledRound> {
    let mut warnings: Vec<Message> = Vec::new();
    let cancelled = match &round {
        Round::Review(review) => {
            let cancelled = store.cancel_review_round(review.id, None, None)?;
            if cancelled {
                let progress = settle_review(store, board, config, key, review, None)?;
                warnings = progress.warnings;
            }
            cancelled
        }
        Round::Merge(finalize) => {
            let cancelled = store.cancel_finalize_round(finalize.id, None)?;
            let next = queue::advance(store, &Herdr::new(), board, config);
            warnings = next.warnings;
            cancelled
        }
        Round::Start(queued) => {
            // It may have been dispatched in this moment. That is what they did not want.
            let may_be_gone = queued.machine().is_some() || queued.choice.is_some();
            let cancelled = store.unqueue_start(queued.id, None)?
                || may_be_gone && cancel_dispatch_of(store, board, key)?;
            let next = queue::advance(store, &Herdr::new(), board, config);
            warnings = next.warnings;
            cancelled
        }
        Round::Dispatch { .. } => {
            let cancelled = cancel_dispatch_of(store, board, key)?;
            let next = queue::advance(store, &Herdr::new(), board, config);
            warnings = next.warnings;
            cancelled
        }
    };
    round.reload(store, board, config)?;
    Ok(CancelledRound {
        round,
        cancelled,
        warnings,
    })
}
