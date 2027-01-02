//! Editing an item on the board of another Machine (ADR 0008).
//!
//! The editor is the one of this computer. What the human has written stays here until the Main
//! Machine has saved it, so `e` goes on with it if nothing came of it. If somebody else has changed
//! the same there, the human first sees both, and says which one it is to be.

use std::cell::Cell;
use std::mem;

use crossterm::event::KeyCode;

use super::view::scroll_by;
use super::{App, KeyAction};
use crate::domain::{ChangeAction, EditedField, Item, ItemEdit};
use crate::service::change_elsewhere::{Asking, MeanwhileThere};
use crate::service::edit_elsewhere::{KeptEdit, Wish, edit_copy, forget, kept_edit, not_saved};
use crate::service::unsaved_items;
use crate::tui::ui::{StatusText, status_text};

/// What the human and somebody else have changed in the same fields of an item, one beside the
/// other.
#[derive(Debug, Clone)]
pub struct ConflictDialog {
    pub item_key: String,
    pub kept: KeptEdit,
    pub scroll: Cell<u16>,
}

impl App {
    /// An item as the Main Machine has it, as far as this computer knows: an answer can say more
    /// than the copy. Also the fields of which only the next copy says it.
    pub(super) fn item_there(&self, key: &str) -> Option<(Item, Vec<EditedField>)> {
        let item = self.store.get_item(self.board.id, key).ok().flatten()?;
        let item = self.with_saved(item);
        let Some((seen, there)) = self.asked_changes.meanwhile.get(key) else {
            return Some((item, Vec::new()));
        };
        let newer = changed_since(&item, seen);
        let now = there.now.clone().except(&newer);
        let unknown = there.unknown.iter().copied();
        let unknown = unknown.filter(|field| newer.text_of(*field).is_none());
        Some((now.onto(item), unknown.collect()))
    }

    fn kept_edit(&self, key: &str) -> Option<KeptEdit> {
        let (item, unknown) = self.item_there(key)?;
        kept_edit(&self.texts(), &item, &unknown)
    }

    /// Whether `e` shows what others have changed in the same fields instead of the editor.
    pub(super) fn has_conflict(&self, key: &str) -> bool {
        let kept = self.is_joined().then(|| self.kept_edit(key));
        kept.flatten()
            .is_some_and(|kept| !kept.conflicts.is_empty())
    }

    /// Show both, if there is anything to decide.
    pub(super) fn open_conflict(&mut self, key: &str) -> bool {
        let kept = self.kept_edit(key);
        let Some(kept) = kept.filter(|kept| !kept.conflicts.is_empty()) else {
            return false;
        };
        self.view.conflict = Some(ConflictDialog {
            item_key: key.to_string(),
            kept,
            scroll: Cell::default(),
        });
        true
    }

    /// The board was read anew, and may have brought what was missing.
    pub(super) fn refresh_conflict(&mut self) {
        let Some(key) = self.view.conflict.as_ref().map(|it| it.item_key.clone()) else {
            return;
        };
        let kept = self.kept_edit(&key);
        let kept = kept.filter(|kept| !kept.conflicts.is_empty());
        match (kept, &mut self.view.conflict) {
            (Some(kept), Some(dialog)) => dialog.kept = kept,
            _ => self.view.conflict = None,
        }
    }

    pub(super) fn key_conflict(&mut self, code: KeyCode) {
        let Some(dialog) = &self.view.conflict else {
            return;
        };
        let key = dialog.item_key.clone();
        if code == KeyCode::Esc || self.view.keymap.is_quit(code) {
            self.view.conflict = None;
            self.view.info(self.kept_for_later(&key));
            return;
        }
        match code {
            KeyCode::Char('y' | 'Y') if !dialog.kept.is_complete() => {
                self.view.error(status_text!(
                    "the next copy from {} shows what it has now; decide then",
                    self.main_machine()
                ));
            }
            KeyCode::Char('y' | 'Y') => {
                let wish = dialog.kept.wish.clone();
                self.view.conflict = None;
                self.send_wish(&key, wish);
            }
            KeyCode::Char('e') => {
                self.view.conflict = None;
                self.edit_requested = Some(key);
            }
            KeyCode::Char('x') => {
                forget(&self.texts(), &key, &dialog.kept.wish.text);
                self.view.conflict = None;
                self.asked_changes.meanwhile.remove(&key);
                self.view
                    .info(status_text!("{}: what you wrote is discarded", key));
                self.reload_requested = true;
            }
            KeyCode::Up | KeyCode::Char('k') => scroll_by(&dialog.scroll, -1),
            KeyCode::Down | KeyCode::Char('j') => scroll_by(&dialog.scroll, 1),
            KeyCode::PageUp => scroll_by(&dialog.scroll, -10),
            KeyCode::PageDown => scroll_by(&dialog.scroll, 10),
            _ => {}
        }
    }

    pub(super) fn kept_for_later(&self, key: &str) -> StatusText {
        let edit = self.view.keymap.label(KeyAction::Edit);
        status_text!("{}: what you wrote is kept; {} goes on with it", key, edit)
    }

    /// Have the human edit an item of this Joined Board with this `editor`, which needs the
    /// terminal.
    pub fn edit_elsewhere(&self, key: &str, editor: &str) -> anyhow::Result<Option<Wish>> {
        let item = self.item_there(key);
        let (item, _) = item.ok_or_else(|| anyhow::anyhow!("item not found: {key}"))?;
        edit_copy(&self.texts(), &item, editor)
    }

    /// The human is back from the editor.
    pub fn edited_elsewhere(&mut self, key: &str, edited: anyhow::Result<Option<Wish>>) {
        match edited {
            Ok(Some(wish)) => self.send_wish(key, wish),
            Ok(None) => self
                .view
                .info(status_text!("{} is as it was, so nothing was sent", key)),
            Err(error) => self.edit_failed(&error),
        }
        self.reload_requested = true;
    }

    fn send_wish(&mut self, key: &str, wish: Wish) {
        if let Err(mut why) = self.ask_to_save(key, wish) {
            if let Some(key) = self.view.keymap.key(KeyAction::Edit) {
                why.push(status_text!("{} goes on with what you wrote", key));
            }
            self.view.error(why);
        }
    }

    /// Have the Main Machine save a `wish`, and wait for the answer. The error says why nothing was
    /// sent; then the text stays where it is.
    pub(super) fn ask_to_save(&mut self, key: &str, wish: Wish) -> Result<(), StatusText> {
        self.reload_requested = true;
        // What is under way is told apart by this: a late answer may be about an earlier text.
        let text = wish.text;
        let (edit, seen) = (Box::new(wish.edit), Box::new(wish.seen));
        let asked = self.send(Some(key), ChangeAction::Edit { edit, seen });
        match asked {
            Ok(asking) => {
                self.remember_edit(key, &asking);
                let id = asking.id().to_string();
                self.asked_changes.edits.insert(id, text);
                self.asked_changes.watched = Some(key.to_string());
                self.wait_for_answer(asking, None);
                Ok(())
            }
            Err(why) => {
                not_saved(&self.texts(), key, &text, &why.to_string());
                Err(why)
            }
        }
    }

    /// Show both at once if somebody else has changed the same. Whoever is busy with something else
    /// by now would answer a question that they have not seen, so this is only for who has waited.
    pub(super) fn opens_conflict(&mut self, key: &str) -> bool {
        let watched = self.asked_changes.watched.take();
        let has_waited = watched.as_deref() == Some(key) && !self.has_modal() && !self.is_left;
        has_waited && self.open_conflict(key)
    }

    /// Keep what the human wrote for as long as the Main Machine has not saved it, and what that
    /// has instead.
    pub(super) fn settle_edit(
        &mut self,
        asking: &Asking,
        seen: &ItemEdit,
        conflict: Option<MeanwhileThere>,
        why: &StatusText,
        failed: bool,
    ) {
        let key = asking.key().unwrap_or_default();
        let Some(text) = self.asked_changes.edits.get(asking.id()).cloned() else {
            return;
        };
        let texts = self.texts();
        if failed {
            not_saved(&texts, key, &text, &why.to_string());
        } else {
            forget(&texts, key, &text);
            self.asked_changes.meanwhile.remove(key);
        }
        if let Some(there) = conflict {
            let meanwhile = &mut self.asked_changes.meanwhile;
            meanwhile.insert(key.to_string(), (seen.clone(), there));
        }
        self.reload_requested = true;
    }

    /// Find what the human wrote about the items of this Joined Board and is not saved. What a copy
    /// has by now is, whether there was an answer or not.
    pub(super) fn read_unsaved_elsewhere(&mut self) {
        self.follow_sent_edits();
        let mut meanwhile = mem::take(&mut self.asked_changes.meanwhile);
        meanwhile.retain(|key, (seen, there)| {
            let item = self.view.items.iter().find(|item| item.key == *key);
            let item = item.map(|item| self.with_saved(item.clone()));
            let newer = item.map(|item| changed_since(&item, seen));
            // Once the copy has all of it, it also has what comes after that.
            newer.is_none_or(|newer| {
                let knows = |field: &EditedField| newer.text_of(*field).is_some();
                !there.now.clone().except(&newer).fields().is_empty()
                    || !there.unknown.iter().all(knows)
            })
        });
        self.asked_changes.meanwhile = meanwhile;
        let texts = self.texts();
        let mut unsaved = unsaved_items(&texts.root, &texts.board, &self.view.items);
        for item in &self.view.items {
            // An answer is still to come, and the card says so.
            let is_sent = self.starting.contains_key(&item.key);
            if !unsaved.contains_key(&item.id) || is_sent {
                unsaved.remove(&item.id);
                continue;
            }
            let kept = kept_edit(&texts, &self.with_saved(item.clone()), &[]);
            if let Some(kept) = kept.filter(KeptEdit::is_saved) {
                forget(&texts, &item.key, &kept.wish.text);
                unsaved.remove(&item.id);
            }
        }
        self.view.unsaved = unsaved;
    }
}

/// What is not as in `seen` any more, as far as that says something about it.
fn changed_since(item: &Item, seen: &ItemEdit) -> ItemEdit {
    ItemEdit::of(item).trimmed().only(seen).without(seen)
}
