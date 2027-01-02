//! What the Main Machine has saved of the edits from here, until a copy has it.
//!
//! The answer to an edit can come before the copy with that edit. Whoever edits the same item again
//! then begins with what was saved, not with what the copy still has: otherwise their own edit
//! would look like one that somebody else has made meanwhile.
//!
//! The history in the copy says which edits it has, as for [`super::select_elsewhere`]. From then on
//! only the copy counts, also if it has something else by now, or the same as before.

use std::mem;

use super::App;
use crate::domain::{ChangeAction, EventKind, Item, ItemEdit, ItemEvent};
use crate::service::change_elsewhere::Asking;

/// The edits of an item that were sent from here and that the copy on the screen does not have.
pub(super) struct SentEdits {
    /// The last entry of its history in that copy.
    last: i64,
    /// The oldest first.
    edits: Vec<SentEdit>,
}

struct SentEdit {
    /// That of the request.
    id: String,
    edit: ItemEdit,
    /// What the copy had in these fields, and what the human has seen. An answer may have said more
    /// than the copy, so the two can differ. A copy from before the edit has one or the other.
    before: [ItemEdit; 2],
    /// Whether the Main Machine has answered that it has it.
    is_saved: bool,
}

impl SentEdits {
    /// The `item` of the copy as the Main Machine has it, as far as the answers say so.
    fn onto(&self, item: Item) -> Item {
        let saved = self.edits.iter().filter(|sent| sent.is_saved);
        saved.fold(item, |item, sent| sent.edit.clone().onto(item))
    }

    /// Drop what the copy on the screen has of them, or something newer. `me` is the name of this
    /// computer, see [`crate::store::Store::code_name`].
    fn follow(&mut self, item: &Item, history: &[ItemEvent], me: &str) {
        let last = last_entry(history);
        // Nothing changes a field without an entry.
        if last == self.last {
            return;
        }
        let is_one = |event: &&ItemEvent| {
            let is_new = event.id > self.last && event.is(EventKind::Edited);
            is_new && event.from_machine.as_deref() == Some(me)
        };
        let arrived = history.iter().filter(is_one).count();
        self.edits.drain(..arrived.min(self.edits.len()));
        self.last = last;

        // An edit has no entry if somebody else had saved the same before. Then the fields say it.
        let mut now = ItemEdit::of(item).trimmed();
        for sent in &mut self.edits {
            let to_come = mem::take(&mut sent.edit).without(&now);
            let [copy, seen] = &sent.before;
            let newer = now.clone().only(&to_come).without(copy).without(seen);
            sent.edit = to_come.except(&newer);
            // Before the copy has this one, it says nothing about a later one of the same field.
            now = now.except(&sent.edit);
        }
        self.edits.retain(|sent| !sent.edit.fields().is_empty());
    }
}

fn last_entry(history: &[ItemEvent]) -> i64 {
    let ids = history.iter().map(|event| event.id);
    ids.max().unwrap_or_default()
}

impl App {
    /// This edit was sent off for the item `key`.
    pub(super) fn remember_edit(&mut self, key: &str, asking: &Asking) {
        let ChangeAction::Edit { edit, seen } = asking.action() else {
            return;
        };
        let item = self.store.get_item(self.board.id, key).ok().flatten();
        let Some(item) = item else {
            return;
        };
        let Ok(history) = self.store.events_for_item(item.id) else {
            return;
        };
        let sent = SentEdit {
            id: asking.id().to_string(),
            edit: edit.as_ref().clone(),
            before: [ItemEdit::of(&item).trimmed(), seen.as_ref().clone()],
            is_saved: false,
        };
        let all = self.asked_changes.sent_edits.entry(key.to_string());
        let all = all.or_insert_with(|| SentEdits {
            last: last_entry(&history),
            edits: Vec::new(),
        });
        all.edits.push(sent);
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
        let me = self.local().code_name().ok().flatten().unwrap_or_default();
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
                sent.follow(&item, &history, &me);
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
        /// The entries in its history of what `mini` has asked for.
        from_mini: Vec<i64>,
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
                from_mini: Vec::new(),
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
            let mut history = self.store.events_for_item(item.id).expect("history");
            for event in &mut history {
                let is_from_mini = self.from_mini.contains(&event.id);
                event.from_machine = is_from_mini.then(|| "mini".to_string());
            }
            (item, history)
        }

        fn others_save(&mut self, edit: &ItemEdit) {
            let saved = self.store.update_item(self.board.id, "S-1", edit, None);
            saved.expect("save");
        }

        /// Whoever has `copy` on the screen and has seen this title asks for another one, which
        /// gets saved.
        fn mini_saves(&mut self, copy: &Copy, seen: &str, to: &str) {
            if self.copy().0.title != to {
                self.others_save(&title(to));
                self.from_mini.push(last_entry(&self.copy().1));
            }
            self.sent.edits.push(SentEdit {
                id: to.to_string(),
                edit: title(to),
                before: [ItemEdit::of(&copy.0), title(seen)],
                is_saved: true,
            });
        }

        /// The title with which the human begins to edit, once this copy is on the screen.
        fn title_with(&mut self, (item, history): &Copy) -> String {
            self.sent.follow(item, history, "mini");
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
        there.mini_saves(&first, "before", "one");
        let with_one = there.copy();
        there.mini_saves(&first, "one", "before");
        there.mini_saves(&first, "before", "two");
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
            there.mini_saves(&first, "before", "one");
            there.others_save(&title(by_others));
            let copy = there.copy();
            assert_eq!(there.title_with(&copy), by_others);
            assert!(there.sent.edits.is_empty());
        }
    }

    /// The Main Machine writes nothing down if it has nothing to change.
    #[test]
    fn what_others_had_saved_before_has_no_entry_and_is_not_kept_for_ever() {
        for by_others in [None, Some("theirs")] {
            let mut there = There::new();
            let first = there.copy();
            there.others_save(&title("one"));
            there.mini_saves(&first, "before", "one");
            assert!(there.from_mini.is_empty());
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
        there.mini_saves(&first, "theirs", "mine");
        assert_eq!(there.title_with(&first), "mine");
        assert_eq!(there.title_with(&with_theirs), "mine");
        there.others_save(&title("theirs again"));
        let copy = there.copy();
        assert_eq!(there.title_with(&copy), "theirs again");
    }

    /// Nobody knows yet whether it is saved.
    #[test]
    fn an_edit_without_an_answer_is_not_shown_as_saved() {
        let mut there = There::new();
        let first = there.copy();
        there.mini_saves(&first, "before", "one");
        there.sent.edits[0].is_saved = false;
        assert_eq!(there.title_with(&first), "before");
        there.sent.edits[0].is_saved = true;
        assert_eq!(there.title_with(&first), "one");
    }
}
