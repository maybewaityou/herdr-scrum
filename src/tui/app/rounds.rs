//! The review, the merge or the start of an agent that goes on for an item, or that it
//! waits for: what the board says about it, and cancelling it or going to whoever does it.

use crossterm::event::KeyCode;

use super::App;
use super::forms::RoundDialog;
use crate::domain::Item;
use crate::domain::dispatch::Dispatch;
use crate::service::{Round, cancel_round, chosen_queue};
use crate::tui::ui::{self, StatusText, status_text};

impl App {
    /// Show the review of an item that is under way. `false` if there is none, or if its
    /// Reviewer has given up and is in nobody's way.
    pub(super) fn show_review(&mut self, item: &Item) -> bool {
        match self.store.blocking_review(item.id) {
            Ok(review) => self.show_round(item, review.map(Round::Review)),
            Err(error) => {
                self.view.error(status_text!("review: {}", error));
                true
            }
        }
    }

    /// The same for its merge, also while it waits for its turn.
    pub(super) fn show_merge(&mut self, item: &Item) -> bool {
        let queued = self.store.queued_finalize(item.id);
        let merge = queued.and_then(|queued| match queued {
            Some(queued) => Ok(Some(queued)),
            None => self.store.blocking_finalize(item.id),
        });
        match merge {
            Ok(finalize) => self.show_round(item, finalize.map(Round::Merge)),
            Err(error) => {
                self.view.error(status_text!("finalize: {}", error));
                true
            }
        }
    }

    /// The same for the start of its agent, also while it waits for its turn, or if that is
    /// under way at another Machine.
    pub(super) fn show_start(&mut self, item: &Item) -> bool {
        let start = self.store.open_dispatch(item.id).and_then(|open| {
            Ok(match open.filter(Dispatch::is_starting) {
                Some(dispatch) => {
                    let is_open = true;
                    Some(Round::Dispatch { dispatch, is_open })
                }
                None => {
                    let queue = chosen_queue(&self.store, &self.board, &self.config)?;
                    let mut queue = queue.into_iter().map(|(_, queued)| queued);
                    let queued = queue.find(|queued| queued.item_id == item.id);
                    queued.map(Round::Start)
                }
            })
        });
        match start {
            Ok(start) => self.show_round(item, start),
            Err(error) => {
                self.view.error(status_text!("start: {}", error));
                true
            }
        }
    }

    fn show_round(&mut self, item: &Item, round: Option<Round>) -> bool {
        let dialog = round.map(|round| RoundDialog {
            item_key: item.key.clone(),
            round,
            confirms: false,
        });
        let is_open = dialog.is_some();
        self.view.round_dialog = dialog;
        is_open
    }

    /// The round may have ended while its dialog is open. That stays open: the next key
    /// is meant for it, and `Esc` on the board would quit.
    pub(super) fn refresh_round_dialog(&mut self) -> Option<StatusText> {
        let dialog = self.view.round_dialog.as_mut()?;
        let was_queued = dialog.round.is_queued();
        if let Err(error) = dialog.round.reload(&self.store, &self.board, &self.config) {
            return Some(match &dialog.round {
                Round::Review(_) => status_text!("reviews: {}", error),
                Round::Merge(_) => status_text!("finalizes: {}", error),
                Round::Start(_) => status_text!("start queue: {}", error),
                Round::Dispatch { .. } => status_text!("dispatches: {}", error),
            });
        }
        // They were asked about something else.
        dialog.confirms &= dialog.round.is_open() && dialog.round.is_queued() == was_queued;
        None
    }

    pub(super) fn key_round(&mut self, code: KeyCode) {
        let quit = self.view.keymap.is_quit(code);
        let Some(dialog) = &self.view.round_dialog else {
            return;
        };
        let is_open = dialog.round.is_open();
        let confirms = dialog.confirms;
        let has_agent = dialog.round.has_agent();
        if quit || code == KeyCode::Esc {
            if confirms {
                if let Some(dialog) = &mut self.view.round_dialog {
                    dialog.confirms = false;
                }
                return;
            }
            let Some(RoundDialog {
                item_key, round, ..
            }) = self.view.round_dialog.take()
            else {
                return;
            };
            if !is_open {
                return;
            }
            match round {
                Round::Review(_) => self
                    .view
                    .info(status_text!("{}: the review goes on", item_key)),
                Round::Merge(merge) if merge.is_queued() => self
                    .view
                    .info(status_text!("{}: it is still accepted", item_key)),
                Round::Merge(_) => self
                    .view
                    .info(status_text!("{}: the merge goes on", item_key)),
                Round::Start(queued) if !queued.is_starting() => self
                    .view
                    .info(status_text!("{}: it stays in the queue", item_key)),
                Round::Start(_) | Round::Dispatch { .. } => self
                    .view
                    .info(status_text!("{}: the start goes on", item_key)),
            }
            return;
        }
        if confirms {
            match code {
                KeyCode::Char('y') | KeyCode::Char('Y') => self.cancel_shown_round(),
                KeyCode::Char('n') | KeyCode::Char('N') => {
                    if let Some(dialog) = &mut self.view.round_dialog {
                        dialog.confirms = false;
                    }
                }
                _ => {}
            }
            return;
        }
        match code {
            KeyCode::Char('c') if is_open => {
                if let Some(dialog) = &mut self.view.round_dialog {
                    dialog.confirms = true;
                }
            }
            KeyCode::Char('f') if has_agent => self.focus_shown_round(),
            _ => {}
        }
    }

    fn cancel_shown_round(&mut self) {
        let Some(RoundDialog {
            item_key: key,
            round,
            ..
        }) = self.view.round_dialog.take()
        else {
            return;
        };
        // Whatever came of it, the card may look different now.
        self.reload_requested = true;
        self.pending_select = Some(key.clone());
        let done = match cancel_round(&mut self.store, &self.board, &self.config, &key, round) {
            Ok(done) => done,
            Err(error) => {
                let why = self.explain(&error);
                self.view.error(status_text!("cancel: {}", why));
                return;
            }
        };
        let state = ui::translate_in(&self.view, &done.round.standing());
        let mut status = match (&done.round, done.cancelled) {
            (Round::Review(_), true) => {
                status_text!("{}: review cancelled; it stays in Review", key)
            }
            // Its turn had not come.
            (Round::Merge(merge), true) if merge.agent.is_empty() => {
                status_text!("{}: taken out of the queue; it stays in Review", key)
            }
            (Round::Merge(_), true) => {
                status_text!("{}: merge cancelled; it stays in Review", key)
            }
            (Round::Start(_), true) => {
                status_text!("{}: taken out of the queue; it stays Ready", key)
            }
            (Round::Dispatch { dispatch, .. }, true) => status_text!(
                "{}: start cancelled; it stays Ready and assigned to {}",
                key,
                self.config.display_name(&dispatch.machine)
            ),
            (Round::Review(_), false) => status_text!(
                "{}: nothing was cancelled, the review was over already ({})",
                key,
                state
            ),
            (Round::Merge(_), false) => status_text!(
                "{}: nothing was cancelled, the merge was over already ({})",
                key,
                state
            ),
            (Round::Start(_), false) => status_text!(
                "{}: nothing was cancelled, it had left the queue already ({})",
                key,
                state
            ),
            (Round::Dispatch { .. }, false) => {
                status_text!("{}: nothing was cancelled ({})", key, state)
            }
        };
        for warning in done.warnings {
            status.push(StatusText::in_board(&self.view, &warning));
        }
        self.view.info(status);
    }

    /// Go to the Reviewer or Finalizer. Once the round is over, that would lead to the
    /// Developer Agent, so the dialog says that it is over instead.
    fn focus_shown_round(&mut self) {
        let problem = self.refresh_round_dialog();
        let has_agent = |dialog: &mut RoundDialog| dialog.round.has_agent();
        let Some(dialog) = self.view.round_dialog.take_if(has_agent) else {
            return;
        };
        match problem {
            Some(problem) => self.view.error(problem),
            None => self.focus_item(&dialog.item_key),
        }
    }
}
