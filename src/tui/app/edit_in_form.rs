//! Editing an item in the form for a new one, for whoever has no keyboard for the editor.
//!
//! It is the same edit as in the editor, see [`FormEdit`]: also on the board of another Machine, and
//! also if it could not be saved.

use super::forms::NewItemForm;
use super::{App, FormField, Modal};
use crate::domain::EditedField;
use crate::service::edit_in_form::{FormEdit, NotSaved};
use crate::tui::ui::{StatusText, edited_field_label, status_text, tr};

/// How much of a text says which one it is.
const SHOWN_CHARS: usize = 40;

impl App {
    /// Open the form for the item `key`, with what an earlier edit has left of it.
    pub(super) fn open_edit_form(&mut self, key: &str) {
        let item = if self.is_joined() {
            self.item_there(key).map(|(item, _)| item)
        } else {
            self.store.get_item(self.board.id, key).ok().flatten()
        };
        let Some(item) = item else {
            self.view
                .error(status_text!("{} is no longer available", key));
            return;
        };
        let edit = match FormEdit::begin(&self.texts(), &item) {
            Ok(edit) => edit,
            Err(error) => {
                let why = self.explain(&error);
                self.view.error(status_text!("edit: {}", why));
                return;
            }
        };
        let (is_kept, changed) = (edit.is_kept(), edit.changed_since());
        self.view.new_item = Some(NewItemForm::editing(edit));
        self.view.clear_form_problem(Modal::NewItem);
        self.view.dropdown = None;
        self.long_text_request = None;
        if is_kept {
            self.view.info(status_text!(
                "this is what you wrote about {} before; it is not saved yet",
                key
            ));
        }
        if !changed.is_empty() {
            let text = status_text!(
                "{} has changed on the board since you started: {}. Saving replaces that if you \
                 have changed the same field, and keeps it otherwise.",
                key,
                names_of(changed)
            );
            self.view.set_form_problem(Modal::NewItem, text, None);
        }
    }

    /// Save what the human has changed. The form stays open if that does not work.
    pub(super) fn save_edit_form(&mut self) {
        self.view.clear_form_problem(Modal::NewItem);
        let Some(form) = &self.view.new_item else {
            return;
        };
        if let Some((text, field)) = form.problem() {
            self.form_failed(Modal::NewItem, text, Some(FormField::NewItem(field)));
            return;
        }
        let (texts, fields) = (self.texts(), form.fields());
        let is_joined = self.is_joined();
        let edits = self.view.new_item.as_mut().and_then(|it| it.edits.as_mut());
        let Some(edits) = edits else {
            return;
        };
        let edit = &mut edits.edit;
        let key = edit.key().to_string();
        // The card says whether anything is not saved.
        self.reload_requested = true;
        if is_joined {
            let sent = match edit.wish(&texts, fields) {
                Ok(Some(wish)) => self.ask_to_save(&key, wish),
                Ok(None) => {
                    let text = status_text!("{} is as it was, so nothing was sent", key);
                    self.view.info(text);
                    Ok(())
                }
                Err(error) => Err(self.why_not_saved(&key, &error.into())),
            };
            match sent {
                // The answer is for the card. If others have changed the same, it shows both.
                Ok(()) => self.view.new_item = None,
                Err(why) => self.form_failed(Modal::NewItem, why, None),
            }
            return;
        }
        match edit.save(&texts, &mut self.store, &self.config, fields) {
            Ok(edited) => {
                self.view.new_item = None;
                match edited {
                    Some(edited) => self.edited(&edited),
                    None => self.view.info(status_text!("{} is as it was", key)),
                }
            }
            Err(not_saved) => {
                let why = self.why_not_saved(&key, &not_saved);
                self.form_failed(Modal::NewItem, why, None);
            }
        }
    }

    fn why_not_saved(&self, key: &str, not_saved: &NotSaved) -> StatusText {
        if not_saved.changed.is_empty() {
            return status_text!("{} was not saved: {}", key, self.explain(&not_saved.why));
        }
        let now = not_saved.changed.iter().map(|(field, now)| {
            let field = edited_field_label(*field);
            format!("{field} = {}", beginning_of(now))
        });
        status_text!(
            "{} was not saved, because others have changed the same since you began. On the board \
             now: {}. Save again to replace that with what you wrote.",
            key,
            now.collect::<Vec<_>>().join(", ")
        )
    }

    /// Close the form with `Esc`. What the human has written in it is discarded, which they have
    /// confirmed. Who has only looked at what an earlier edit left does not lose that.
    pub(super) fn close_edit_form(&mut self) {
        // What the Text Box has kept in between may be something else.
        self.keep_edit_form();
        let texts = self.texts();
        let Some(mut form) = self.view.new_item.take() else {
            return;
        };
        self.view.dropdown = None;
        self.reload_requested = true;
        let is_changed = form.is_changed();
        let Some(edits) = &mut form.edits else {
            return;
        };
        let key = edits.edit.key().to_string();
        let text = if is_changed {
            edits.edit.discard(&texts);
            self.asked_changes.meanwhile.remove(&key);
            status_text!("{}: what you wrote is discarded", key)
        } else if edits.edit.is_kept() {
            self.kept_for_later(&key)
        } else {
            status_text!("edit cancelled")
        };
        self.view.info(text);
    }

    /// Keep what is in the form until it is saved or discarded, as
    /// [`drafts`](super::drafts) does it for others.
    pub(super) fn keep_edit_form(&mut self) {
        let Some(written) = self.view.new_item_as_written() else {
            return;
        };
        let texts = self.texts();
        let form = self.view.new_item.as_mut();
        if let Some(edits) = form.and_then(|form| form.edits.as_mut()) {
            let _ = edits.edit.keep(&texts, written.fields());
        }
    }
}

fn names_of(fields: Vec<EditedField>) -> String {
    let names = fields.into_iter().map(edited_field_label);
    names.collect::<Vec<_>>().join(", ")
}

/// Enough of a text to tell which one it is.
fn beginning_of(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default();
    let shown: String = line.chars().take(SHOWN_CHARS).collect();
    match shown.as_str() {
        "" => tr("(empty)").to_string(),
        _ if shown.len() < text.trim_end().len() => format!("“{shown}…”"),
        _ => format!("“{shown}”"),
    }
}
