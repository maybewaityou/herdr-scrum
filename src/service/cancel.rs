//! Cancelling what goes on for an item, or waits for its turn: the review or the merge of
//! one that stays in Review, or the start of one that stays Ready.

use super::auto_review::{self, Progress};
use super::notify::{Undelivered, announce};
use super::queue;
use super::refusal::Refusal;
use crate::config::Config;
use crate::domain::{Board, ItemFinalize, ItemReview, Message, QueuedStart, ReviewState};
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

/// Take an item out of the Start Queue, also while its agent is being started. It stays
/// Ready, and the next one gets its place.
pub fn cancel_start(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
) -> anyhow::Result<(QueuedStart, Progress)> {
    let item = store
        .get_item(board.id, key)?
        .ok_or_else(|| StoreError::ItemNotFound(key.to_string()))?;
    let not_queued = || Refusal::NotInStartQueue {
        key: item.key.clone(),
    };
    let queued = store.queued_start(&item)?.ok_or_else(not_queued)?;
    if !store.unqueue_start(queued.id, None)? {
        return Err(not_queued().into());
    }
    let next = queue::advance(store, &Herdr::new(), board, config);
    Ok((queued, next))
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
}

impl Round {
    /// Who does it, or will. Empty for a merge whose turn has not come.
    pub fn agent(&self) -> &str {
        match self {
            Self::Review(review) => &review.reviewer_agent,
            Self::Merge(finalize) => &finalize.agent,
            Self::Start(queued) => &queued.agent,
        }
    }

    /// Whether the human can go to that agent.
    pub fn has_agent(&self) -> bool {
        match self {
            Self::Review(_) => self.is_open(),
            Self::Merge(finalize) => finalize.is_pending(),
            Self::Start(_) => false,
        }
    }

    pub fn requested_at(&self) -> &str {
        match self {
            Self::Review(review) => &review.requested_at,
            Self::Merge(finalize) => &finalize.requested_at,
            Self::Start(queued) => queued.starting_since.as_ref().unwrap_or(&queued.queued_at),
        }
    }

    /// Whether there is something to cancel: also what waits for its turn.
    pub fn is_open(&self) -> bool {
        match self {
            Self::Review(review) => review.is_pending(),
            Self::Merge(finalize) => finalize.is_open(),
            Self::Start(queued) => queued.is_open(),
        }
    }

    /// Whether it is a merge that has no Finalizer yet, or a start that waits.
    pub fn is_queued(&self) -> bool {
        match self {
            Self::Review(_) => false,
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
        }
    }

    /// The same round as it is now, which others may have ended.
    pub fn reload(&mut self, store: &Store) -> Result<(), StoreError> {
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
                if let Some(now) = store.queued_start_by_id(queued.id)? {
                    *queued = now;
                }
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
    pub warnings: Vec<String>,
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
    let mut warnings = Vec::new();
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
            let cancelled = store.unqueue_start(queued.id, None)?;
            let next = queue::advance(store, &Herdr::new(), board, config);
            warnings = next.warnings;
            cancelled
        }
    };
    round.reload(store)?;
    Ok(CancelledRound {
        round,
        cancelled,
        warnings,
    })
}
