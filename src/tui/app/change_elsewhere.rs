//! Changing the board of another Machine (ADR 0008).
//!
//! What a key does here becomes a request to the Main Machine, if the copy says that this computer
//! may send one. Until there is an answer, the card says that it was sent, and the human goes on
//! with other items. The item itself moves with the next copy.
//!
//! What the human writes for that is not lost if nothing comes of it: [`super::forms_elsewhere`]
//! has the forms, and [`super::edit_elsewhere`] what comes from the editor. What was saved of that
//! and is not in the copy yet is in [`super::saved_elsewhere`], and what is selected when the item
//! has moved in [`super::select_elsewhere`].

use std::collections::HashMap;

use super::forms::{NoteAction, NoteForm};
use super::saved_elsewhere::SentEdits;
use super::select_elsewhere::ToSelect;
use super::{App, KeyAction, PendingOperation, SentTo, SpawnKind, WorkerUpdate, drafts};
use crate::domain::{ChangeAction, EditedField, ItemEdit, SeenReport};
use crate::service::change_elsewhere::{
    Asking, Done, MeanwhileThere, NotDone, ask, find_out_if_created, wait_again,
    wait_for_late_answer,
};
use crate::service::joined_boards::MayChange;
use crate::store::Store;
use crate::tui::ui::{StatusText, edited_field_label, status_text};

/// In place of a key, for the item that is being created. No item has it.
pub const NEW_ITEM: &str = "";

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
    /// The texts of the edits that were sent, by the ids of the requests.
    pub(super) edits: HashMap<String, String>,
    /// The edits that the copy does not have yet, by the key of their item.
    pub(super) sent_edits: HashMap<String, SentEdits>,
    /// The item that was edited last, for as long as the human does nothing but wait for it.
    pub(super) watched: Option<String>,
    /// What others have changed on the Main Machine while the human has edited an item here, by
    /// its key, and what the human knew before. The copy does not have it yet, or had not when the
    /// answer came.
    pub(super) meanwhile: HashMap<String, (ItemEdit, MeanwhileThere)>,
    /// The items that were created from here.
    pub(super) created: Vec<String>,
    /// The item that was created or moved last, until a copy has that.
    pub(super) to_select: Option<ToSelect>,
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
        if action == KeyAction::NewItem {
            return false;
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
        let asking = self.send(Some(key), action(seen))?;
        self.select_when_moved(key, &asking);
        self.wait_for_answer(asking, None);
        Ok(())
    }

    /// Send a request about the item `key`, or for a new one. The error says why nothing was sent.
    pub(super) fn send(
        &mut self,
        key: Option<&str>,
        action: ChangeAction,
    ) -> Result<Asking, StatusText> {
        let Some((local, joined)) = self
            .joined
            .as_deref_mut()
            .map(super::Joined::local_and_board)
        else {
            return Err(status_text!("{} is no longer available", key.unwrap_or("")));
        };
        let asking = ask(local, joined, key, action);
        let asking = asking.map_err(|error| self.why_unchanged(&error))?;
        self.show_as_sent(&asking);
        Ok(asking)
    }

    pub(super) fn show_as_sent(&mut self, asking: &Asking) {
        let (machine, what) = (self.main_machine(), self.message(&asking.message()));
        let key = key_of(asking);
        self.starting.insert(key.to_string(), SpawnKind::Change);
        let pending = PendingOperation {
            kind: SpawnKind::Change,
            step: None,
            sent: Some(SentTo { machine, what }),
        };
        self.view.pending.insert(key.to_string(), pending);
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

    /// In a thread, which also gets the message to the Hub if nobody else does. For a new item,
    /// `known` are the ones that it cannot be, see [`find_out_if_created`].
    pub(super) fn wait_for_answer(&self, asking: Asking, known: Option<(i64, Vec<String>)>) {
        // A copy has no part in this. A database in memory is that of a test.
        let Some(database) = self.local().path().map(ToOwned::to_owned) else {
            return;
        };
        let joined = self.joined.as_ref().map(|it| it.board().clone());
        let (tx, config) = (self.start_tx.clone(), self.config.clone());
        std::thread::spawn(move || {
            let mut store = match Store::open(&database) {
                Ok(store) => store,
                Err(error) => {
                    let result = Err(error.into());
                    let _ = tx.send(WorkerUpdate::ChangedElsewhere { asking, result });
                    return;
                }
            };
            let result = wait_again(&mut store, &config, &asking);
            let is_unknown = is_unknown(&result);
            let sent = tx.send(WorkerUpdate::ChangedElsewhere {
                asking: asking.clone(),
                result,
            });
            if !is_unknown || sent.is_err() {
                return;
            }
            let late = match (&known, &joined) {
                (Some((last, others)), Some(joined)) => {
                    find_out_if_created(&mut store, &asking, joined, (*last, others))
                }
                _ => wait_for_late_answer(&store, &asking),
            };
            if let Some(result) = late {
                let _ = tx.send(WorkerUpdate::AnsweredLate { asking, result });
            }
        });
    }

    /// The Main Machine has answered, or it is certain that it does not in time.
    pub(super) fn finish_change(&mut self, asking: &Asking, result: anyhow::Result<Done>) {
        if matches!(asking.action(), ChangeAction::Create { .. }) {
            self.finish_new_item(asking, result);
            return;
        }
        let key = key_of(asking);
        self.starting.remove(key);
        self.view.pending.remove(key);
        let is_unknown = is_unknown(&result);
        if !is_unknown {
            self.settle_selection(asking, &result);
            self.settle_sent_edit(asking, result.is_ok());
        }
        if result.is_ok() {
            self.view.marked.remove(key);
            for action in [NoteAction::Block, NoteAction::Unblock] {
                let note = drafts::note_key(key, action);
                self.discard_draft(&note);
                self.asked_changes.notes.remove(&note);
            }
        }
        let there = conflict_of(&result);
        let archived = is_archived(&result);
        let (why, failed) = self.read_answer(result);
        let text = self.about_answer(asking, &why, there.as_ref(), failed, archived);
        if is_unknown {
            let id = asking.id().to_string();
            self.asked_changes.unknown.insert(id, text.clone());
        }
        if let ChangeAction::Edit { seen, .. } = asking.action() {
            // What was there before is still to be decided about, but it is not why this has failed:
            // the human would not get to see that the item is archived now, for example.
            let is_conflict = there.is_some();
            self.settle_edit(asking, seen, there, &why, failed);
            if is_conflict && self.opens_conflict(key) {
                return;
            }
        }
        if matches!(asking.action(), ChangeAction::Rework { .. }) {
            let said = self.said_in_rework_form(&why, archived);
            if self.finish_rework_elsewhere(key, &said, failed) {
                return;
            }
        }
        match &mut self.view.dependency_picker {
            // The list is still open in which the human has chosen this.
            Some(picker) if picker.item_key == key => picker.message = Some((text, failed)),
            _ => self.report(text, failed),
        }
    }

    /// What the status line says about an answer: `why`, or what it is that `there` has instead.
    /// If what the human wrote is still here, also which key goes on with it.
    pub(super) fn about_answer(
        &self,
        asking: &Asking,
        why: &StatusText,
        there: Option<&MeanwhileThere>,
        failed: bool,
        archived: bool,
    ) -> StatusText {
        let action = match asking.action() {
            ChangeAction::Edit { .. } => KeyAction::Edit,
            ChangeAction::Rework { .. } => KeyAction::Rework,
            ChangeAction::Create { .. } => KeyAction::NewItem,
            _ => return why.clone(),
        };
        let key = self.view.keymap.key(action).filter(|_| failed);
        let (mut text, way_on) = match there {
            Some(there) => (
                status_text!(
                    "{} was not changed: {} has something else by now in {}",
                    key_of(asking),
                    self.main_machine(),
                    names_of_fields(there)
                ),
                key.map(|key| status_text!("{} shows both", key)),
            ),
            None => {
                let restore = self.view.keymap.restore_keys();
                let way_on = match (archived, key) {
                    (true, Some(key)) => Some(status_text!(
                        "restore it first ({}), then {} goes on with what you wrote",
                        restore,
                        key
                    )),
                    (true, None) => Some(status_text!("restore it first ({})", restore)),
                    (false, key) => {
                        key.map(|key| status_text!("{} goes on with what you wrote", key))
                    }
                };
                (why.clone(), way_on)
            }
        };
        if let Some(way_on) = way_on {
            text.push(way_on);
        }
        text
    }

    /// An answer has come after all. It takes the place of the text that says that nobody knows.
    /// If the human does something else by now, the next copy has to do.
    pub(super) fn finish_late_change(&mut self, asking: &Asking, result: anyhow::Result<Done>) {
        if matches!(asking.action(), ChangeAction::Create { .. }) {
            self.finish_new_item(asking, result);
            return;
        }
        self.settle_selection(asking, &result);
        self.settle_sent_edit(asking, result.is_ok());
        let Some(before) = self.asked_changes.unknown.remove(asking.id()) else {
            return;
        };
        let there = conflict_of(&result);
        let archived = is_archived(&result);
        let (why, failed) = self.read_answer(result);
        let text = self.about_answer(asking, &why, there.as_ref(), failed, archived);
        if let ChangeAction::Edit { seen, .. } = asking.action() {
            self.settle_edit(asking, seen, there, &why, failed);
        }
        if let ChangeAction::Rework { .. } = asking.action() {
            let was_open = self.reworks_in_form(key_of(asking));
            let said = self.said_in_rework_form(&why, archived);
            if self.finish_rework_elsewhere(key_of(asking), &said, failed) {
                return;
            }
            if was_open {
                // The form has closed by itself, so this says why.
                self.report(text, failed);
                return;
            }
        }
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
    pub(super) fn read_answer(&mut self, result: anyhow::Result<Done>) -> (StatusText, bool) {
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

    /// What the human has looked at is not what is there. So whatever they decide next is about
    /// what the board shows then.
    pub(super) fn look_again(&mut self, key: &str) {
        let looked_at = &mut self.asked_changes.looked_at;
        if looked_at.as_ref().is_some_and(|(of, _)| of == key) {
            *looked_at = None;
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

/// The key under which the board keeps what is going on with a request.
pub(super) fn key_of(asking: &Asking) -> &str {
    asking.key().unwrap_or(NEW_ITEM)
}

pub(super) fn is_unknown(result: &anyhow::Result<Done>) -> bool {
    let why = result.as_ref().err();
    let why = why.and_then(|error| error.downcast_ref::<NotDone>());
    why.is_some_and(NotDone::is_unknown)
}

/// Whether nothing was changed because the item has been archived on the Main Machine.
pub(super) fn is_archived(result: &anyhow::Result<Done>) -> bool {
    let why = result.as_ref().err();
    let why = why.and_then(|error| error.downcast_ref::<NotDone>());
    why.is_some_and(NotDone::is_archived_now)
}

/// The names of the fields that are not as the human has seen them, in the language of the board.
fn names_of_fields(there: &MeanwhileThere) -> String {
    let fields = EditedField::ALL.into_iter();
    let fields = fields
        .filter(|field| there.now.text_of(*field).is_some() || there.unknown.contains(field))
        .map(edited_field_label);
    fields.collect::<Vec<_>>().join(", ")
}

/// What somebody else has changed in the same fields, if nothing was saved because of that.
fn conflict_of(result: &anyhow::Result<Done>) -> Option<MeanwhileThere> {
    let why = result.as_ref().err()?.downcast_ref::<NotDone>()?;
    why.is_conflict()
}
