//! The forms for a new item and for a Rework on the board of another Machine (ADR 0008).
//!
//! They are the same as on the Main Machine and stay open until that has answered, with what was
//! sent: nobody can change it meanwhile, so it goes out again as it is if nothing comes of it. It
//! is also in the draft, from the moment that it is sent.
//!
//! An item that may have been created must not be created twice. So its form stays as it is until
//! somebody knows, also if this board was closed in between.

use crossterm::event::KeyCode;
use serde::{Deserialize, Serialize};

use super::change_elsewhere::{NEW_ITEM, is_unknown, key_of};
use super::drafts::{self, FormDraft};
use super::forms::ReworkForm;
use super::{App, Modal};
use crate::domain::{ChangeAction, Item, ItemEdit, NewItem};
use crate::service::change_elsewhere::{Asking, Done};
use crate::service::{Recipient, rework_recipient_there};
use crate::tui::ui::{SEND_REWORK, StatusText, status_text, tr};

/// The request for the new item in a form, of which nobody knows yet how it has ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskedNewItem {
    /// The id of the message.
    id: String,
    /// The last item that the copy had when it was sent: the new one comes after it.
    after: i64,
    /// Others that were created from here and that the copy did not have by then.
    others: Vec<String>,
}

impl App {
    /// The keys of a form while the Main Machine has not answered. It can only be closed, and that
    /// loses nothing.
    pub(super) fn key_waiting_form(&mut self, modal: Modal, code: KeyCode) {
        let scroll = |form: &ReworkForm, lines| form.scroll_by(lines);
        match (code, &self.view.rework_form) {
            (KeyCode::Esc, _) => {
                match modal {
                    Modal::NewItem => self.view.new_item = None,
                    _ => self.view.rework_form = None,
                }
                self.view.info(status_text!(
                    "closed; what you wrote is kept until {} has answered",
                    self.main_machine()
                ));
            }
            (KeyCode::Up, Some(form)) => scroll(form, -1),
            (KeyCode::Down, Some(form)) => scroll(form, 1),
            (KeyCode::PageUp, Some(form)) => scroll(form, -10),
            (KeyCode::PageDown, Some(form)) => scroll(form, 10),
            _ => {}
        }
    }

    /// Have the Main Machine create what the form says. `in_sprint` is for the active sprint.
    pub(super) fn create_elsewhere(&mut self, new: NewItem, in_sprint: bool) {
        let sprint = self.view.sprint.as_ref().filter(|_| in_sprint);
        let action = ChangeAction::Create {
            sprint: sprint.map(|sprint| sprint.name.clone()),
            new: Box::new(fields_of(new)),
        };
        let asking = match self.send(None, action) {
            Ok(asking) => asking,
            Err(why) => {
                self.form_failed(Modal::NewItem, why, None);
                return;
            }
        };
        let others = self.asked_changes.created.clone();
        let asked = AskedNewItem {
            id: asking.id().to_string(),
            after: self.store.last_item_id(self.board.id).unwrap_or_default(),
            others,
        };
        let known = (asked.after, asked.others.clone());
        if let Some(form) = &mut self.view.new_item {
            form.asked = Some(asked);
        }
        self.save_own_drafts();
        self.wait_for_answer(asking, Some(known));
    }

    /// Go on waiting for the item in the form, which was sent off before this board was opened.
    pub(super) fn follow_new_item(&mut self) {
        let Some(form) = &self.view.new_item else {
            return;
        };
        let Some(asked) = form.asked.clone() else {
            return;
        };
        // Somebody waits for it already.
        if self.starting.contains_key(NEW_ITEM) {
            return;
        }
        let Some(joined) = &self.joined else {
            return;
        };
        let asking = Asking::for_new_item(joined.board(), &asked.id, form.title.trim());
        self.show_as_sent(&asking);
        self.wait_for_answer(asking, Some((asked.after, asked.others)));
    }

    /// The Main Machine has said whether it has created the item, or nobody knows yet.
    pub(super) fn finish_new_item(&mut self, asking: &Asking, result: anyhow::Result<Done>) {
        let is_unknown = is_unknown(&result);
        let archived = super::change_elsewhere::is_archived(&result);
        let created = result.as_ref().ok().map(|done| done.key().to_string());
        let (why, failed) = self.read_answer(result);
        let is_open = self.view.form_of_new_item().is_some();
        if is_unknown {
            if let Some(pending) = self.view.pending.get_mut(key_of(asking))
                && let Some(sent) = &mut pending.sent
            {
                sent.what = why.clone();
            }
            if !is_open {
                self.report(why, failed);
            }
            return;
        }
        self.starting.remove(NEW_ITEM);
        self.view.pending.remove(NEW_ITEM);
        let Some(key) = created else {
            let text = self.about_answer(asking, &why, None, failed, archived);
            self.give_back_new_item(why, text);
            return;
        };
        self.discard_draft(drafts::new_item_key());
        self.asked_changes.created.push(key.clone());
        if is_open {
            self.view.new_item = None;
            // Whoever has closed the form is busy with something else.
            self.view.clear_filter();
            self.select_when_created(&key);
        }
        // A copy with it may be on the screen already.
        self.reload_requested = true;
        self.report(why, failed);
    }

    /// It was not created, so the form can be changed and sent again. `text` also says how to get
    /// back to it.
    fn give_back_new_item(&mut self, why: StatusText, text: StatusText) {
        if let Some(form) = self.view.form_of_new_item() {
            form.asked = None;
            self.save_own_drafts();
            self.form_failed(Modal::NewItem, why, None);
            return;
        }
        if let Some(FormDraft::NewItem(mut form)) = self.saved_draft(drafts::new_item_key()) {
            form.asked = None;
            self.save_draft(drafts::new_item_key(), &FormDraft::NewItem(form));
        }
        self.report(text, true);
    }

    /// Who does the Rework of an item whose agent is with the Main Machine or another one.
    pub(super) fn rework_recipient_elsewhere(&self, item: &Item) -> anyhow::Result<Recipient> {
        let main = self
            .joined
            .as_ref()
            .map(|it| it.board().main_machine.clone());
        let main = main.unwrap_or_default();
        rework_recipient_there(&self.store, &self.board, &self.config, item, main)
    }

    pub(super) fn submit_rework_elsewhere(&mut self, form: &ReworkForm) {
        let reason = form.text.trim().to_string();
        let asked =
            self.ask_for_change(&form.item_key, |seen| ChangeAction::Rework { reason, seen });
        match asked {
            Ok(()) => self.save_draft(
                &drafts::rework_key(&form.item_key),
                &FormDraft::Rework {
                    item_key: form.item_key.clone(),
                    text: form.text.clone(),
                },
            ),
            Err(why) => self.form_failed(Modal::ReworkForm, why, None),
        }
    }

    pub(super) fn reworks_in_form(&self, key: &str) -> bool {
        let form = self.view.rework_form.as_ref();
        form.is_some_and(|form| form.item_key == key)
    }

    /// What the form says about an answer. It takes every key as long as it is open, so those that
    /// the status line names would not restore the item, and `Esc` would discard the reason.
    pub(super) fn said_in_rework_form(&self, why: &StatusText, archived: bool) -> StatusText {
        let mut said = why.clone();
        if archived {
            said.push(status_text!(
                "keep this form open, restore the item on the main machine {}, then send it again \
                 with {}",
                self.main_machine(),
                tr(SEND_REWORK)
            ));
        }
        said
    }

    /// The Main Machine has the reason, or the form keeps it. Returns whether the form is open and
    /// says why.
    pub(super) fn finish_rework_elsewhere(
        &mut self,
        key: &str,
        why: &StatusText,
        failed: bool,
    ) -> bool {
        let is_open = self.reworks_in_form(key);
        if !failed {
            if is_open {
                self.view.rework_form = None;
                // After a late answer, the human may be writing the same reason there again.
                self.view.text_box = None;
            }
            self.discard_draft(&drafts::rework_key(key));
            return false;
        }
        self.look_again(key);
        if is_open {
            self.form_failed(Modal::ReworkForm, why.clone(), None);
        }
        is_open
    }
}

/// What the form has set, as the protocol of the Hub writes it.
fn fields_of(new: NewItem) -> ItemEdit {
    ItemEdit {
        title: Some(new.title),
        kind: Some(new.kind),
        priority: Some(new.priority),
        points: new.points.map(Some),
        difficulty: new.difficulty.map(Some),
        description: new.description.map(Some),
        acceptance: new.acceptance.map(Some),
        labels: (!new.labels.is_empty()).then_some(new.labels),
        ..ItemEdit::default()
    }
}
