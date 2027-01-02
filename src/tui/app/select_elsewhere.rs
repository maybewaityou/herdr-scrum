//! What is selected once the board of another Machine has what was asked for.
//!
//! On the Main Machine, the item that a key has moved to another column stays selected. Here it only
//! moves with a later copy, and that takes the selection away from it: a column keeps its place. So
//! this board remembers what it has asked for, and selects the item again when a copy has that,
//! unless the human has gone to another one meanwhile.
//!
//! The history in the copy says what has become of a request, before the answer does or after one
//! that only says that it has begun. So the next key is never about another item in between, and
//! what the Main Machine does to the item by itself is not taken for what was asked for.

use super::App;
use crate::domain::{ChangeAction, Status};
use crate::service::change_elsewhere::{Asking, Done};

/// The item that is to be selected.
pub(super) struct ToSelect {
    key: String,
    /// What is selected for as long as the human does not choose something else.
    selected: Option<String>,
    /// What has to be in the copy.
    once: Once,
}

enum Once {
    /// The item, which is new.
    Created,
    /// What was asked for.
    Moved {
        asking: Asking,
        /// The status in which the human has seen the item.
        seen: Status,
        /// The last entry of its history before.
        last: i64,
        /// Whether the Main Machine has answered that it is done. The history does not say that if
        /// somebody else has done the same before.
        is_done: bool,
    },
}

/// The status in which the human has seen the item that is in another column after this. `None` if
/// it stays in its column, where it also stays selected, or if the Main Machine does not go after
/// it either, as after one that it archives.
fn moves_from(action: &ChangeAction) -> Option<Status> {
    // Named one by one, so that a new one has to decide.
    match action {
        ChangeAction::Accept(seen) | ChangeAction::Rework { seen, .. } => Some(seen.status),
        ChangeAction::Move { seen, .. }
        | ChangeAction::Block { seen, .. }
        | ChangeAction::Unblock { seen, .. } => Some(*seen),
        ChangeAction::AddToSprint { .. }
        | ChangeAction::RemoveFromSprint { .. }
        | ChangeAction::Rank { .. }
        | ChangeAction::Archive { .. }
        | ChangeAction::Unarchive { .. }
        | ChangeAction::Edit { .. }
        | ChangeAction::Create { .. }
        | ChangeAction::AddDependency { .. }
        | ChangeAction::RemoveDependency { .. } => None,
    }
}

impl App {
    pub(super) fn selected_key(&self) -> Option<String> {
        self.view.selected_item().map(|item| item.key.clone())
    }

    /// This was sent off for the item `key`.
    pub(super) fn select_when_moved(&mut self, key: &str, asking: &Asking) {
        let Some(seen) = moves_from(asking.action()) else {
            return;
        };
        let item = self.store.get_item(self.board.id, key).ok().flatten();
        let history = item.and_then(|item| self.store.events_for_item(item.id).ok());
        let last = history.and_then(|history| history.last().map(|event| event.id));
        self.asked_changes.to_select = Some(ToSelect {
            key: key.to_string(),
            selected: self.selected_key(),
            once: Once::Moved {
                asking: asking.clone(),
                seen,
                last: last.unwrap_or_default(),
                is_done: false,
            },
        });
    }

    /// The Main Machine has created the item `key`.
    pub(super) fn select_when_created(&mut self, key: &str) {
        self.asked_changes.to_select = Some(ToSelect {
            key: key.to_string(),
            selected: self.selected_key(),
            once: Once::Created,
        });
    }

    /// The Main Machine has answered. If nothing was done, nothing else is selected either.
    pub(super) fn settle_selection(&mut self, asking: &Asking, result: &anyhow::Result<Done>) {
        let waiting = self.asked_changes.to_select.as_mut();
        let Some(Once::Moved {
            asking: sent,
            is_done,
            ..
        }) = waiting.map(|waiting| &mut waiting.once)
        else {
            return;
        };
        if sent.id() != asking.id() {
            return;
        }
        match result {
            Ok(done) => {
                *is_done = !done.has_only_begun();
                self.select_if_there(self.selected_key());
            }
            Err(_) => self.asked_changes.to_select = None,
        }
    }

    /// Select the item if the copy on the screen has what was asked for. `selected` is what was
    /// selected before that copy came: if that is not what it was, the human has chosen it.
    pub(super) fn select_if_there(&mut self, selected: Option<String>) {
        let Some(mut waiting) = self.asked_changes.to_select.take() else {
            return;
        };
        if selected != waiting.selected {
            return;
        }
        match self.is_there(&waiting) {
            // If a copy has it and this view does not, the selection stays where it is.
            Some(true) => self.select_item(&waiting.key),
            // What becomes of the item from now on has nothing to do with the request.
            Some(false) => {}
            None => {
                waiting.selected = self.selected_key();
                self.asked_changes.to_select = Some(waiting);
            }
        }
    }

    /// Whether the copy on the screen has it, or says that nothing has come of it. `None` if it
    /// does not say anything yet.
    fn is_there(&self, waiting: &ToSelect) -> Option<bool> {
        let item = self.store.get_item(self.board.id, &waiting.key);
        let item = item.ok().flatten()?;
        let (asking, seen, last, is_done) = match &waiting.once {
            Once::Created => return Some(true),
            Once::Moved {
                asking,
                seen,
                last,
                is_done,
            } => (asking, *seen, *last, *is_done),
        };
        let history = self.store.events_for_item(item.id).ok()?;
        let me = self.local().code_name().ok().flatten();
        let outcome = me.and_then(|me| asking.outcome_in(&history, last, &me));
        outcome.or_else(|| (is_done && item.status != seen).then_some(true))
    }
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::{Duration, Instant};

    use crossterm::event::KeyCode;

    use super::*;
    use crate::domain::{EventKind, ItemEvent, NextStep, ReworkBy, ReworkKind};
    use crate::service::change_elsewhere::samples;
    use crate::store::{NewFinalize, NewRework};
    use crate::tui::app::change_elsewhere_tests::{Desk, error, info};

    impl Desk {
        fn selected(&self) -> Option<String> {
            self.app.selected_key()
        }

        /// Have `mac` do it, and get the copy with that.
        fn finish(&mut self) {
            self.get_answers();
            self.get_copy();
        }

        /// The request about `key` is under way, without anybody who waits for its answer.
        fn ask(&mut self, key: &str, kind: usize) -> Asking {
            self.app.select_item(key);
            let asking = samples::asking(samples::actions().remove(kind));
            self.app.select_when_moved(key, &asking);
            asking
        }

        /// The human at `mac` moves it.
        fn move_there(&mut self, key: &str, to: Status) {
            let (store, board) = (&mut self.both.mac.store, self.both.demo.id);
            store.move_item(board, key, to).expect("move");
        }

        /// What `mac` does to the item next is what `machine` has asked for.
        fn act_for(&mut self, machine: &str, key: &str, action: &ChangeAction) {
            let item = self.item_there(key);
            let (kinds, most) = action.recorded_as();
            let store = &mut self.both.mac.store;
            let acts = store.act_for(machine, Some(item), kinds, most);
            acts.expect("act");
        }

        fn item_there(&self, key: &str) -> i64 {
            let item = self.both.mac.store.get_item(self.both.demo.id, key);
            item.expect("read").expect("an item").id
        }

        /// Until `mac` has written this down about the item. The board here hears nothing of it.
        fn wait_there(&mut self, key: &str, kind: EventKind) {
            let item = self.item_there(key);
            let begun = Instant::now();
            loop {
                let events = self.both.mac.store.events_for_item(item);
                let events = events.expect("read");
                let is_it = |event: &ItemEvent| {
                    event.kind == kind.as_str() && event.from_machine.as_deref() == Some("mini")
                };
                if events.iter().any(is_it) {
                    return;
                }
                assert!(begun.elapsed() < Duration::from_secs(20), "{kind:?}");
                self.both.exchange_with(&self.config);
                thread::sleep(Duration::from_millis(5));
            }
        }

        /// `mac` runs this before it takes an item for Done.
        fn check_with(&mut self, command: &str) {
            let config = format!(
                "[machines.mini]\nmay_change = true\n[dod]\nenforce = \"block\"\n\
                 items = [{{ text = \"tests\", check = \"{command}\" }}]\n"
            );
            self.config = toml::from_str(&config).expect("config");
        }
    }

    /// Which place in [`samples::actions`] they have.
    const ACCEPT: usize = 0;
    const REWORK: usize = 1;
    const MOVE: usize = 2;

    /// As on the Main Machine, so that the next key is about the same item.
    #[test]
    fn an_item_stays_selected_wherever_it_goes() {
        let mut desk = Desk::new();
        desk.move_to("S-1", Status::Ready);
        desk.get_answers();
        // The item is still where it was, and so is the selection.
        assert_eq!(desk.selected().as_deref(), Some("S-1"));
        desk.get_copy();
        assert_eq!(desk.statuses("S-1"), [Status::Ready; 2]);
        assert_eq!(desk.selected().as_deref(), Some("S-1"));
        // That was it: what happens to the item later is not the doing of this human.
        assert!(desk.app.asked_changes.to_select.is_none());

        desk.type_in("P");
        desk.finish();
        assert_eq!(desk.selected().as_deref(), Some("S-1"));
    }

    #[test]
    fn an_item_stays_selected_when_it_is_blocked_or_unblocked() {
        let mut desk = Desk::new();
        for (key, keys, status) in [
            ("S-4", "bno key", Status::Blocked),
            ("S-5", "u", Status::InProgress),
        ] {
            desk.on(key, keys);
            desk.press(KeyCode::Enter);
            desk.finish();
            assert_eq!(desk.statuses(key), [status; 2], "{key}");
            assert_eq!(desk.selected().as_deref(), Some(key));
        }
    }

    #[test]
    fn an_item_stays_selected_when_it_is_returned() {
        let mut desk = Desk::new();
        desk.on("S-6", "wnot yet");
        desk.press(KeyCode::Tab);
        desk.press(KeyCode::Enter);
        let waits_for = desk.app.asked_changes.to_select.as_ref();
        assert_eq!(waits_for.map(|it| it.key.as_str()), Some("S-6"));
        // The Main Machine of this test has no Herdr for the agent.
        desk.act_for("mini", "S-6", &samples::actions()[REWORK]);
        let rework = NewRework {
            by: ReworkBy::Human,
            kind: Some(ReworkKind::Human),
            agent_kind: None,
            reason: "not yet",
            commit: None,
            unmerged_base: None,
        };
        let (store, board) = (&mut desk.both.mac.store, desk.both.demo.id);
        let returned = store.rework_item(board, "S-6", rework, None);
        returned.expect("return it");
        desk.get_copy();
        assert_eq!(desk.statuses("S-6"), [Status::InProgress; 2]);
        assert_eq!(desk.selected().as_deref(), Some("S-6"));
    }

    #[test]
    fn an_item_stays_selected_when_it_is_accepted_or_reordered() {
        let mut desk = Desk::new();
        desk.on("S-6", "dy");
        desk.finish();
        assert_eq!(desk.statuses("S-6"), [Status::Done; 2]);
        assert_eq!(desk.selected().as_deref(), Some("S-6"));

        desk.on("S-2", "[");
        desk.finish();
        assert_eq!(desk.selected().as_deref(), Some("S-2"));
    }

    #[test]
    fn whoever_has_gone_to_another_item_stays_there() {
        let mut desk = Desk::new();
        // Before the answer, and after it.
        desk.move_to("S-1", Status::Ready);
        desk.app.select_item("S-4");
        desk.finish();
        assert_eq!(desk.statuses("S-1"), [Status::Ready; 2]);
        assert_eq!(desk.selected().as_deref(), Some("S-4"));

        desk.move_to("S-1", Status::Backlog);
        desk.get_answers();
        desk.app.select_item("S-6");
        desk.get_copy();
        assert_eq!(desk.statuses("S-1"), [Status::Backlog; 2]);
        assert_eq!(desk.selected().as_deref(), Some("S-6"));
    }

    #[test]
    fn the_item_that_was_changed_last_is_selected() {
        let mut desk = Desk::new();
        // Also if the other one is done later.
        desk.move_to("S-1", Status::Ready);
        desk.on("S-4", "bno key");
        desk.press(KeyCode::Enter);
        desk.finish();
        assert_eq!(desk.selected().as_deref(), Some("S-4"));

        // Whoever comes back still wants to see where it goes.
        desk.move_to("S-1", Status::Backlog);
        desk.app.select_item("S-6");
        desk.app.select_item("S-1");
        desk.finish();
        assert_eq!(desk.selected().as_deref(), Some("S-1"));
    }

    #[test]
    fn nothing_else_is_selected_if_nothing_was_done() {
        let mut desk = Desk::new();
        desk.open_move("S-1", Status::Ready);
        // Somebody on the Main Machine is faster.
        desk.move_there("S-1", Status::Cancelled);
        desk.press(KeyCode::Enter);
        desk.get_answers();
        let stale = "nothing was changed: S-1 is Cancelled now";
        assert_eq!(desk.said(), error(stale));
        assert_eq!(desk.selected().as_deref(), Some("S-1"));
        // The column keeps its place, as it does for everything that others change.
        desk.get_copy();
        assert_eq!(desk.statuses("S-1"), [Status::Cancelled; 2]);
        assert_eq!(desk.selected().as_deref(), Some("S-2"));
        assert!(desk.app.asked_changes.to_select.is_none());
    }

    /// The copy and the answer come on their own, in any order. The next key must not be about
    /// another item in between.
    #[test]
    fn a_copy_that_is_faster_than_the_answer_has_the_item_selected() {
        let mut desk = Desk::new();
        desk.move_to("S-1", Status::Ready);
        desk.wait_there("S-1", EventKind::Moved);
        desk.get_copy();
        assert_eq!(desk.statuses("S-1"), [Status::Ready; 2]);
        assert_eq!(desk.selected().as_deref(), Some("S-1"));
        assert_eq!(desk.app.starting.len(), 1, "there is no answer yet");
        desk.get_answers();
        assert_eq!(desk.said(), info("S-1 -> Ready"));
        assert_eq!(desk.selected().as_deref(), Some("S-1"));
    }

    /// The same for the other keys, which end in an entry of this kind.
    fn is_selected_before_the_answer(key: &str, keys: &str, kind: EventKind, status: Status) {
        let mut desk = Desk::new();
        desk.on(key, keys);
        if desk.app.has_modal() {
            desk.press(KeyCode::Enter);
        }
        desk.wait_there(key, kind);
        desk.get_copy();
        assert_eq!(desk.statuses(key), [status; 2]);
        assert_eq!(desk.selected().as_deref(), Some(key));
        assert!(desk.app.starting.contains_key(key), "there is no answer");
    }

    #[test]
    fn a_blocked_item_is_selected_before_the_answer() {
        is_selected_before_the_answer("S-4", "bno key", EventKind::Blocked, Status::Blocked);
    }

    #[test]
    fn an_unblocked_item_is_selected_before_the_answer() {
        is_selected_before_the_answer("S-5", "u", EventKind::Unblocked, Status::InProgress);
    }

    #[test]
    fn an_accepted_item_is_selected_before_the_answer() {
        is_selected_before_the_answer("S-6", "dy", EventKind::Moved, Status::Done);
    }

    #[test]
    fn whoever_goes_to_another_item_before_a_faster_copy_stays_there() {
        let mut desk = Desk::new();
        desk.move_to("S-1", Status::Ready);
        desk.wait_there("S-1", EventKind::Moved);
        desk.app.select_item("S-4");
        desk.get_copy();
        assert_eq!(desk.selected().as_deref(), Some("S-4"));
        desk.get_answers();
        assert_eq!(desk.selected().as_deref(), Some("S-4"));
    }

    /// The history does not have it then, but the answer says that it is as wanted.
    #[test]
    fn an_item_that_somebody_else_has_moved_to_the_same_place_is_selected() {
        let mut desk = Desk::new();
        desk.open_move("S-1", Status::Ready);
        desk.move_there("S-1", Status::Ready);
        desk.press(KeyCode::Enter);
        desk.finish();
        assert_eq!(desk.said(), info("S-1 -> Ready"));
        assert_eq!(desk.selected().as_deref(), Some("S-1"));

        // That also holds if the answer comes when the board had given up on it.
        let asking = desk.ask("S-1", MOVE);
        let unknown = Err(samples::no_answer().into());
        desk.app.finish_change(&asking, unknown);
        desk.move_there("S-1", Status::Backlog);
        desk.get_copy();
        assert_eq!(desk.selected().as_deref(), Some("S-3"));
        let done = samples::done(asking.action().clone(), None, &[]);
        desk.app.finish_late_change(&asking, Ok(done));
        assert_eq!(desk.selected().as_deref(), Some("S-1"));
    }

    #[test]
    fn an_item_stays_selected_when_its_checks_have_passed() {
        let mut desk = Desk::new();
        desk.check_with("true");
        desk.on("S-6", "dy");
        desk.get_answers();
        assert_eq!(desk.said(), info("S-6 accepted; it is being checked"));
        desk.wait_there("S-6", EventKind::Moved);
        desk.get_copy();
        assert_eq!(desk.statuses("S-6"), [Status::Done; 2]);
        assert_eq!(desk.selected().as_deref(), Some("S-6"));
    }

    /// An acceptance whose checks fail, after an answer that only says that they have begun.
    fn accept_in_vain() -> Desk {
        let mut desk = Desk::new();
        desk.check_with("false");
        desk.on("S-6", "dy");
        desk.get_answers();
        assert_eq!(desk.said(), info("S-6 accepted; it is being checked"));
        assert!(desk.app.asked_changes.to_select.is_some());
        desk.wait_there("S-6", EventKind::ChangeFailed);
        desk
    }

    /// The human at the Main Machine returns the item, which has nothing to do with the acceptance.
    fn is_not_followed(mut desk: Desk) {
        desk.move_there("S-6", Status::InProgress);
        desk.get_copy();
        assert_eq!(desk.statuses("S-6"), [Status::InProgress; 2]);
        assert_eq!(desk.selected(), None, "nothing else is in Review");
    }

    #[test]
    fn an_acceptance_that_has_failed_takes_the_selection_nowhere() {
        let mut desk = accept_in_vain();
        desk.get_copy();
        assert_eq!(desk.statuses("S-6"), [Status::Review; 2]);
        assert_eq!(desk.selected().as_deref(), Some("S-6"));
        assert!(desk.app.asked_changes.to_select.is_none());
        is_not_followed(desk);
    }

    #[test]
    fn nor_does_it_if_the_same_copy_has_what_came_after_that() {
        is_not_followed(accept_in_vain());
    }

    /// The Main Machine may have stopped in the middle of the checks and have written nothing down.
    #[test]
    fn what_others_do_to_the_item_is_not_taken_for_what_was_asked_for() {
        let mut desk = Desk::new();
        let asking = desk.ask("S-6", ACCEPT);
        let begun = samples::done(asking.action().clone(), Some(NextStep::Checking), &[]);
        desk.app.finish_change(&asking, Ok(begun));
        desk.act_for("air", "S-6", asking.action());
        is_not_followed(desk);
    }

    /// As on the Main Machine: the merge is up to its agent, and the human has the next item in
    /// Review when that is through.
    #[test]
    fn an_accepted_item_is_not_followed_through_its_merge() {
        let mut desk = Desk::new();
        let asking = desk.ask("S-6", ACCEPT);
        let begun = samples::done(asking.action().clone(), Some(NextStep::Merging), &[]);
        desk.app.finish_change(&asking, Ok(begun));
        desk.get_copy();
        assert!(desk.app.asked_changes.to_select.is_some(), "not there yet");

        desk.act_for("mini", "S-6", asking.action());
        let merge = NewFinalize {
            queued: None,
            board_id: desk.both.demo.id,
            key: "S-6",
            agent: "finalize-demo-s-6",
            pane_id: None,
            workspace_id: None,
            tab_id: None,
            token: "t",
            base_ref: None,
            head_ref: None,
            worktree_path: None,
            source_checkout: None,
            auto_review: None,
            ahead: None,
        };
        let merge = desk.both.mac.store.start_finalize(merge);
        assert!(merge.expect("start the merge").is_pending());
        desk.get_copy();
        assert_eq!(desk.selected().as_deref(), Some("S-6"));
        assert!(desk.app.asked_changes.to_select.is_none());
    }
}
