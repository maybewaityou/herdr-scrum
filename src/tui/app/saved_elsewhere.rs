//! What the Main Machine has by its answers to the changes from here, until a copy has it.
//!
//! An answer can come before the copy with what it says: the fields of an edit that was saved, or
//! what others have in them. Whoever edits the item again then begins with that, not with what the
//! copy still has: otherwise their own edit would look like one that somebody else has made
//! meanwhile.
//!
//! Each answer names the last entry that the history of the item had by then, and an entry has the
//! same number in every copy. So a copy that has that entry has what the answer says, or something
//! newer, and from then on only the copy counts.

use super::App;
use crate::domain::{EditedField, Item};
use crate::service::change_elsewhere::{Asking, Done, MeanwhileThere};

/// What the answers about an item say and the copy on the screen does not have yet, with the last
/// entry that each of them names. The lowest comes first.
#[derive(Clone, Default)]
pub(super) struct Answers(Vec<(i64, MeanwhileThere)>);

impl Answers {
    /// For the same field, the answer with the highest entry counts, also if another one is later.
    fn add(&mut self, last: i64, there: MeanwhileThere) {
        let place = self.0.partition_point(|(other, _)| *other <= last);
        self.0.insert(place, (last, there));
    }

    /// The copy on the screen has this entry as its last one.
    fn follow(&mut self, last: i64) {
        self.0.retain(|(other, _)| *other > last);
    }

    /// The `item` of the copy as the Main Machine has it, and the fields of which only a later copy
    /// says what they are.
    fn onto(&self, mut item: Item) -> (Item, Vec<EditedField>) {
        let mut unknown = Vec::new();
        for (_, there) in &self.0 {
            unknown.retain(|field| there.now.text_of(*field).is_none());
            unknown.extend(&there.unknown);
            item = there.now.clone().onto(item);
        }
        (item, unknown)
    }
}

impl App {
    /// An item as the Main Machine has it, as far as this computer knows: an answer can say more
    /// than the copy. Also the fields of which only the next copy says it.
    pub(super) fn item_there(&self, key: &str) -> Option<(Item, Vec<EditedField>)> {
        let item = self.store.get_item(self.board.id, key).ok().flatten()?;
        let answers = self.asked_changes.answers.get(key).cloned();
        Some(answers.unwrap_or_default().onto(item))
    }

    /// The last entry of the history of an item in the copy on the screen. If it cannot be read
    /// now, it can be the next time.
    fn last_entry_here(&self, key: &str) -> i64 {
        let last = self.store.last_entry(self.board.id, key);
        last.ok().flatten().unwrap_or_default()
    }

    /// The Main Machine has answered, maybe after the copy with what it says.
    pub(super) fn settle_answer(&mut self, asking: &Asking, result: &anyhow::Result<Done>) {
        let (Some(key), Some((last, there))) = (asking.key(), asking.answered(result)) else {
            return;
        };
        // An older version names none. No field changes without an entry, so the next one that a
        // copy has is where this ends at the latest.
        let last = last.unwrap_or_else(|| self.last_entry_here(key) + 1);
        let answers = self.asked_changes.answers.entry(key.to_string());
        answers.or_default().add(last, there);
        self.follow_answers();
    }

    /// Drop what the copy on the screen has by now.
    pub(super) fn follow_answers(&mut self) {
        let mut answers = std::mem::take(&mut self.asked_changes.answers);
        answers.retain(|key, answers| {
            answers.follow(self.last_entry_here(key));
            !answers.0.is_empty()
        });
        self.asked_changes.answers = answers;
    }

    /// The last entries that answers name and the copy on the screen does not have, also from before
    /// this board was opened. `None` stands for one that names none, or that cannot be read.
    fn entries_to_come(&self, key: &str) -> Vec<Option<i64>> {
        let (Some(joined), Some(view)) = (&self.joined, &self.view.joined) else {
            return Vec::new();
        };
        let made_at = view.made_at.unwrap_or_default();
        let answers = self.local().answers_since(joined.board(), key, made_at);
        let mut entries = answers.unwrap_or_else(|_| vec![None]);
        let here = self.last_entry_here(key);
        entries.retain(|last| last.is_none_or(|last| last > here));
        entries
    }

    /// Whether the copy on the screen can be from before an answer about the item. What it has is
    /// then not what the Main Machine has saved last.
    pub(super) fn can_be_older(&self, key: &str) -> bool {
        !self.entries_to_come(key).is_empty()
    }

    /// Whether it is from before an answer that came when this board was not open here. Nobody knows
    /// any more what that was about.
    pub(super) fn lacks_earlier_change(&self, key: &str) -> bool {
        let answers = self.asked_changes.answers.get(key);
        let heard = answers.and_then(|answers| answers.0.last());
        let heard = heard.map_or(0, |(last, _)| *last);
        let entries = self.entries_to_come(key).into_iter().flatten();
        entries.max().is_some_and(|last| last > heard)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Board, ItemEdit};
    use crate::service::change_elsewhere::samples;
    use crate::store::Store;
    use crate::tui::app::test_support::{sample_new_item, test_app};

    /// The item S-1 on the Main Machine, and what that has answered to `mini`.
    struct There {
        store: Store,
        board: Board,
        answers: Answers,
    }

    /// The item in a copy, and the last entry of its history.
    type Copy = (Item, i64);

    impl There {
        fn new() -> Self {
            let mut store = Store::open_in_memory().expect("store");
            let board = store.get_or_create_board("demo", "Demo", None);
            let board = board.expect("board");
            let item = store.create_item(board.id, &sample_new_item("before"), None);
            item.expect("an item");
            let answers = Answers::default();
            Self {
                store,
                board,
                answers,
            }
        }

        /// The copy that is made now.
        fn copy(&self) -> Copy {
            let item = self.store.get_item(self.board.id, "S-1");
            let last = self.store.last_entry(self.board.id, "S-1");
            let last = last.expect("read").expect("an entry");
            (item.expect("read").expect("the item"), last)
        }

        fn others_save(&mut self, edit: &ItemEdit) {
            let saved = self.store.update_item(self.board.id, "S-1", edit, None);
            saved.expect("save");
        }

        /// The Main Machine answers that it has this now.
        fn mini_hears(&mut self, there: MeanwhileThere) {
            self.answers.add(self.copy().1, there);
        }

        /// Whoever is at `mini` asks for another title, which gets saved.
        fn mini_saves(&mut self, to: &str) {
            // The Main Machine writes nothing down if it has nothing to change.
            if self.copy().0.title != to {
                self.others_save(&title(to));
            }
            self.mini_hears(is_now(title(to)));
        }

        /// The title with which the human begins to edit, once this copy is on the screen.
        fn title_with(&mut self, (item, last): &Copy) -> String {
            self.answers.follow(*last);
            self.answers.onto(item.clone()).0.title
        }

        fn is_over(&self) -> bool {
            self.answers.0.is_empty()
        }
    }

    fn title(title: &str) -> ItemEdit {
        ItemEdit {
            title: Some(title.to_string()),
            ..ItemEdit::default()
        }
    }

    fn machine(name: &str) -> ItemEdit {
        ItemEdit {
            machine: Some(Some(name.to_string())),
            ..ItemEdit::default()
        }
    }

    fn points(points: u32) -> ItemEdit {
        ItemEdit {
            points: Some(Some(points)),
            ..ItemEdit::default()
        }
    }

    fn is_now(now: ItemEdit) -> MeanwhileThere {
        let unknown = Vec::new();
        MeanwhileThere { now, unknown }
    }

    /// Copies can be on their way for a while, so one from before the edit can come after the answer.
    #[test]
    fn an_edit_is_to_come_until_a_copy_has_it() {
        let mut there = There::new();
        let first = there.copy();
        there.others_save(&points(3));
        let earlier = there.copy();
        there.mini_saves("one");
        let with_one = there.copy();
        there.others_save(&title("theirs"));
        let with_theirs = there.copy();
        there.mini_saves("before");
        there.mini_saves("two");
        let with_two = there.copy();
        for copy in [&first, &earlier, &with_one, &with_theirs] {
            assert_eq!(there.title_with(copy), "two");
        }
        assert!(!there.is_over());
        assert_eq!(there.title_with(&with_two), "two");
        assert!(there.is_over());
    }

    /// Also if it has the same again as before the edit. If others had saved the same before, the
    /// edit has no entry of its own, and that changes nothing.
    #[test]
    fn a_copy_that_has_the_edit_counts_whatever_it_says() {
        for (had_same, by_others) in [
            (false, "theirs"),
            (false, "before"),
            (true, "one"),
            (true, "theirs"),
            (true, "before"),
        ] {
            let mut there = There::new();
            let first = there.copy();
            if had_same {
                there.others_save(&title("one"));
            }
            there.mini_saves("one");
            assert_eq!(there.title_with(&first), "one");
            there.others_save(&title(by_others));
            let copy = there.copy();
            assert_eq!(there.title_with(&copy), by_others);
            assert!(there.is_over());
        }
    }

    /// It is to come with a copy, and not only with one in which the field is another than before.
    #[test]
    fn what_was_too_long_for_an_answer_is_unknown_until_a_copy_has_it() {
        let mut there = There::new();
        there.mini_saves("one");
        let with_one = there.copy();
        there.others_save(&title("long"));
        there.mini_hears(MeanwhileThere {
            now: points(3),
            unknown: vec![EditedField::Title],
        });
        assert_eq!(there.title_with(&with_one), "one");
        let (item, unknown) = there.answers.onto(with_one.0.clone());
        assert_eq!((item.points, unknown), (Some(3), vec![EditedField::Title]));

        // An answer that is newer can say it.
        there.others_save(&title("short"));
        let mut later = there.answers.clone();
        later.add(there.copy().1, is_now(title("short")));
        let (item, unknown) = later.onto(with_one.0);
        assert_eq!((item.title.as_str(), unknown), ("short", Vec::new()));

        there.others_save(&title("one"));
        let copy = there.copy();
        assert_eq!(there.title_with(&copy), "one");
        assert!(there.is_over());
    }

    impl App {
        fn hears(&mut self, edit: ItemEdit, last: Option<i64>) {
            let (asking, result) = samples::saved("S-1", edit, last);
            self.settle_answer(&asking, &result);
        }

        fn begins_with(&self) -> String {
            self.item_there("S-1").expect("the item").0.title
        }

        /// The item gets this title in the copy on the screen.
        fn gets_title(&mut self, to: &str) {
            let saved = self
                .store
                .update_item(self.board.id, "S-1", &title(to), None);
            saved.expect("save");
            self.follow_answers();
        }
    }

    fn app_with_item() -> App {
        let mut app = test_app();
        let item = sample_new_item("before");
        let item = app.store.create_item(app.board.id, &item, None);
        item.expect("an item");
        app
    }

    /// The human has sent another edit since, and that has its answer already.
    #[test]
    fn an_answer_that_comes_late_counts_as_far_as_no_newer_one_says_more() {
        let mut app = app_with_item();
        let here = app.last_entry_here("S-1");
        app.hears(title("two"), Some(here + 2));
        let both = ItemEdit {
            points: Some(Some(8)),
            ..title("one")
        };
        app.hears(both, Some(here + 1));
        let (item, _) = app.item_there("S-1").expect("the item");
        assert_eq!((item.title.as_str(), item.points), ("two", Some(8)));
        // The copy with the first one has come before its answer.
        app.gets_title("one");
        app.hears(title("one"), Some(here + 1));
        assert_eq!(app.begins_with(), "two");
        app.gets_title("theirs");
        app.hears(title("two"), Some(here + 2));
        assert_eq!(app.begins_with(), "theirs");
        assert!(app.asked_changes.answers.is_empty());
    }

    /// Nobody knows then whether the next copy has it. It counts all the same: what the human sees
    /// on the board is never hidden for long.
    #[test]
    fn an_answer_without_a_number_is_over_with_the_next_entry() {
        let mut app = app_with_item();
        app.hears(title("one"), None);
        app.follow_answers();
        assert_eq!(app.begins_with(), "one");
        app.hears(title("two"), None);
        assert_eq!(app.begins_with(), "two");
        app.gets_title("theirs");
        assert_eq!(app.begins_with(), "theirs");
        assert!(app.asked_changes.answers.is_empty());
    }

    /// Whatever both save, whichever answers get lost or come late, and whichever copies come at
    /// which time: a field is always as in the newest of all that has come and says something about
    /// it.
    #[test]
    fn no_answer_hides_what_a_later_copy_has() {
        let mut main = vec![There::new().copy()];
        try_all(&mut main, &Desk::default(), 3);
    }

    /// What `mini` has at some time.
    #[derive(Clone, Default)]
    struct Desk {
        /// Which copy is on the screen, of all that the Main Machine has had.
        shown: usize,
        answers: Answers,
        /// What the Main Machine had by each answer that has come, and when.
        come: Vec<(usize, ItemEdit)>,
        /// The same for those that are on their way.
        to_come: Vec<(usize, ItemEdit)>,
    }

    impl Desk {
        fn edited(&self, main: &[Copy]) -> ItemEdit {
            let (item, _) = self.answers.onto(main[self.shown].0.clone());
            ItemEdit::of(&item)
        }

        fn check(&self, main: &[Copy]) {
            let edited = self.edited(main);
            for field in [EditedField::Title, EditedField::Machine] {
                let says = |(_, now): &&(usize, ItemEdit)| now.text_of(field).is_some();
                let answers = self.come.iter().filter(says).map(|(at, _)| *at);
                let newest = answers.fold(self.shown, usize::max);
                assert_eq!(
                    edited.text_of(field),
                    ItemEdit::of(&main[newest].0).text_of(field),
                    "{} and {:?} of {main:?}",
                    self.shown,
                    self.come
                );
            }
        }
    }

    /// Go on from `desk` in all ways in which somebody saves something `steps` times. `main` has all
    /// that the Main Machine has had, the oldest first.
    fn try_all(main: &mut Vec<Copy>, desk: &Desk, steps: usize) {
        desk.check(main);
        for index in 0..desk.to_come.len() {
            let mut desk = desk.clone();
            let (at, now) = desk.to_come.remove(index);
            desk.answers.add(main[at].1, is_now(now.clone()));
            desk.answers.follow(main[desk.shown].1);
            desk.come.push((at, now));
            try_all(main, &desk, steps);
        }
        for shown in desk.shown + 1..main.len() {
            let mut desk = desk.clone();
            desk.shown = shown;
            desk.answers.follow(main[shown].1);
            try_all(main, &desk, steps);
        }
        if steps == 0 {
            return;
        }
        // Something else about the item, such as its place.
        let (item, last) = main.last().expect("the newest").clone();
        main.push((item, last + 1));
        try_all(main, desk, steps - 1);
        main.pop();

        let both = ItemEdit {
            title: Some("one".to_string()),
            ..machine("mini")
        };
        for edit in [title("before"), title("one"), title("two"), both] {
            let (item, last) = main.last().expect("the newest").clone();
            let now = ItemEdit::of(&item);
            let changed = edit.clone().without(&now);
            let entries = [!changed.fields().is_empty(), changed.machine.is_some()];
            let entries = entries.map(i64::from).iter().sum::<i64>();
            let saved = (changed.clone().onto(item), last + entries);

            main.push(saved.clone());
            try_all(main, desk, steps - 1);
            main.pop();

            let mut desk = desk.clone();
            let others = now.without(&desk.edited(main)).only(&changed);
            if others.fields().is_empty() {
                main.push(saved);
                desk.to_come.push((main.len() - 1, edit));
                try_all(main, &desk, steps - 1);
                main.pop();
            } else {
                desk.to_come.push((main.len() - 1, others));
                try_all(main, &desk, steps - 1);
            }
        }
    }
}
