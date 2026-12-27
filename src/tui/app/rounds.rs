//! The review or merge that goes on for an item: what the board says about it, and
//! cancelling it or going to whoever does it.

use crossterm::event::KeyCode;

use super::App;
use super::forms::RoundDialog;
use crate::domain::Item;
use crate::service::{Round, cancel_round};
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

    /// The same for its merge.
    pub(super) fn show_merge(&mut self, item: &Item) -> bool {
        match self.store.blocking_finalize(item.id) {
            Ok(finalize) => self.show_round(item, finalize.map(Round::Merge)),
            Err(error) => {
                self.view.error(status_text!("finalize: {}", error));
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
        if let Err(error) = dialog.round.reload(&self.store) {
            return Some(match &dialog.round {
                Round::Review(_) => status_text!("reviews: {}", error),
                Round::Merge(_) => status_text!("finalizes: {}", error),
            });
        }
        dialog.confirms &= dialog.round.is_pending();
        None
    }

    pub(super) fn key_round(&mut self, code: KeyCode) {
        let Some(dialog) = &mut self.view.round_dialog else {
            return;
        };
        let is_pending = dialog.round.is_pending();
        match code {
            KeyCode::Char('y') | KeyCode::Char('Y') if dialog.confirms => self.cancel_shown_round(),
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc if dialog.confirms => {
                dialog.confirms = false;
            }
            _ if dialog.confirms => {}
            KeyCode::Char('c') if is_pending => dialog.confirms = true,
            KeyCode::Char('f') if is_pending => self.focus_shown_round(),
            KeyCode::Esc | KeyCode::Char('q') => {
                let Some(RoundDialog {
                    item_key, round, ..
                }) = self.view.round_dialog.take()
                else {
                    return;
                };
                match round {
                    _ if !is_pending => {}
                    Round::Review(_) => self
                        .view
                        .info(status_text!("{}: the review goes on", item_key)),
                    Round::Merge(_) => self
                        .view
                        .info(status_text!("{}: the merge goes on", item_key)),
                }
            }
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
        let state = ui::tr(done.round.state_label());
        let mut status = match (&done.round, done.cancelled) {
            (Round::Review(_), true) => {
                status_text!("{}: review cancelled; it stays in Review", key)
            }
            (Round::Merge(_), true) => {
                status_text!("{}: merge cancelled; it stays in Review", key)
            }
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
        };
        for warning in done.warnings {
            status.push(StatusText::verbatim(warning));
        }
        self.view.info(status);
    }

    /// Go to the Reviewer or Finalizer. Once the round is over, that would lead to the
    /// Developer Agent, so the dialog says that it is over instead.
    fn focus_shown_round(&mut self) {
        let problem = self.refresh_round_dialog();
        let is_pending = |dialog: &mut RoundDialog| dialog.round.is_pending();
        let Some(dialog) = self.view.round_dialog.take_if(is_pending) else {
            return;
        };
        match problem {
            Some(problem) => self.view.error(problem),
            None => self.focus_item(&dialog.item_key),
        }
    }
}
