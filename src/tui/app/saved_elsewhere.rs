//! What the Main Machine has saved of the edits from here, until a copy has it.
//!
//! The answer to an edit can come before the copy with that edit. Whoever edits the same item again
//! then begins with what was saved, not with what the copy still has: otherwise their own edit
//! would look like one that somebody else has made meanwhile.
//!
//! The history in the copy says how many of the edits it can have: each one has an entry, or somebody
//! else has one who had saved the same before. Once a copy can have an edit, only the copy counts.
//! If that is too early, the human sees their own edit as one of somebody else. Too late would be
//! worse: they would go on with something that the Main Machine does not have any more.

use super::App;
use crate::domain::{ChangeAction, EditedField, EventKind, Item, ItemEdit, ItemEvent};
use crate::service::change_elsewhere::Asking;

/// The edits of an item that were sent from here and that the copy on the screen does not have.
#[derive(Clone)]
pub(super) struct SentEdits {
    /// The last entry of its history in that copy.
    last: i64,
    /// The oldest first. All but the last one are saved.
    edits: Vec<SentEdit>,
}

#[derive(Clone)]
struct SentEdit {
    /// That of the request.
    id: String,
    /// Only what was something else before it.
    edit: ItemEdit,
    /// Whether the Main Machine has answered that it has it.
    is_saved: bool,
}

impl SentEdits {
    /// This `edit` was sent off while the copy on the screen had the `item`.
    fn add(&mut self, id: &str, edit: &ItemEdit, item: Item) {
        // Nobody knows whether one without an answer was carried out, so it cannot be counted.
        self.edits.retain(|sent| sent.is_saved);
        let before = ItemEdit::of(&self.onto(item)).trimmed();
        self.edits.push(SentEdit {
            id: id.to_string(),
            edit: edit.clone().without(&before),
            is_saved: false,
        });
    }

    /// The `item` of the copy as the Main Machine has it, as far as the answers say so.
    fn onto(&self, item: Item) -> Item {
        let saved = self.edits.iter().filter(|sent| sent.is_saved);
        saved.fold(item, |item, sent| sent.edit.clone().onto(item))
    }

    /// Drop what the copy on the screen can have of them.
    ///
    /// Each edit of a field gives it another value than the one before. So it has an entry of its
    /// own, or there is one of somebody else between the two. With `new` entries, the copy has `new`
    /// of the edits at most, and if it has that many, nothing has changed the field after the last.
    fn follow(&mut self, item: &Item, history: &[ItemEvent]) {
        let now = ItemEdit::of(item).trimmed();
        for field in EditedField::ALL {
            let is_new = |event: &&ItemEvent| event.id > self.last && can_change(event, field);
            let new = history.iter().filter(is_new).count();
            let edits = self.edits.iter_mut().map(|sent| &mut sent.edit);
            let edits = edits.filter(|edit| edit.text_of(field).is_some());
            for (earlier, edit) in edits.take(new).enumerate() {
                if earlier + 1 < new || edit.text_of(field) == now.text_of(field) {
                    edit.leave_out(field);
                }
            }
        }
        self.last = last_entry(history);
        self.edits.retain(|sent| !sent.edit.fields().is_empty());
    }
}

/// Whether the `field` can have got another value with this entry. Many things change the Machine,
/// and an edit that does so has an entry for that besides its own.
fn can_change(event: &ItemEvent, field: EditedField) -> bool {
    event.is(EventKind::Edited) != (field == EditedField::Machine)
}

fn last_entry(history: &[ItemEvent]) -> i64 {
    let ids = history.iter().map(|event| event.id);
    ids.max().unwrap_or_default()
}

impl App {
    /// This edit was sent off for the item `key`.
    pub(super) fn remember_edit(&mut self, key: &str, asking: &Asking) {
        let ChangeAction::Edit { edit, .. } = asking.action() else {
            return;
        };
        let item = self.store.get_item(self.board.id, key).ok().flatten();
        let Some(item) = item else {
            return;
        };
        let Ok(history) = self.store.events_for_item(item.id) else {
            return;
        };
        let all = self.asked_changes.sent_edits.entry(key.to_string());
        let all = all.or_insert_with(|| SentEdits {
            last: last_entry(&history),
            edits: Vec::new(),
        });
        all.add(asking.id(), edit, item);
    }

    /// The Main Machine has answered. The copy may have had the edit before that.
    pub(super) fn settle_sent_edit(&mut self, asking: &Asking, is_saved: bool) {
        let key = asking.key().unwrap_or_default();
        let Some(sent) = self.asked_changes.sent_edits.get_mut(key) else {
            return;
        };
        if is_saved {
            let mut edits = sent.edits.iter_mut();
            if let Some(sent) = edits.find(|sent| sent.id == asking.id()) {
                sent.is_saved = true;
            }
        } else {
            sent.edits.retain(|sent| sent.id != asking.id());
        }
    }

    /// This `item` of the copy with what the Main Machine has saved since.
    pub(super) fn with_saved(&self, item: Item) -> Item {
        match self.asked_changes.sent_edits.get(&item.key) {
            Some(sent) => sent.onto(item),
            None => item,
        }
    }

    /// The board was read anew, maybe from another copy.
    pub(super) fn follow_sent_edits(&mut self) {
        let (store, board) = (&self.store, self.board.id);
        self.asked_changes.sent_edits.retain(|key, sent| {
            // If it cannot be read now, it can be the next time.
            let Ok(item) = store.get_item(board, key) else {
                return true;
            };
            let Some(item) = item else {
                return false;
            };
            if let Ok(history) = store.events_for_item(item.id) {
                sent.follow(&item, &history);
            }
            !sent.edits.is_empty()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::Board;
    use crate::store::Store;
    use crate::tui::app::test_support::sample_new_item;

    /// The item S-1 on the Main Machine, and what was sent about it from `mini`.
    struct There {
        store: Store,
        board: Board,
        sent: SentEdits,
    }

    type Copy = (Item, Vec<ItemEvent>);

    impl There {
        fn new() -> Self {
            let mut store = Store::open_in_memory().expect("store");
            let board = store.get_or_create_board("demo", "Demo", None);
            let board = board.expect("board");
            let item = store.create_item(board.id, &sample_new_item("before"), None);
            item.expect("an item");
            let mut there = Self {
                store,
                board,
                sent: SentEdits {
                    last: 0,
                    edits: Vec::new(),
                },
            };
            there.sent.last = last_entry(&there.copy().1);
            there
        }

        /// The copy that is made now.
        fn copy(&self) -> Copy {
            let item = self.store.get_item(self.board.id, "S-1");
            let item = item.expect("read").expect("the item");
            let history = self.store.events_for_item(item.id).expect("history");
            (item, history)
        }

        fn others_save(&mut self, edit: &ItemEdit) {
            let saved = self.store.update_item(self.board.id, "S-1", edit, None);
            saved.expect("save");
        }

        /// Whoever has `copy` on the screen asks for this title. Nobody has answered yet.
        fn mini_asks_for(&mut self, copy: &Copy, to: &str) {
            self.sent.add(to, &title(to), copy.0.clone());
        }

        /// The same, and it gets saved.
        fn mini_saves(&mut self, copy: &Copy, to: &str) {
            self.mini_asks_for(copy, to);
            self.sent.edits.last_mut().expect("the edit").is_saved = true;
            // The Main Machine writes nothing down if it has nothing to change.
            if self.copy().0.title != to {
                self.others_save(&title(to));
            }
        }

        /// The title with which the human begins to edit, once this copy is on the screen.
        fn title_with(&mut self, (item, history): &Copy) -> String {
            self.sent.follow(item, history);
            self.sent.onto(item.clone()).title
        }
    }

    fn title(title: &str) -> ItemEdit {
        ItemEdit {
            title: Some(title.to_string()),
            ..ItemEdit::default()
        }
    }

    fn points(points: u32) -> ItemEdit {
        ItemEdit {
            points: Some(Some(points)),
            ..ItemEdit::default()
        }
    }

    /// Copies can be on their way for a while, so one from before the edit can come after the answer.
    #[test]
    fn an_edit_is_to_come_until_a_copy_has_it() {
        let mut there = There::new();
        let first = there.copy();
        there.others_save(&points(3));
        let earlier = there.copy();
        there.mini_saves(&first, "one");
        let with_one = there.copy();
        there.mini_saves(&first, "before");
        there.mini_saves(&first, "two");
        let with_two = there.copy();
        for copy in [&first, &earlier, &with_one] {
            assert_eq!(there.title_with(copy), "two");
        }
        assert_eq!(there.title_with(&with_two), "two");
        assert!(there.sent.edits.is_empty());
    }

    /// Also if it has the same again as before the edit.
    #[test]
    fn a_copy_that_has_the_edit_counts_whatever_it_says() {
        for by_others in ["theirs", "before"] {
            let mut there = There::new();
            let first = there.copy();
            there.mini_saves(&first, "one");
            there.others_save(&title(by_others));
            let copy = there.copy();
            assert_eq!(there.title_with(&copy), by_others);
            assert!(there.sent.edits.is_empty());
        }
    }

    #[test]
    fn what_others_had_saved_before_has_no_entry_and_is_not_kept_for_ever() {
        for by_others in [None, Some("theirs")] {
            let mut there = There::new();
            let first = there.copy();
            there.others_save(&title("one"));
            there.mini_saves(&first, "one");
            assert_eq!(there.title_with(&first), "one");
            if let Some(by_others) = by_others {
                there.others_save(&title(by_others));
            }
            let copy = there.copy();
            assert_eq!(there.title_with(&copy), by_others.unwrap_or("one"));
            assert!(there.sent.edits.is_empty());
        }
    }

    /// The answer said what others have before a copy did, and the human has replaced that.
    #[test]
    fn a_copy_with_what_the_human_has_replaced_does_not_have_the_edit() {
        let mut there = There::new();
        let first = there.copy();
        there.others_save(&title("theirs"));
        let with_theirs = there.copy();
        there.mini_saves(&first, "mine");
        assert_eq!(there.title_with(&first), "mine");
        assert_eq!(there.title_with(&with_theirs), "mine");
        there.others_save(&title("theirs again"));
        let copy = there.copy();
        assert_eq!(there.title_with(&copy), "theirs again");
    }

    /// The copy then has the same again as the old one, and no entry says that the edit came between.
    #[test]
    fn a_copy_counts_if_others_have_saved_the_same_and_taken_it_back() {
        let mut there = There::new();
        let first = there.copy();
        there.others_save(&title("one"));
        there.mini_saves(&first, "one");
        there.others_save(&title("before"));
        let copy = there.copy();
        assert_eq!(there.title_with(&copy), "before");
        assert!(there.sent.edits.is_empty());
    }

    /// The human has replaced what others have changed after the first edit.
    #[test]
    fn a_copy_with_only_the_first_edit_does_not_have_the_second() {
        let mut there = There::new();
        let first = there.copy();
        there.mini_saves(&first, "one");
        let with_one = there.copy();
        there.others_save(&title("theirs"));
        let with_theirs = there.copy();
        there.mini_saves(&first, "two");
        let with_two = there.copy();
        for copy in [&first, &with_one, &with_theirs, &with_two] {
            assert_eq!(there.title_with(copy), "two");
        }
        assert!(there.sent.edits.is_empty());
    }

    /// Nobody knows yet whether it is saved.
    #[test]
    fn an_edit_without_an_answer_is_not_shown_as_saved() {
        let mut there = There::new();
        let first = there.copy();
        there.mini_asks_for(&first, "one");
        assert_eq!(there.title_with(&first), "before");
        there.sent.edits[0].is_saved = true;
        assert_eq!(there.title_with(&first), "one");
    }

    /// Otherwise the entry of the next edit would be taken for one of this.
    #[test]
    fn an_edit_that_never_got_an_answer_does_not_count() {
        let mut there = There::new();
        let first = there.copy();
        there.mini_asks_for(&first, "lost");
        there.mini_saves(&first, "one");
        there.others_save(&title("theirs"));
        let copy = there.copy();
        assert_eq!(there.title_with(&copy), "theirs");
    }

    /// An edit of the Machine has two entries, and an item that is taken back has one of another kind.
    #[test]
    fn the_machine_changes_with_entries_of_its_own() {
        let machine = |name: &str| ItemEdit {
            machine: Some(Some(name.to_string())),
            ..ItemEdit::default()
        };
        let mut there = There::new();
        let (mut item, mut history) = there.copy();
        for name in ["studio", "air"] {
            there.sent.add(name, &machine(name), item.clone());
            there.sent.edits.last_mut().expect("the edit").is_saved = true;
        }
        let mut comes = |item: &Item, kinds: &[EventKind]| {
            for kind in kinds {
                add_entry(&mut history, *kind);
            }
            there.sent.follow(item, &history);
            there.sent.onto(item.clone()).machine
        };
        let edited = [EventKind::Edited, EventKind::MachineChanged];
        item.machine = Some("studio".to_string());
        assert_eq!(comes(&item, &edited).as_deref(), Some("air"));
        item.machine = None;
        assert_eq!(
            comes(&item, &[edited[0], edited[1], EventKind::Moved]),
            None
        );
    }

    fn add_entry(history: &mut Vec<ItemEvent>, kind: EventKind) {
        let mut entry = history.last().expect("an entry").clone();
        entry.id += 1;
        entry.kind = kind.to_string();
        history.push(entry);
    }

    /// Whatever others save in between, and whichever copies come at which time.
    #[test]
    fn no_edit_hides_what_a_later_copy_has() {
        let there = There::new();
        try_all(&mut vec![there.copy()], 0, &there.sent, 3);
    }

    /// `main` is what the Main Machine has had so far, the oldest first. The copy of the one at
    /// `shown` is on the screen, and so many `steps` are still to come.
    fn try_all(main: &mut Vec<Copy>, shown: usize, sent: &SentEdits, steps: usize) {
        for shown in shown..main.len() {
            let mut sent = sent.clone();
            let on_screen = main[shown].0.clone();
            sent.follow(&on_screen, &main[shown].1);
            for edit in &sent.edits {
                let saved_at: usize = edit.id.parse().expect("a number");
                assert!(saved_at > shown, "{} is in {shown} of {main:?}", edit.id);
            }
            if steps == 0 {
                continue;
            }
            let both = ItemEdit {
                points: Some(Some(3)),
                ..title("one")
            };
            let edits = [title("before"), title("one"), title("two"), points(3), both];
            for (edit, is_from_here) in edits.iter().flat_map(|it| [(it, false), (it, true)]) {
                let mut sent = sent.clone();
                if is_from_here {
                    sent.add(&main.len().to_string(), edit, on_screen.clone());
                    sent.edits.last_mut().expect("the edit").is_saved = true;
                }
                let (mut item, mut history) = main.last().expect("the newest").clone();
                let changed = edit.clone().without(&ItemEdit::of(&item));
                if !changed.fields().is_empty() {
                    item = changed.onto(item);
                    add_entry(&mut history, EventKind::Edited);
                }
                main.push((item, history));
                try_all(main, shown, &sent, steps - 1);
                main.pop();
            }
        }
    }
}
