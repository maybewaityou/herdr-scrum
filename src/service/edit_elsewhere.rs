//! Editing an item of a Joined Board as text, in the human's editor on this computer.
//!
//! Its Main Machine saves it, and may say no, or nothing at all. So the text stays here as any other
//! that is not saved, see [`super::unsaved`], until that one has said that it has it.
//!
//! If somebody has changed the same field there meanwhile, nothing is put together from the two:
//! the human sees both, and decides.

use super::edit::{changed_by_human, changed_fields, edit_text, render_template};
use super::unsaved::{self, Left, Texts, UnsavedText};
use crate::domain::{EditedField, Item, ItemEdit};

/// What the human wants the Main Machine to save.
#[derive(Debug, Clone, PartialEq)]
pub struct Wish {
    /// Only what they have changed.
    pub edit: ItemEdit,
    /// What they know these fields to be at the moment.
    pub seen: ItemEdit,
    /// The whole text in which they have written it.
    pub text: String,
}

/// A field that both the human and somebody else have changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub field: EditedField,
    /// What it is on the Main Machine, empty for nothing. `None` if that is not known yet: it was
    /// too long for the answer, and comes with the next copy.
    pub now: Option<String>,
    pub mine: String,
}

/// What the human wrote about an item and is not saved.
#[derive(Debug, Clone, PartialEq)]
pub struct KeptEdit {
    pub wish: Wish,
    pub conflicts: Vec<Conflict>,
}

impl KeptEdit {
    /// Whether the Main Machine has all of it already.
    pub fn is_saved(&self) -> bool {
        let left = self.wish.edit.clone().without(&self.wish.seen);
        left.fields().is_empty()
    }

    /// Whether the human has seen all that they would replace.
    pub fn is_complete(&self) -> bool {
        let mut conflicts = self.conflicts.iter();
        conflicts.all(|conflict| conflict.now.is_some())
    }
}

/// Let the human edit `item` with this `editor`, as it is on the Main Machine as far as that is
/// known here. `None` if they have changed nothing. Otherwise the text is kept, also if it has a
/// mistake: then the error is an [`Unsaved`](super::Unsaved).
pub fn edit_copy(texts: &Texts, item: &Item, editor: &str) -> anyhow::Result<Option<Wish>> {
    let Texts { root, board } = texts;
    let key = &item.key;
    let current = render_template(item);
    let mut text = UnsavedText::open(root, board, key, key, &current)?;
    match edit_text(&mut text, item, editor) {
        Ok(edit) if edit.fields().is_empty() => {
            text.saved();
            Ok(None)
        }
        Ok(edit) => {
            let text = text.leave()?;
            Ok(Some(wish(edit, item, text)))
        }
        Err(problem) => Err(text.keep(&current, problem)),
    }
}

/// The Main Machine is to save this `edit`, which is in `text`. The human knows the item as it is
/// `now`.
pub(super) fn wish(edit: ItemEdit, now: &Item, text: String) -> Wish {
    let edit = edit.trimmed();
    Wish {
        seen: ItemEdit::of(now).trimmed().only(&edit),
        edit,
        text,
    }
}

/// What is left of an earlier edit of the item that is like this `now`. `unknown` are the fields of
/// which only the next copy says what they are. `None` if there is nothing, or if it has a mistake,
/// which the human has to see in the editor.
pub fn kept_edit(texts: &Texts, now: &Item, unknown: &[EditedField]) -> Option<KeptEdit> {
    let Left { before, text } = unsaved::left_of(&texts.root, &texts.board, &now.key)?;
    let edit = changed_by_human(&text, &before, now).ok()?;
    let wish = wish(edit, now, text);
    let changed = changed_fields(&before, &render_template(now));
    let fields = EditedField::ALL.into_iter();
    let conflicts = fields.filter_map(|field| {
        let mine = wish.edit.text_of(field)?;
        let is_unknown = unknown.contains(&field);
        let now = wish.seen.text_of(field).filter(|_| !is_unknown);
        let is_other = now.as_ref() != Some(&mine) && changed.contains(&field.as_str());
        (is_unknown || is_other).then_some(Conflict { field, now, mine })
    });
    Some(KeptEdit {
        conflicts: conflicts.collect(),
        wish,
    })
}

/// The Main Machine has not saved this `text`. What the human has written since then stays as it is.
pub fn not_saved(texts: &Texts, key: &str, text: &str, problem: &str) {
    unsaved::note_problem(&texts.root, &texts.board, key, text, problem);
}

/// The Main Machine has saved this `text`, or the human does not want it any more.
pub fn forget(texts: &Texts, key: &str, text: &str) {
    unsaved::delete_text(&texts.root, &texts.board, key, text);
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::service::shared_boards::tests::add_item;
    use crate::store::Store;
    use EditedField::{Description, Points, Title};

    struct Desk {
        temp: tempfile::TempDir,
        store: Store,
        texts: Texts,
    }

    impl Desk {
        fn new() -> Self {
            let temp = tempfile::tempdir().expect("tempdir");
            let mut store = Store::open_in_memory().expect("store");
            let board = store.get_or_create_board("demo", "Demo", None);
            let board = board.expect("board");
            add_item(&mut store, &board, "login");
            let root = temp.path().join("unsaved");
            Self {
                texts: Texts { root, board },
                temp,
                store,
            }
        }

        fn item(&self) -> Item {
            let item = self.store.get_item(self.texts.board.id, "S-1");
            item.expect("read").expect("there")
        }

        /// Somebody else has changed it on the Main Machine, and the next copy is here.
        fn change(&mut self, edit: &ItemEdit) {
            let changed = self
                .store
                .update_item(self.texts.board.id, "S-1", edit, None);
            changed.expect("change");
        }

        /// The human replaces the line that begins with `from`.
        fn write(&self, from: &str, to: &str) -> anyhow::Result<Option<Wish>> {
            let editor = format!(
                "f() {{ sed 's/^{from}.*$/{to}/' \"$1\" > \"$1.x\" && mv \"$1.x\" \"$1\"; }}; f"
            );
            edit_copy(&self.texts, &self.item(), &editor)
        }

        fn kept(&self, unknown: &[EditedField]) -> Option<KeptEdit> {
            kept_edit(&self.texts, &self.item(), unknown)
        }

        fn has_files(&self) -> bool {
            let dir = |path: &Path| std::fs::read_dir(path).is_ok_and(|mut it| it.next().is_some());
            dir(&self.temp.path().join("unsaved"))
        }
    }

    fn title(title: &str) -> ItemEdit {
        ItemEdit {
            title: Some(title.to_string()),
            ..ItemEdit::default()
        }
    }

    #[test]
    fn a_wish_has_what_the_human_has_changed_and_what_that_was() {
        let desk = Desk::new();
        assert_eq!(desk.write("no such line", "").expect("edit"), None);
        assert!(!desk.has_files());

        let wish = desk.write("title:", "title:  log in ").expect("edit");
        let wish = wish.expect("something");
        assert_eq!(
            (&wish.edit, &wish.seen),
            (&title("log in"), &title("login"))
        );
        // It stays until the Main Machine has it, and only if nobody has gone on with it.
        let kept = desk.kept(&[]).expect("kept");
        assert_eq!((&kept.wish, kept.conflicts.len()), (&wish, 0));
        forget(&desk.texts, "S-1", "another text");
        assert!(desk.kept(&[]).is_some());
        forget(&desk.texts, "S-1", &wish.text);
        assert_eq!(desk.kept(&[]), None);
    }

    /// The editor shows what is wrong with it.
    #[test]
    fn a_text_with_a_mistake_is_kept_and_not_sent() {
        let desk = Desk::new();
        let error = desk
            .write("points:", "points: many")
            .expect_err("a mistake");
        assert!(error.is::<crate::service::Unsaved>(), "{error:#}");
        assert!(desk.has_files());
        assert_eq!(desk.kept(&[]), None);
    }

    /// Only the same field is a matter for the human. What others have changed besides stays.
    #[test]
    fn a_conflict_is_a_field_that_both_have_changed() {
        let mut desk = Desk::new();
        desk.write("title:", "title: mine").expect("edit");
        desk.change(&ItemEdit {
            points: Some(Some(8)),
            ..ItemEdit::default()
        });
        assert_eq!(desk.kept(&[]).expect("kept").conflicts, []);

        desk.change(&title("theirs"));
        let kept = desk.kept(&[]).expect("kept");
        let conflict = |now: Option<&str>| Conflict {
            field: Title,
            now: now.map(str::to_string),
            mine: "mine".to_string(),
        };
        assert_eq!(kept.conflicts, [conflict(Some("theirs"))]);
        assert_eq!(kept.wish.seen, title("theirs"), "the human sees it now");
        assert!(kept.is_complete() && !kept.is_saved());

        // Nobody knows yet what it is now. Only what the human has changed matters.
        let kept = desk.kept(&[Title, Points, Description]).expect("kept");
        assert_eq!(kept.conflicts, [conflict(None)]);
        assert!(!kept.is_complete());

        // Both mean the same.
        desk.change(&title("mine"));
        let kept = desk.kept(&[]).expect("kept");
        assert!(kept.is_saved() && kept.conflicts.is_empty());
    }
}
