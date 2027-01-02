//! What the Main Machine has by its answers to the edits from here, until a copy has it.
//!
//! The answer to an edit can come before the copy with that edit. If nothing was saved because
//! others have changed the same fields, it says what they have. Whoever edits the item again then
//! begins with what the answers say, not with what the copy still has: otherwise their own edit
//! would look like one that somebody else has made meanwhile.
//!
//! The history in the copy says how much of that it can have: no field changes without an entry
//! about it. Once the copy can have an answer, only the copy counts. If that is too early, the human
//! sees their own edit as one of somebody else. Too late would be worse: they would go on with
//! something that the Main Machine does not have any more.

use std::collections::BTreeSet;

use super::App;
use super::change_elsewhere::conflict_of;
use crate::domain::{ChangeAction, EditedField, EventKind, Item, ItemEdit, ItemEvent};
use crate::service::change_elsewhere::{Asking, Done, MeanwhileThere};

/// What has come of the edits of an item from here, as far as the copy on the screen does not have
/// it.
#[derive(Clone)]
pub(super) struct SentEdits {
    /// The item as in that copy.
    copy: ItemEdit,
    /// The last entry of its history there.
    last: i64,
    /// What the Main Machine has had by its answers, the oldest first: an edit that it has saved, or
    /// what others have changed. Each one sets a field to something else than the one before.
    answers: Vec<ItemEdit>,
    /// The fields in which others have something that was too long for the last answer.
    unknown: BTreeSet<EditedField>,
    /// The edit that was sent last, with the id of the request, until there is an answer.
    sent: Option<(String, ItemEdit)>,
}

impl SentEdits {
    fn new(item: &Item, history: &[ItemEvent]) -> Self {
        Self {
            copy: ItemEdit::of(item).trimmed(),
            last: last_entry(history),
            answers: Vec::new(),
            unknown: BTreeSet::new(),
            sent: None,
        }
    }

    /// The `item` of the copy as the Main Machine has it, as far as the answers say so.
    fn onto(&self, item: Item) -> Item {
        let answers = self.answers.iter().cloned();
        answers.fold(item, |item, answer| answer.onto(item))
    }

    /// The request `id` has its answer. That says what the Main Machine has `there`, if anything.
    /// `item` is as in the copy on the screen.
    fn settle(&mut self, id: &str, there: Option<MeanwhileThere>, item: Item) {
        let Some((_, sent)) = self.sent.take_if(|(sent, _)| sent == id) else {
            return;
        };
        let Some(MeanwhileThere { now, unknown }) = there else {
            return;
        };
        // A copy that has come before the answer can have the other fields, or something newer.
        let now = now.only(&sent);
        self.unknown.retain(|field| now.text_of(*field).is_none());
        let unknown = unknown.into_iter();
        self.unknown
            .extend(unknown.filter(|field| sent.text_of(*field).is_some()));
        let before = ItemEdit::of(&self.onto(item)).trimmed();
        self.answers.push(now.without(&before));
    }

    /// Drop what the copy on the screen can have by now.
    ///
    /// Each answer has a field at another value than the one before, so there is an entry between
    /// the two. With `new` entries, the copy has `new` of the answers at most, and if it has that
    /// many, nothing has changed the field after the last of them.
    fn follow(&mut self, item: &Item, history: &[ItemEvent]) {
        let now = ItemEdit::of(item).trimmed();
        for field in EditedField::ALL {
            let is_new = |event: &&ItemEvent| event.id > self.last && can_change(event, field);
            let new = history.iter().filter(is_new).count();
            // One entry alone has changed nothing if the value is still the same. So it is with most
            // starts.
            if new == 1 && now.text_of(field) == self.copy.text_of(field) {
                continue;
            }
            let answers = self.answers.iter_mut();
            let mut known = 0;
            for answer in answers.filter(|answer| answer.text_of(field).is_some()) {
                known += 1;
                if known < new || (known == new && answer.text_of(field) == now.text_of(field)) {
                    answer.leave_out(field);
                }
            }
            // What comes after them can be there as well, and nobody here can tell by its value.
            if known < new {
                self.unknown.remove(&field);
                if let Some((_, sent)) = &mut self.sent {
                    sent.leave_out(field);
                }
            }
        }
        self.copy = now;
        self.last = last_entry(history);
        self.answers.retain(|answer| !answer.fields().is_empty());
        self.sent.take_if(|(_, sent)| sent.fields().is_empty());
    }

    fn is_over(&self) -> bool {
        self.answers.is_empty() && self.unknown.is_empty() && self.sent.is_none()
    }
}

/// Whether the `field` can have got another value with this entry. An edit names what it has
/// changed, and has one more entry if that is the Machine. An item that is taken back leaves its
/// Machine, and one for which the Start Queue has chosen the Main Machine gets that with its start.
fn can_change(event: &ItemEvent, field: EditedField) -> bool {
    use EventKind::{Edited, MachineChanged, Started, TakenBack};
    if field == EditedField::Machine {
        let mut kinds = [MachineChanged, TakenBack, Started].into_iter();
        return kinds.any(|kind| event.is(kind));
    }
    let note = event.note.as_deref().unwrap_or_default();
    event.is(Edited) && note.contains(field.as_str())
}

fn last_entry(history: &[ItemEvent]) -> i64 {
    let ids = history.iter().map(|event| event.id);
    ids.max().unwrap_or_default()
}

impl App {
    /// An item as the Main Machine has it, as far as this computer knows: an answer can say more
    /// than the copy. Also the fields of which only the next copy says it.
    pub(super) fn item_there(&self, key: &str) -> Option<(Item, Vec<EditedField>)> {
        let item = self.store.get_item(self.board.id, key).ok().flatten()?;
        Some(match self.asked_changes.sent_edits.get(key) {
            Some(sent) => (sent.onto(item), sent.unknown.iter().copied().collect()),
            None => (item, Vec::new()),
        })
    }

    /// This edit was sent off for the item `key`. An earlier one that never got an answer is
    /// forgotten: nobody knows whether it was carried out.
    pub(super) fn remember_edit(&mut self, key: &str, asking: &Asking) {
        let ChangeAction::Edit { edit, .. } = asking.action() else {
            return;
        };
        let Ok(Some(item)) = self.store.get_item(self.board.id, key) else {
            return;
        };
        let Ok(history) = self.store.events_for_item(item.id) else {
            return;
        };
        let sent = self.asked_changes.sent_edits.entry(key.to_string());
        let sent = sent.or_insert_with(|| SentEdits::new(&item, &history));
        sent.sent = Some((asking.id().to_string(), edit.as_ref().clone()));
    }

    /// The Main Machine has answered. The copy may have had what it says before that.
    pub(super) fn settle_sent_edit(&mut self, asking: &Asking, result: &anyhow::Result<Done>) {
        let ChangeAction::Edit { edit, .. } = asking.action() else {
            return;
        };
        let key = asking.key().unwrap_or_default();
        let item = self.store.get_item(self.board.id, key).ok().flatten();
        let sent = self.asked_changes.sent_edits.get_mut(key);
        let (Some(item), Some(sent)) = (item, sent) else {
            return;
        };
        let there = match result {
            Ok(_) => Some(MeanwhileThere {
                now: edit.as_ref().clone(),
                unknown: Vec::new(),
            }),
            Err(_) => conflict_of(result),
        };
        sent.settle(asking.id(), there, item);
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
            !sent.is_over()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Board, MachineRule, MachineRules, Status};
    use crate::store::{NewAgentLink, NewQueuedStart, StartAt, Store, dispatched_to_mini};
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
            let item = item.expect("an item");
            let history = store.events_for_item(item.id).expect("history");
            let sent = SentEdits::new(&item, &history);
            Self { store, board, sent }
        }

        /// The copy that is made now.
        fn copy(&self) -> Copy {
            self.copy_of("S-1")
        }

        fn copy_of(&self, key: &str) -> Copy {
            let item = self.store.get_item(self.board.id, key);
            let item = item.expect("read").expect("the item");
            let history = self.store.events_for_item(item.id).expect("history");
            (item, history)
        }

        fn others_save(&mut self, edit: &ItemEdit) {
            let saved = self.store.update_item(self.board.id, "S-1", edit, None);
            saved.expect("save");
        }

        /// Nobody has answered yet.
        fn mini_asks_for(&mut self, to: &str) {
            self.sent.sent = Some((to.to_string(), title(to)));
        }

        /// The answer to the request for the title `to` says this, with `copy` on the screen.
        fn mini_hears(&mut self, copy: &Copy, to: &str, there: MeanwhileThere) {
            self.sent.settle(to, Some(there), copy.0.clone());
        }

        /// Whoever has `copy` on the screen asks for another title, which gets saved.
        fn mini_saves(&mut self, copy: &Copy, to: &str) {
            self.mini_asks_for(to);
            self.mini_hears(copy, to, is_now(title(to)));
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

        /// The Machine with which they begin once `copy` has more entries of these `kinds`, and the
        /// item at this `machine`.
        fn machine_with(
            &mut self,
            (item, history): &mut Copy,
            kinds: &[EventKind],
            machine: Option<&str>,
        ) -> Option<String> {
            for kind in kinds {
                add_entry(history, *kind, "changed: machine");
            }
            item.machine = machine.map(str::to_string);
            self.sent.follow(item, history);
            self.sent.onto(item.clone()).machine
        }

        /// What is done on the Main Machine gives the item `key` this Machine, and a copy says so.
        fn assert_counts(&mut self, key: &str, to: Option<&str>, done: impl FnOnce(&mut Store)) {
            let (before, history) = self.copy_of(key);
            done(&mut self.store);
            let (item, entries) = self.copy_of(key);
            assert_ne!(item.machine, before.machine);
            assert_eq!(item.machine.as_deref(), to);
            let last = last_entry(&history);
            let mut new = entries.iter().filter(|event| event.id > last);
            let counts = new.any(|event| can_change(event, EditedField::Machine));
            assert!(counts, "{entries:?}");
        }

        /// Whoever has `copy` on the screen asks for another Machine, which gets saved.
        fn mini_assigns(&mut self, copy: &Copy, to: &str) {
            self.sent.sent = Some((to.to_string(), machine(to)));
            self.mini_hears(copy, to, is_now(machine(to)));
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
        MeanwhileThere {
            now,
            unknown: Vec::new(),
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
        assert!(there.sent.is_over());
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
            assert!(there.sent.is_over());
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
            assert!(there.sent.is_over());
        }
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
        assert!(there.sent.is_over());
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

    /// The same after an edit that was saved, and the copy with only that one comes last.
    #[test]
    fn a_copy_with_only_the_first_edit_does_not_have_the_second() {
        let mut there = There::new();
        let first = there.copy();
        there.mini_saves(&first, "one");
        let with_one = there.copy();
        there.others_save(&title("theirs"));
        let with_theirs = there.copy();
        there.mini_asks_for("two");
        there.mini_hears(&first, "two", is_now(title("theirs")));
        assert_eq!(there.title_with(&first), "theirs");
        there.mini_saves(&first, "two");
        let with_two = there.copy();
        for copy in [&first, &with_one, &with_theirs, &with_two] {
            assert_eq!(there.title_with(copy), "two");
        }
        assert!(there.sent.is_over());
    }

    #[test]
    fn what_others_change_in_other_fields_says_nothing_about_this_one() {
        let mut there = There::new();
        let first = there.copy();
        there.others_save(&points(3));
        there.others_save(&points(5));
        let earlier = there.copy();
        there.mini_saves(&first, "one");
        assert_eq!(there.title_with(&earlier), "one");
    }

    /// Nobody knows yet whether it is saved.
    #[test]
    fn an_edit_without_an_answer_is_not_shown_as_saved() {
        let mut there = There::new();
        let first = there.copy();
        there.mini_asks_for("one");
        assert_eq!(there.title_with(&first), "before");
        there.mini_hears(&first, "one", is_now(title("one")));
        assert_eq!(there.title_with(&first), "one");
    }

    /// It is to come with a copy, and not only with one in which the field is another than before.
    #[test]
    fn what_was_too_long_for_an_answer_is_unknown_until_a_copy_can_have_it() {
        let mut there = There::new();
        let first = there.copy();
        there.mini_saves(&first, "one");
        let with_one = there.copy();
        there.others_save(&title("long"));
        let too_long = MeanwhileThere {
            now: ItemEdit::default(),
            unknown: vec![EditedField::Title],
        };
        there.mini_asks_for("two");
        there.mini_hears(&first, "two", too_long);
        assert_eq!(there.title_with(&with_one), "one");
        assert!(there.sent.unknown.contains(&EditedField::Title));
        there.others_save(&title("one"));
        let copy = there.copy();
        assert_eq!(there.title_with(&copy), "one");
        assert!(there.sent.is_over());
    }

    /// An edit of the Machine has two entries, and an item that is taken back has one of another kind.
    #[test]
    fn the_machine_changes_with_entries_of_its_own() {
        use EventKind::{Edited, MachineChanged, TakenBack};
        let mut there = There::new();
        let mut copy = there.copy();
        for name in ["studio", "air"] {
            there.mini_assigns(&copy, name);
        }
        let to_edit = there.machine_with(&mut copy, &[Edited, MachineChanged], Some("studio"));
        assert_eq!(to_edit.as_deref(), Some("air"));
        let kinds = [Edited, MachineChanged, TakenBack];
        assert_eq!(there.machine_with(&mut copy, &kinds, None), None);
    }

    /// Such as with a start, or one that was called off. The answer comes after the copy.
    #[test]
    fn a_copy_in_which_the_machine_never_changed_does_not_have_the_edit() {
        use EventKind::{MachineChanged, Moved, Ranked, Started, TakenBack};
        let after = |kinds: &[EventKind]| {
            let mut there = There::new();
            let mut copy = there.copy();
            there.sent.sent = Some(("air".to_string(), machine("air")));
            assert_eq!(there.machine_with(&mut copy, kinds, None), None);
            there.mini_hears(&copy, "air", is_now(machine("air")));
            there.sent.onto(copy.0).machine
        };
        let others: [&[EventKind]; 4] = [
            &[Ranked, Moved, Ranked],
            &[Started],
            &[TakenBack],
            &[MachineChanged],
        ];
        for kinds in others {
            assert_eq!(after(kinds).as_deref(), Some("air"), "{kinds:?}");
        }
        // It can have been at `air` in between.
        assert_eq!(after(&[MachineChanged, MachineChanged]), None);
    }

    /// As the Main Machine writes them down. The start at the end has no other entry: the copy from
    /// before says already that the Start Queue has chosen this Machine.
    #[test]
    fn every_change_of_the_machine_has_an_entry_that_counts() {
        let mut there = There::new();
        let other = dispatched_to_mini(&mut there.store, &there.board).key;
        let board = there.board.id;
        there.assert_counts("S-1", Some("mini"), |store| {
            let saved = store.update_item(board, "S-1", &machine("mini"), None);
            saved.expect("edit");
        });
        there.assert_counts("S-1", None, |store| {
            let assigned = store.assign_items(board, &["S-1".to_string()], None);
            assigned.expect("assign");
            store.move_item(board, "S-1", Status::Ready).expect("move");
        });
        there.assert_counts("S-1", Some("mac"), |store| {
            let moved = store.move_item(board, "S-1", Status::InProgress);
            moved.expect("move");
        });
        let keys = [other.clone()];
        there.assert_counts(&other, None, |store| {
            store.take_back(board, &keys).expect("take back");
        });

        let here = MachineRule {
            name: "mac".to_string(),
            rank: 1,
            limit: None,
            max_difficulty: None,
        };
        let rules = MachineRules {
            machines: vec![here],
            ..MachineRules::default()
        };
        let claude = NewQueuedStart {
            agent: "claude",
            agent_args: None,
            limit: None,
        };
        let agent = NewAgentLink {
            workspace_id: "w1",
            tab_id: None,
            pane_id: "w1:p1",
            agent_name: "dev",
            kind: "claude",
            agent_session: None,
        };
        let queued = there
            .store
            .queue_starts_at(board, &keys, StartAt::Chosen, &rules, claude);
        let turn = queued.expect("queue")[0].1.id;
        there.assert_counts(&other, Some("mac"), |store| {
            let started = store.start_queued_item(board, &other, agent, turn);
            started.expect("start");
        });
    }

    fn add_entry(history: &mut Vec<ItemEvent>, kind: EventKind, note: &str) {
        let mut entry = history.last().expect("an entry").clone();
        entry.id += 1;
        entry.kind = kind.to_string();
        entry.note = Some(note.to_string());
        history.push(entry);
    }

    /// Whatever both save, whichever answers get lost, and whichever copies come at which time. Nor
    /// does an edit from here look like one of somebody else if there was none.
    #[test]
    fn no_answer_hides_what_a_later_copy_has() {
        let there = There::new();
        let mut main = vec![there.copy()];
        let desk = Desk {
            shown: 0,
            sent: there.sent.clone(),
            answers: Vec::new(),
            on_its_way: None,
            in_doubt: Vec::new(),
        };
        try_all(&mut main, &desk, 3);
    }

    /// What `mini` has at some time.
    #[derive(Clone)]
    struct Desk {
        /// Which copy is on the screen, of all that the Main Machine has had.
        shown: usize,
        sent: SentEdits,
        /// What the Main Machine had by each answer that has come, and when.
        answers: Vec<(usize, ItemEdit)>,
        on_its_way: Option<(usize, MeanwhileThere)>,
        /// The fields that others have changed, and those of an answer that got lost.
        in_doubt: Vec<&'static str>,
    }

    impl Desk {
        fn edited(&self, main: &[Copy]) -> ItemEdit {
            ItemEdit::of(&self.sent.onto(main[self.shown].0.clone()))
        }

        /// Something else than in the copy has to be from an answer that is newer than that. What
        /// was only changed from here is as the Main Machine has it, once that has answered.
        fn check(&self, main: &[Copy]) {
            let [copy, newest] = [&main[self.shown], main.last().expect("the newest")]
                .map(|(item, _)| ItemEdit::of(item));
            let edited = self.edited(main);
            for field in [EditedField::Title, EditedField::Machine] {
                let value = edited.text_of(field);
                if self.on_its_way.is_none() && !self.in_doubt.contains(&field.as_str()) {
                    assert_eq!(value, newest.text_of(field), "{} of {main:?}", self.shown);
                }
                if value == copy.text_of(field) {
                    continue;
                }
                let mut answers = self.answers.iter().rev();
                let last = answers.find(|(_, now)| now.text_of(field).is_some());
                let is_newer =
                    last.is_some_and(|(at, now)| *at > self.shown && now.text_of(field) == value);
                assert!(is_newer, "{value:?} with {} of {main:?}", self.shown);
            }
        }
    }

    /// Go on from `desk` in all ways in which somebody saves something `steps` times. `main` has all
    /// that the Main Machine has had, the oldest first.
    fn try_all(main: &mut Vec<Copy>, desk: &Desk, steps: usize) {
        desk.check(main);
        if let Some((at, there)) = &desk.on_its_way {
            let mut heard = desk.clone();
            heard.on_its_way = None;
            let mut lost = heard.clone();
            lost.in_doubt.extend(there.now.fields());
            try_all(main, &lost, steps);
            let shown = main[heard.shown].0.clone();
            heard.sent.settle("", Some(there.clone()), shown);
            heard.answers.push((*at, there.now.clone()));
            try_all(main, &heard, steps);
        }
        for shown in desk.shown + 1..main.len() {
            let mut desk = desk.clone();
            desk.shown = shown;
            desk.sent.follow(&main[shown].0, &main[shown].1);
            try_all(main, &desk, steps);
        }
        if steps == 0 {
            return;
        }
        let (item, mut history) = main.last().expect("the newest").clone();
        add_entry(&mut history, EventKind::Ranked, "");
        main.push((item, history));
        try_all(main, desk, steps - 1);
        main.pop();

        let both = ItemEdit {
            title: Some("one".to_string()),
            ..machine("mini")
        };
        for edit in [title("before"), title("one"), title("two"), both] {
            let (item, history) = main.last().expect("the newest").clone();
            let now = ItemEdit::of(&item);
            let changed = edit.clone().without(&now);
            let mut saved = history;
            if !changed.fields().is_empty() {
                let note = format!("changed: {}", changed.fields().join(", "));
                add_entry(&mut saved, EventKind::Edited, &note);
            }
            if changed.machine.is_some() {
                add_entry(&mut saved, EventKind::MachineChanged, "");
            }
            let saved = (changed.clone().onto(item), saved);

            let mut others = desk.clone();
            others.in_doubt.extend(changed.fields());
            main.push(saved.clone());
            try_all(main, &others, steps - 1);
            main.pop();

            if desk.on_its_way.is_some() {
                continue;
            }
            let mut desk = desk.clone();
            desk.sent.sent = Some((String::new(), edit.clone()));
            let others = now.without(&desk.edited(main)).only(&changed);
            if others.fields().is_empty() {
                main.push(saved);
                desk.on_its_way = Some((main.len() - 1, is_now(edit)));
                try_all(main, &desk, steps - 1);
                main.pop();
            } else {
                desk.on_its_way = Some((main.len() - 1, is_now(others)));
                try_all(main, &desk, steps - 1);
            }
        }
    }
}
