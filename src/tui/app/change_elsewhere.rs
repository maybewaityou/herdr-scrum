//! Changing the board of another Machine (ADR 0008).
//!
//! What a key does here becomes a request to the Main Machine, if the copy says that this computer
//! may send one. Until there is an answer, the card says that it was sent, and the human goes on
//! with other items. The item itself moves with the next copy.

use std::collections::HashMap;

use super::forms::{NoteAction, NoteForm};
use super::{App, KeyAction, PendingOperation, SentTo, SpawnKind, WorkerUpdate, drafts};
use crate::domain::{ChangeAction, SeenReport};
use crate::service::change_elsewhere::{Asking, Done, NotDone, ask, wait, wait_for_late_answer};
use crate::service::joined_boards::MayChange;
use crate::store::Store;
use crate::tui::ui::{StatusText, status_text};

/// What the board remembers about the requests from here.
#[derive(Default)]
pub(super) struct AskedChanges {
    /// How an item was when the human began to decide about it. By the time that they have, there
    /// may be another copy, which they have not looked at.
    looked_at: Option<(String, SeenReport)>,
    /// The reasons of Blocked that were sent off. One comes back into its form if nothing came of
    /// it, so that nobody has to write it twice.
    notes: HashMap<String, String>,
    /// What was said about a request of which nobody knows how it has ended, by the id of that.
    unknown: HashMap<String, StatusText>,
}

impl App {
    /// Refuse a key that changes the board of another Machine, unless that one can be asked to do
    /// the same. Otherwise this remembers how the item is that the key is about.
    pub(super) fn guard_changes_elsewhere(&mut self, action: KeyAction) -> bool {
        if action.only_shows() || !self.is_joined() {
            return false;
        }
        if !self.view.offers(action) {
            return self.guard_on_main_machine();
        }
        let is_for_marked = matches!(
            action,
            KeyAction::Move | KeyAction::Plan | KeyAction::Archive
        );
        let mut marked = self.view.marked.iter().filter(|_| is_for_marked);
        let key = match (marked.next(), marked.next()) {
            (Some(_), Some(_)) => {
                let text = status_text!(
                    "only one item at a time can be changed from here; change several on the main \
                     machine {}",
                    self.main_machine()
                );
                self.view.error(text);
                return true;
            }
            (marked, _) => marked.or_else(|| self.view.selected_item().map(|item| &item.key)),
        };
        let Some(key) = key.cloned() else {
            return false;
        };
        if let Some(why) = self.waits_for_answer(&key) {
            self.view.error(why);
            return true;
        }
        self.asked_changes.looked_at = self.seen_now(&key).map(|seen| (key, seen));
        false
    }

    /// Whether the Main Machine of this Joined Board does what it is asked for from here, as far
    /// as this computer knows.
    pub(super) fn may_change_elsewhere(&self) -> bool {
        let joined = self.view.joined.as_ref();
        joined.is_some_and(|joined| joined.may_change == MayChange::Yes)
    }

    /// What the Main Machine of this Joined Board is called here.
    pub(super) fn main_machine(&self) -> String {
        let joined = self.view.joined.as_ref();
        let name = joined.map_or("", |joined| joined.main_machine.as_str());
        self.view.display_name(name).to_string()
    }

    /// Why the item `key` cannot be changed again just now, if that is so.
    fn waits_for_answer(&self, key: &str) -> Option<StatusText> {
        let text = status_text!(
            "{} was not changed again: {} has not answered yet",
            key,
            self.main_machine()
        );
        self.starting.contains_key(key).then_some(text)
    }

    fn seen_now(&self, key: &str) -> Option<SeenReport> {
        let item = self.store.get_item(self.board.id, key).ok().flatten()?;
        self.store.seen_report(&item).ok()
    }

    /// Have the Main Machine change the item `key` of this Joined Board. `action` gets what the
    /// human has seen of it. The error says why nothing was sent.
    pub(super) fn ask_for_change(
        &mut self,
        key: &str,
        action: impl FnOnce(SeenReport) -> ChangeAction,
    ) -> Result<(), StatusText> {
        let looked_at = self
            .asked_changes
            .looked_at
            .as_ref()
            .filter(|(of, _)| of == key);
        let seen = looked_at.map(|(_, seen)| seen.clone());
        let Some(seen) = seen.or_else(|| self.seen_now(key)) else {
            return Err(status_text!("{} is no longer available", key));
        };
        if let Some(why) = self.waits_for_answer(key) {
            return Err(why);
        }
        let Some((local, joined)) = self
            .joined
            .as_deref_mut()
            .map(super::Joined::local_and_board)
        else {
            return Err(status_text!("{} is no longer available", key));
        };
        let asking = match ask(local, joined, Some(key), action(seen)) {
            Ok(asking) => asking,
            Err(error) => return Err(self.why_unchanged(&error)),
        };

        let (machine, what) = (self.main_machine(), self.message(&asking.message()));
        self.starting.insert(key.to_string(), SpawnKind::Change);
        let pending = PendingOperation {
            kind: SpawnKind::Change,
            step: None,
            sent: Some(SentTo { machine, what }),
        };
        self.view.pending.insert(key.to_string(), pending);
        self.wait_for_answer(key, asking);
        Ok(())
    }

    /// The same for a key that acts at once, or after a question. What goes wrong is for the
    /// status line.
    pub(super) fn change_elsewhere(
        &mut self,
        key: &str,
        action: impl FnOnce(SeenReport) -> ChangeAction,
    ) {
        if let Err(why) = self.ask_for_change(key, action) {
            self.view.error(why);
        }
    }

    /// In a thread, which also gets the message to the Hub if nobody else does.
    fn wait_for_answer(&self, key: &str, asking: Asking) {
        // A copy has no part in this. A database in memory is that of a test.
        let Some(database) = self.local().path().map(ToOwned::to_owned) else {
            return;
        };
        let (tx, config, key) = (self.start_tx.clone(), self.config.clone(), key.to_string());
        std::thread::spawn(move || {
            let mut store = match Store::open(&database) {
                Ok(store) => store,
                Err(error) => {
                    let result = Err(error.into());
                    let _ = tx.send(WorkerUpdate::ChangedElsewhere {
                        key,
                        asking,
                        result,
                    });
                    return;
                }
            };
            let result = wait(&mut store, &config, &asking);
            let is_unknown = result.as_ref().is_err_and(|error| {
                let why = error.downcast_ref::<NotDone>();
                why.is_some_and(NotDone::is_unknown)
            });
            let sent = tx.send(WorkerUpdate::ChangedElsewhere {
                key,
                asking: asking.clone(),
                result,
            });
            if is_unknown
                && sent.is_ok()
                && let Some(result) = wait_for_late_answer(&store, &asking)
            {
                let _ = tx.send(WorkerUpdate::AnsweredLate { asking, result });
            }
        });
    }

    /// The Main Machine has answered, or it is certain that it does not in time.
    pub(super) fn finish_change(
        &mut self,
        key: &str,
        asking: &Asking,
        result: anyhow::Result<Done>,
    ) {
        self.starting.remove(key);
        self.view.pending.remove(key);
        let is_unknown = result.as_ref().is_err_and(|error| {
            let why = error.downcast_ref::<NotDone>();
            why.is_some_and(NotDone::is_unknown)
        });
        if result.is_ok() {
            self.view.marked.remove(key);
            for action in [NoteAction::Block, NoteAction::Unblock] {
                self.asked_changes
                    .notes
                    .remove(&drafts::note_key(key, action));
            }
        }
        let (text, failed) = self.read_answer(result);
        if is_unknown {
            let id = asking.id().to_string();
            self.asked_changes.unknown.insert(id, text.clone());
        }
        match &mut self.view.dependency_picker {
            // The list is still open in which the human has chosen this.
            Some(picker) if picker.item_key == key => picker.message = Some((text, failed)),
            _ => self.report(text, failed),
        }
    }

    /// An answer has come after all. It takes the place of the text that says that nobody knows.
    /// If the human does something else by now, the next copy has to do.
    pub(super) fn finish_late_change(&mut self, asking: &Asking, result: anyhow::Result<Done>) {
        let Some(before) = self.asked_changes.unknown.remove(asking.id()) else {
            return;
        };
        let (text, failed) = self.read_answer(result);
        if let Some(waiting) = self
            .waiting_reports
            .iter_mut()
            .find(|(waiting, _)| *waiting == before)
        {
            *waiting = (text, failed);
        } else if self.view.status == before {
            self.view.set_status(text, failed);
        }
    }

    /// What to say about a result, and whether it is a failure. If the Main Machine takes no
    /// changes from here, the board is read-only from now on.
    fn read_answer(&mut self, result: anyhow::Result<Done>) -> (StatusText, bool) {
        match result {
            Ok(done) => {
                let mut text = StatusText::default();
                for message in done.messages() {
                    text.push(self.message(&message));
                }
                (text, false)
            }
            Err(error) => {
                let why = error.downcast_ref::<NotDone>();
                if let Some(now) = why.and_then(NotDone::may_change_now) {
                    self.turn_down_changes(now);
                }
                (self.why_unchanged(&error), true)
            }
        }
    }

    fn why_unchanged(&self, error: &anyhow::Error) -> StatusText {
        match error.downcast_ref::<NotDone>() {
            Some(why) => self.message(&why.message()),
            None => status_text!("change: {}", format_args!("{error:#}")),
        }
    }

    /// Send the reason or note of a form. That stays open with its text if nothing was sent.
    pub(super) fn submit_note_elsewhere(&mut self, form: &NoteForm, note: Option<String>) {
        let action = form.action;
        let asked = self.ask_for_change(&form.item_key, |seen| {
            let (reason, seen) = (note, seen.status);
            match action {
                NoteAction::Block => ChangeAction::Block { reason, seen },
                NoteAction::Unblock => ChangeAction::Unblock { reason, seen },
            }
        });
        match asked {
            Ok(()) => {
                let key = drafts::note_key(&form.item_key, action);
                self.asked_changes.notes.insert(key, form.text.clone());
                self.view.note_form = None;
            }
            Err(why) => self.form_failed(super::Modal::NoteForm, why, None),
        }
    }

    /// The human does not want that text any more.
    pub(super) fn forget_unsent_note(&mut self, note_key: &str) {
        self.asked_changes.notes.remove(note_key);
    }

    /// The text of a note that was sent off before, and of which nothing has come.
    pub(super) fn unsent_note(&self, key: &str, action: NoteAction) -> Option<String> {
        self.asked_changes
            .notes
            .get(&drafts::note_key(key, action))
            .cloned()
    }
}
