//! Editing an item in a form on the board, for a human who cannot use their editor there.
//!
//! What they write is the same text as in the editor, in the same file until it is saved, see
//! [`super::unsaved`], and goes the same way from there. So the editor goes on with what was written
//! in a form, and a form with what was written in the editor.

use anyhow::{anyhow, bail};

use super::assign::{EditedItem, update_item_since};
use super::edit::{
    changed_by_human, changed_fields, read_template, render, render_template, template_of,
};
use super::edit_elsewhere::{Wish, wish};
use super::unsaved::{self, Texts, UnsavedText};
use crate::config::Config;
use crate::domain::{EditedField, Item, ItemEdit};
use crate::store::{Store, StoreError};

/// An item that the human edits in a form.
#[derive(Debug, Clone)]
pub struct FormEdit {
    /// The item as they know it. A field that is another one when they save is not replaced.
    seen: Item,
    /// The text that they began with, which can be older than that.
    before: String,
    /// What they, or an earlier edit, have written. It also has the fields that no form shows.
    written: ItemEdit,
    /// The text in the file, as far as this edit knows.
    kept: Option<String>,
}

/// Two edits are the same if they have the same to save.
impl PartialEq for FormEdit {
    fn eq(&self, other: &Self) -> bool {
        let parts = |it: &Self| (it.seen.key.clone(), it.before.clone(), it.kept.clone());
        parts(self) == parts(other) && self.written == other.written
    }
}

/// Why what is in the file is not for this form.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NoForm {
    #[error("what you wrote about {0} cannot be read here; go on with it in your editor")]
    Unreadable(String),

    /// A form would show something else than what the human has written.
    #[error("what you wrote about {key} has a mistake; go on with it in your editor: {problems}")]
    Mistake { key: String, problems: String },

    #[error(
        "somebody else has written about {0} meanwhile, and that is not saved either; discard this \
         to go on with that"
    )]
    WrittenElsewhere(String),
}

/// Why an edit was not saved. The form still has it.
#[derive(Debug)]
pub struct NotSaved {
    pub why: anyhow::Error,
    /// What somebody else has changed since the human began, where they have changed it as well,
    /// with what it is now. They know of it then, so saving again replaces it.
    pub changed: Vec<(EditedField, String)>,
}

impl From<anyhow::Error> for NotSaved {
    fn from(why: anyhow::Error) -> Self {
        Self {
            why,
            changed: Vec::new(),
        }
    }
}

impl FormEdit {
    /// Begin to edit `item`, or go on with what an earlier edit has left. That is not possible
    /// while an editor has it open, or if it has a mistake that only an editor can show.
    pub fn begin(texts: &Texts, item: &Item) -> anyhow::Result<Self> {
        let Texts { root, board } = texts;
        let key = &item.key;
        let written = template_of(item);
        let before = render(&written);
        let file = UnsavedText::open(root, board, key, key, &before)?;
        if file.is_unreadable() {
            bail!(NoForm::Unreadable(key.clone()));
        }
        let Some(left) = file.kept().map(str::to_string) else {
            file.saved();
            return Ok(Self {
                seen: item.clone(),
                before,
                written,
                kept: None,
            });
        };
        let (written, problems) = read_template(&left);
        // Written anew, it would be right, but not what the human has written.
        if read_template(&render(&written)).1 != problems {
            bail!(NoForm::Mistake {
                key: key.clone(),
                problems: problems.join("; "),
            });
        }
        Ok(Self {
            seen: item.clone(),
            before: file.before().to_string(),
            written,
            kept: Some(left),
        })
    }

    pub fn key(&self) -> &str {
        &self.seen.key
    }

    /// What the form has to show at first.
    pub fn written(&self) -> &ItemEdit {
        &self.written
    }

    /// Whether the file has something that is not saved.
    pub fn is_kept(&self) -> bool {
        self.kept.is_some()
    }

    /// What others have changed since the human began, as far as that is known.
    pub fn changed_since(&self) -> Vec<EditedField> {
        let changed = changed_fields(&self.before, &render_template(&self.seen));
        changed.into_iter().filter_map(EditedField::parse).collect()
    }

    /// Keep what the form has now until it is saved or discarded. `fields` has all that it shows.
    pub fn keep(&mut self, texts: &Texts, fields: ItemEdit) -> anyhow::Result<()> {
        let written = self.with(fields);
        if written == self.written {
            return Ok(());
        }
        let text = render(&written);
        // With a mistake, it is not what it was.
        let is_new = changed_by_human(&text, &self.before, &self.seen)
            .map_or(true, |changed| !changed.fields().is_empty());
        if is_new {
            self.kept = Some(self.open(texts)?.write(&self.before, &text)?);
        } else {
            self.discard(texts);
        }
        self.written = written;
        Ok(())
    }

    /// The human does not want it any more.
    pub fn discard(&mut self, texts: &Texts) {
        if let Some(text) = self.kept.take() {
            unsaved::delete_text(&texts.root, &texts.board, self.key(), &text);
        }
    }

    /// Save what the human has changed, as after the editor: see
    /// [`edit_item_interactive`](super::edit_item_interactive). `None` if that is nothing.
    pub fn save(
        &mut self,
        texts: &Texts,
        store: &mut Store,
        config: &Config,
        fields: ItemEdit,
    ) -> Result<Option<EditedItem>, NotSaved> {
        let Some((file, changed)) = self.changed(texts, fields)? else {
            return Ok(None);
        };
        // As from the board itself, which is no agent.
        let why = match update_item_since(store, config, &self.seen, &changed, None) {
            Ok(edited) => {
                file.saved();
                self.kept = None;
                return Ok(Some(edited));
            }
            Err(why) => why,
        };
        if let Ok(Some(now)) = store.get_item(self.seen.board_id, self.key()) {
            self.seen = now;
        }
        file.keep(&render_template(&self.seen), anyhow!("{why:#}"));
        let now = ItemEdit::of(&self.seen);
        let changed = changed_meanwhile(&why).into_iter();
        let changed = changed.filter_map(|field| Some((field, now.text_of(field)?)));
        let changed = changed.collect();
        Err(NotSaved { why, changed })
    }

    /// What the Main Machine of a Joined Board is to save, as after the editor: see
    /// [`edit_copy`](super::edit_elsewhere::edit_copy). `None` if the human has changed nothing.
    pub fn wish(&mut self, texts: &Texts, fields: ItemEdit) -> anyhow::Result<Option<Wish>> {
        let Some((file, changed)) = self.changed(texts, fields)? else {
            return Ok(None);
        };
        Ok(Some(wish(changed, &self.seen, file.leave()?)))
    }

    /// What the human has changed, and the file, which has it by now. `None` if that is nothing.
    fn changed(
        &mut self,
        texts: &Texts,
        fields: ItemEdit,
    ) -> anyhow::Result<Option<(UnsavedText, ItemEdit)>> {
        let written = self.with(fields);
        let mut file = self.open(texts)?;
        let text = file.write(&self.before, &render(&written))?;
        self.written = written;
        self.kept = Some(text.clone());
        let changed = match changed_by_human(&text, &self.before, &self.seen) {
            Ok(changed) => changed,
            Err(why) => {
                file.keep(&render_template(&self.seen), anyhow!("{why:#}"));
                return Err(why);
            }
        };
        if changed.fields().is_empty() {
            file.saved();
            self.kept = None;
            return Ok(None);
        }
        Ok(Some((file, changed)))
    }

    /// The `fields` of the form. What it does not show stays as it was written.
    fn with(&self, fields: ItemEdit) -> ItemEdit {
        let written = self.written.clone();
        ItemEdit {
            external_ref: written.external_ref,
            due_on: written.due_on,
            estimate_minutes: written.estimate_minutes,
            spent_minutes: written.spent_minutes,
            machine: written.machine,
            ..fields
        }
    }

    /// The file, if nobody else has written there what would be lost.
    fn open(&self, texts: &Texts) -> anyhow::Result<UnsavedText> {
        let key = self.key();
        // Whatever it has counts, also what the board has by now.
        let file = UnsavedText::open(&texts.root, &texts.board, key, key, "")?;
        let is_ours = |text| Some(text) == self.kept.as_deref();
        if file.is_unreadable() || !file.kept().is_none_or(is_ours) {
            bail!(NoForm::WrittenElsewhere(key.to_string()));
        }
        Ok(file)
    }
}

/// The fields because of which the store has refused an edit: others have changed them as well.
fn changed_meanwhile(why: &anyhow::Error) -> Vec<EditedField> {
    match why.downcast_ref() {
        Some(StoreError::ChangedMeanwhile(fields)) => {
            fields.split(", ").filter_map(EditedField::parse).collect()
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::edit_elsewhere::edit_copy;
    use super::*;
    use crate::domain::{Board, Status};
    use crate::service::shared_boards::tests::add_item;
    use crate::store::connect_to_sample_hub;

    struct Desk {
        temp: tempfile::TempDir,
        store: Store,
        texts: Texts,
    }

    impl Desk {
        /// A board with S-1, which has something in the fields that no form shows.
        fn new() -> Self {
            let temp = tempfile::tempdir().expect("tempdir");
            let mut store = Store::open_in_memory().expect("store");
            let board: Board = store
                .get_or_create_board("demo", "Demo", None)
                .expect("board");
            add_item(&mut store, &board, "login");
            let root = temp.path().join("unsaved");
            let texts = Texts { root, board };
            let mut desk = Self { temp, store, texts };
            desk.change(ItemEdit {
                description: Some(Some("# Acceptance\nas it was".to_string())),
                labels: Some(vec!["web".to_string()]),
                due_on: Some(Some("2027-02-01".to_string())),
                spent_minutes: Some(Some(5)),
                ..ItemEdit::default()
            });
            desk
        }

        fn item(&self) -> Item {
            let item = self.store.get_item(self.texts.board.id, "S-1");
            item.expect("read").expect("there")
        }

        /// Somebody else changes it on the board.
        fn change(&mut self, edit: ItemEdit) {
            let board = self.texts.board.id;
            let changed = self.store.update_item(board, "S-1", &edit, None);
            changed.expect("change");
        }

        fn begin(&self) -> FormEdit {
            FormEdit::begin(&self.texts, &self.item()).expect("a form")
        }

        fn refusal(&self) -> String {
            let refused = FormEdit::begin(&self.texts, &self.item());
            format!("{:#}", refused.expect_err("no form"))
        }

        fn save(
            &mut self,
            edit: &mut FormEdit,
            fields: ItemEdit,
        ) -> Result<Option<EditedItem>, NotSaved> {
            edit.save(&self.texts, &mut self.store, &Config::default(), fields)
        }

        /// What an editor leaves that replaces the line that begins with `from`.
        fn in_editor(&self, from: &str, to: &str) -> anyhow::Result<Option<Wish>> {
            let editor = format!(
                "f() {{ sed 's/^{from}.*$/{to}/' \"$1\" > \"$1.x\" && mv \"$1.x\" \"$1\"; }}; f"
            );
            edit_copy(&self.texts, &self.item(), &editor)
        }

        fn files(&self) -> usize {
            let files = std::fs::read_dir(self.temp.path().join("unsaved"));
            files.map_or(0, Iterator::count)
        }
    }

    /// What the form shows, after `change`.
    fn fields(edit: &FormEdit, change: impl FnOnce(&mut ItemEdit)) -> ItemEdit {
        let mut fields = ItemEdit {
            external_ref: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            machine: None,
            ..edit.written().clone()
        };
        change(&mut fields);
        fields
    }

    fn titled(title: &str) -> impl FnOnce(&mut ItemEdit) {
        move |fields| fields.title = Some(title.to_string())
    }

    fn title(title: &str) -> ItemEdit {
        ItemEdit {
            title: Some(title.to_string()),
            ..ItemEdit::default()
        }
    }

    #[test]
    fn only_what_the_human_has_changed_is_saved() {
        let mut desk = Desk::new();
        let mut edit = desk.begin();
        let as_it_was = fields(&edit, |_| ());
        let saved = desk.save(&mut edit, as_it_was).expect("nothing to save");
        assert!(saved.is_none());

        desk.change(ItemEdit {
            priority: Some(1),
            due_on: Some(None),
            ..ItemEdit::default()
        });
        let new = fields(&edit, titled("log in"));
        let saved = desk.save(&mut edit, new).expect("saved").expect("changed");
        let item = saved.item;
        assert_eq!((item.title.as_str(), item.priority), ("log in", 1));
        assert_eq!((item.due_on, item.spent_minutes), (None, Some(5)));
        let description = item.description.as_deref();
        assert_eq!(description, Some("# Acceptance\nas it was"));
        assert_eq!(item.labels, ["web"]);
        assert_eq!(desk.files(), 0);
    }

    #[test]
    fn what_others_have_changed_too_is_replaced_once_the_human_knows_of_it() {
        let mut desk = Desk::new();
        let mut edit = desk.begin();
        desk.change(title("theirs"));
        let mine = fields(&edit, titled("mine"));
        let refused = desk.save(&mut edit, mine.clone()).expect_err("a conflict");
        let theirs = (EditedField::Title, "theirs".to_string());
        assert_eq!(refused.changed, [theirs]);
        assert_eq!(desk.item().title, "theirs");
        assert!(edit.is_kept() && desk.files() == 1, "the text is there");

        // Once more: what they have seen is not what is there by now.
        desk.change(title("theirs again"));
        let refused = desk.save(&mut edit, mine.clone()).expect_err("a conflict");
        assert_eq!(refused.changed[0].1, "theirs again");

        let saved = desk.save(&mut edit, mine).expect("saved").expect("changed");
        assert_eq!(saved.item.title, "mine");
        assert_eq!(desk.files(), 0);
    }

    #[test]
    fn the_editor_and_the_form_go_on_with_what_the_other_has_left() {
        let mut desk = Desk::new();
        let mut edit = desk.begin();
        let new = fields(&edit, titled("from the form"));
        edit.keep(&desk.texts, new).expect("kept");
        let wish = desk.in_editor("due_on:", "due_on: 2027-03-01");
        let wish = wish.expect("edit").expect("changed");
        assert_eq!(wish.edit.fields(), ["title", "due_on"]);

        // The form does not show the date, and keeps it.
        desk.change(ItemEdit {
            priority: Some(1),
            ..ItemEdit::default()
        });
        let mut edit = desk.begin();
        assert_eq!(edit.written().title.as_deref(), Some("from the form"));
        assert_eq!(edit.changed_since(), [EditedField::Priority]);
        let new = fields(&edit, |fields| fields.points = Some(Some(8)));
        let saved = desk.save(&mut edit, new).expect("saved").expect("changed");
        let item = saved.item;
        assert_eq!(item.title, "from the form");
        assert_eq!(item.due_on.as_deref(), Some("2027-03-01"));
        assert_eq!((item.points, item.priority), (Some(8), 1));
    }

    #[test]
    fn a_form_shows_its_own_mistakes_and_leaves_the_others_to_the_editor() {
        let desk = Desk::new();
        let mut edit = desk.begin();
        let wrong = fields(&edit, |fields| {
            fields.title = Some(String::new());
            fields.points = Some(Some(999));
        });
        edit.keep(&desk.texts, wrong).expect("kept");
        let again = desk.begin();
        let written = again.written();
        assert_eq!(written.title.as_deref(), Some(""));
        assert_eq!(written.points, Some(Some(999)));

        for (from, to) in [("points:", "points: many"), ("kind:", "a line without one")] {
            assert!(desk.in_editor(from, to).is_err());
            let refusal = desk.refusal();
            let begins = "what you wrote about S-1 has a mistake; go on with it in your editor: ";
            assert!(refusal.starts_with(begins), "{refusal}");
        }
        assert_eq!(desk.files(), 1);
    }

    #[test]
    fn a_text_that_goes_back_to_what_it_was_is_gone() {
        let mut desk = Desk::new();
        let mut edit = desk.begin();
        let as_it_was = fields(&edit, |_| ());
        edit.keep(&desk.texts, as_it_was.clone()).expect("nothing");
        assert_eq!(desk.files(), 0);
        let new = fields(&edit, titled("new"));
        edit.keep(&desk.texts, new.clone()).expect("kept");
        assert!(edit.is_kept() && desk.files() == 1);
        edit.keep(&desk.texts, as_it_was).expect("kept");
        assert!(!edit.is_kept() && desk.files() == 0);

        edit.keep(&desk.texts, new).expect("kept");
        edit.discard(&desk.texts);
        assert_eq!(desk.files(), 0);
        desk.change(title("theirs"));
        assert_eq!(desk.begin().written().title.as_deref(), Some("theirs"));
    }

    #[test]
    fn what_somebody_else_has_written_meanwhile_is_not_replaced() {
        let mut desk = Desk::new();
        let mut edit = desk.begin();
        desk.in_editor("title:", "title: from the editor")
            .expect("edit");
        let new = fields(&edit, titled("from the form"));
        assert!(edit.keep(&desk.texts, new.clone()).is_err());
        let refused = desk.save(&mut edit, new).expect_err("not theirs");
        let why = refused.why.to_string();
        assert!(why.starts_with("somebody else has written about S-1 meanwhile"));
        edit.discard(&desk.texts);
        assert_eq!(desk.item().title, "login");
        let left = desk.begin();
        assert_eq!(left.written().title.as_deref(), Some("from the editor"));

        // While it is open there, and if it is no text.
        let Texts { root, board } = &desk.texts;
        let open = UnsavedText::open(root, board, "S-1", "S-1", "").expect("open");
        let refusal = desk.refusal();
        assert!(refusal.contains("open in another editor"), "{refusal}");
        let path = open.path().to_path_buf();
        drop(open);
        std::fs::write(&path, [0xff, 0xfe]).expect("write");
        assert!(desk.refusal().contains("cannot be read here"));
        assert_eq!(std::fs::read(&path).expect("read"), [0xff, 0xfe]);
    }

    /// The text of the form also has a line for the Machine, if the item has one.
    #[test]
    fn an_edit_in_a_form_does_not_assign_an_item() {
        let mut desk = Desk::new();
        connect_to_sample_hub(&mut desk.store);
        let board = desk.texts.board.id;
        desk.store.share_board(board, "b_1").expect("share");
        let mut edit = desk.begin();
        let new = fields(&edit, titled("new"));
        edit.keep(&desk.texts, new).expect("kept");
        for status in [Status::Ready, Status::InProgress] {
            desk.store.move_item(board, "S-1", status).expect("move");
        }
        assert_eq!(desk.item().machine.as_deref(), Some("mini"));

        let mut edit = desk.begin();
        let new = fields(&edit, |fields| fields.priority = Some(1));
        let saved = desk.save(&mut edit, new).expect("saved").expect("changed");
        assert_eq!(saved.item.machine.as_deref(), Some("mini"));
        assert!(desk.store.is_started_here(&saved.item).expect("read"));
    }
}
