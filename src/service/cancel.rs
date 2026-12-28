//! Cancelling the review or the merge that goes on for an item, which stays in Review.

use super::auto_review::{self, Progress};
use super::merge_queue;
use super::notify::{Undelivered, announce};
use crate::config::Config;
use crate::domain::{Board, ItemFinalize, ItemReview, Message, ReviewState};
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
/// `caller_pane` is the Herdr pane the request comes from: the Reviewer may give up.
pub fn cancel_review(
    store: &mut Store,
    board: &Board,
    config: &Config,
    key: &str,
    note: Option<&str>,
    caller_pane: Option<&str>,
) -> anyhow::Result<(CancelledReview, Progress)> {
    if let Some(item) = store.get_item(board.id, key)?
        && let Some(approved) = store.current_review(item.id)?
        && approved.state == ReviewState::Approved
    {
        let kept = auto_review::cancel_after_approval(store, &item)?;
        if kept != TakeOver::Nothing {
            let kept = CancelledReview::Kept { kept, approved };
            // It may just have been its turn to be merged.
            let next = merge_queue::advance(store, &Herdr::new(), board, config);
            return Ok((kept, next));
        }
    }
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
    let next = merge_queue::advance(store, &Herdr::new(), board, config);
    Ok((cancelled, next))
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

/// One review or merge of an item, which the board shows before it is cancelled.
#[derive(Debug, Clone)]
pub enum Round {
    Review(ItemReview),
    Merge(ItemFinalize),
}

impl Round {
    /// Who does it. Empty for a merge whose turn has not come.
    pub fn agent(&self) -> &str {
        match self {
            Self::Review(review) => &review.reviewer_agent,
            Self::Merge(finalize) => &finalize.agent,
        }
    }

    pub fn requested_at(&self) -> &str {
        match self {
            Self::Review(review) => &review.requested_at,
            Self::Merge(finalize) => &finalize.requested_at,
        }
    }

    /// Whether there is something to cancel: also a merge that waits for its turn.
    pub fn is_open(&self) -> bool {
        match self {
            Self::Review(review) => review.is_pending(),
            Self::Merge(finalize) => finalize.is_open(),
        }
    }

    /// Whether it is a merge that has no Finalizer yet.
    pub fn is_queued(&self) -> bool {
        matches!(self, Self::Merge(finalize) if finalize.is_queued())
    }

    /// How it stands. The UI translates it.
    pub fn standing(&self) -> Message {
        match self {
            Self::Review(review) => Message::new(review.state.label(), []),
            Self::Merge(finalize) if finalize.is_queued() => finalize.standing(),
            Self::Merge(finalize) => Message::new(finalize.state.label(), []),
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
            let next = merge_queue::advance(store, &Herdr::new(), board, config);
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
