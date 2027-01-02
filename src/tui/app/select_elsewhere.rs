//! What is selected once the board of another Machine has what was asked for.
//!
//! On the Main Machine, the item that a key has moved to another column stays selected. Here it only
//! moves with a later copy, and that takes the selection away from it: a column keeps its place. So
//! this board remembers what it has asked for, and selects the item again when a copy has that,
//! unless the human has gone to another one meanwhile.

use super::App;
use crate::domain::{ChangeAction, Status};
use crate::service::change_elsewhere::Asking;

/// The item that is to be selected.
pub(super) struct ToSelect {
    key: String,
    /// The id of the request.
    asked: String,
    /// What is selected for as long as the human does not choose something else.
    selected: Option<String>,
    /// What the item was like before. `None` if there was none.
    before: Option<Standing>,
    /// Whether the Main Machine has said that it has done it.
    is_done: bool,
}

/// What a request changes about an item that it moves.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Standing {
    status: Status,
    /// The newest merge. An accepted item stays in Review until that is through.
    merge: Option<i64>,
}

/// Whether the item can be in another column after this, where the Main Machine selects it again. In
/// the same column, it stays selected anyway.
fn moves_item(action: &ChangeAction) -> bool {
    // Named one by one, so that a new one has to decide.
    match action {
        ChangeAction::Accept(_)
        | ChangeAction::Rework { .. }
        | ChangeAction::Move { .. }
        | ChangeAction::Block { .. }
        | ChangeAction::Unblock { .. } => true,
        // These leave it in its column, and the Main Machine does not go after what it archives.
        ChangeAction::AddToSprint { .. }
        | ChangeAction::RemoveFromSprint { .. }
        | ChangeAction::Rank { .. }
        | ChangeAction::Archive { .. }
        | ChangeAction::Unarchive { .. }
        | ChangeAction::Edit { .. }
        | ChangeAction::Create { .. }
        | ChangeAction::AddDependency { .. }
        | ChangeAction::RemoveDependency { .. } => false,
    }
}

impl App {
    pub(super) fn selected_key(&self) -> Option<String> {
        self.view.selected_item().map(|item| item.key.clone())
    }

    /// What the copy on the screen says about the item.
    fn standing(&self, key: &str) -> Option<Standing> {
        let item = self.store.get_item(self.board.id, key).ok().flatten()?;
        let merge = self.view.finalizes.get(&item.id);
        Some(Standing {
            status: item.status,
            merge: merge.map(|merge| merge.id),
        })
    }

    /// This was sent off for the item `key`.
    pub(super) fn select_when_moved(&mut self, key: &str, asking: &Asking) {
        if !moves_item(asking.action()) {
            return;
        }
        self.asked_changes.to_select = Some(ToSelect {
            key: key.to_string(),
            asked: asking.id().to_string(),
            selected: self.selected_key(),
            before: self.standing(key),
            is_done: false,
        });
    }

    /// The Main Machine has created the item `key`.
    pub(super) fn select_when_created(&mut self, key: &str, asking: &Asking) {
        self.asked_changes.to_select = Some(ToSelect {
            key: key.to_string(),
            asked: asking.id().to_string(),
            selected: self.selected_key(),
            before: None,
            is_done: true,
        });
    }

    /// The Main Machine has answered. If nothing was done, nothing else is selected either.
    pub(super) fn settle_selection(&mut self, asking: &Asking, is_done: bool) {
        let to_select = &mut self.asked_changes.to_select;
        let Some(waiting) = to_select.as_mut().filter(|it| it.asked == asking.id()) else {
            return;
        };
        if !is_done {
            *to_select = None;
            return;
        }
        waiting.is_done = true;
        // The copy may have been faster than the answer.
        self.select_if_there(self.selected_key());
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
        let now = self.standing(&waiting.key).filter(|_| waiting.is_done);
        if now.is_some() && now != waiting.before {
            // If a copy has it and this view does not, the selection stays where it is.
            self.select_item(&waiting.key);
            return;
        }
        waiting.selected = self.selected_key();
        self.asked_changes.to_select = Some(waiting);
    }
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::{Duration, Instant};

    use crossterm::event::KeyCode;

    use super::*;
    use crate::service::change_elsewhere::samples;
    use crate::store::NewMerge;
    use crate::tui::app::change_elsewhere_tests::{Desk, error};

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

        fn move_there(&mut self, key: &str, to: Status) {
            let (store, board) = (&mut self.both.mac.store, self.both.demo.id);
            store.move_item(board, key, to).expect("move");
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
        let asking = desk.ask("S-6", REWORK);
        let done = samples::done(asking.action().clone(), None, &[]);
        desk.app.finish_change(&asking, Ok(done));
        desk.move_there("S-6", Status::InProgress);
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

    /// The copy and the answer come on their own, in any order.
    #[test]
    fn a_copy_that_is_faster_than_the_answer_changes_nothing() {
        let mut desk = Desk::new();
        desk.move_to("S-1", Status::Ready);
        let begun = Instant::now();
        while desk.statuses("S-1")[1] != Status::Ready {
            desk.both.exchange_with(&desk.config);
            assert!(begun.elapsed() < Duration::from_secs(20), "not done");
            thread::sleep(Duration::from_millis(5));
        }
        desk.get_copy();
        assert_eq!(desk.statuses("S-1"), [Status::Ready; 2]);
        assert_eq!(desk.selected().as_deref(), Some("S-2"), "nobody knows yet");
        desk.get_answers();
        assert_eq!(desk.selected().as_deref(), Some("S-1"));

        // The same if that took so long that the board had given up on it.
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

    /// As on the Main Machine: the merge is up to its agent, and the human has the next item in
    /// Review when that is through.
    #[test]
    fn an_accepted_item_is_not_followed_through_its_merge() {
        let mut desk = Desk::new();
        let asking = desk.ask("S-6", ACCEPT);
        let done = samples::done(asking.action().clone(), None, &[]);
        desk.app.finish_change(&asking, Ok(done));
        desk.get_copy();
        assert!(desk.app.asked_changes.to_select.is_some(), "not there yet");

        let merge = NewMerge {
            board_id: desk.both.demo.id,
            key: "S-6",
            base_ref: Some("main"),
            head_ref: Some("s-6"),
            worktree_path: None,
            source_checkout: None,
            accepted_commit: None,
            auto_review: None,
            chosen_agent: None,
        };
        let merge = desk.both.mac.store.queue_finalize(merge);
        merge.expect("queue");
        desk.get_copy();
        assert_eq!(desk.selected().as_deref(), Some("S-6"));
        assert!(desk.app.asked_changes.to_select.is_none());
    }
}
