//! Moving several items at once between the active Sprint and the Product Backlog.

use anyhow::Context;

use crate::domain::{Board, Item, Sprint, Status};
use crate::store::{Store, StoreError};

/// Why an item stays where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeSkip {
    AlreadyInSprint,
    /// Done or Cancelled, which counts for the Sprint it ended in.
    Finished(Status),
    Archived,
    /// It was already moved out of the sprint since the change was prepared.
    NotInSprint,
}

/// What becomes of several items: they join the active Sprint, or go back to the
/// Product Backlog if all that can be moved are in it.
#[derive(Debug, Clone, Default)]
pub struct ScopeChange {
    pub to_sprint: bool,
    pub items: Vec<Item>,
    pub skipped: Vec<(String, ScopeSkip)>,
}

impl ScopeChange {
    pub fn of<'a>(items: impl IntoIterator<Item = &'a Item>, sprint: &Sprint) -> Self {
        let mut change = Self::default();
        for item in items {
            let skip = match item.status {
                _ if item.archived_at.is_some() => ScopeSkip::Archived,
                Status::Done | Status::Cancelled => ScopeSkip::Finished(item.status),
                _ => {
                    change.items.push(item.clone());
                    continue;
                }
            };
            change.skipped.push((item.key.clone(), skip));
        }
        let is_in_sprint = |item: &Item| item.sprint_id == Some(sprint.id);
        change.to_sprint = !change.items.iter().all(is_in_sprint);
        if change.to_sprint {
            let (inside, outside) = change.items.into_iter().partition(is_in_sprint);
            let inside: Vec<Item> = inside;
            let inside = inside.into_iter();
            let skipped = inside.map(|item| (item.key, ScopeSkip::AlreadyInSprint));
            change.skipped.extend(skipped);
            change.items = outside;
        }
        change
    }

    /// What becomes of these items when they go back to the Product Backlog now.
    /// Done, Cancelled, archived and items no longer in the sprint are skipped,
    /// and the direction never turns into joining the sprint.
    pub fn returning<'a>(items: impl IntoIterator<Item = &'a Item>, sprint: &Sprint) -> Self {
        let mut change = Self::default();
        for item in items {
            let skip = match item.status {
                _ if item.archived_at.is_some() => ScopeSkip::Archived,
                Status::Done | Status::Cancelled => ScopeSkip::Finished(item.status),
                _ if item.sprint_id != Some(sprint.id) => ScopeSkip::NotInSprint,
                _ => {
                    change.items.push(item.clone());
                    continue;
                }
            };
            change.skipped.push((item.key.clone(), skip));
        }
        change
    }

    /// The items already in the flow that would leave the Sprint. Its figures change
    /// without them, so the human is asked first, as before they are archived.
    pub fn in_flight_leaving(&self) -> Vec<(String, Status)> {
        let leaving = self.items.iter().filter(|_| !self.to_sprint);
        leaving
            .filter(|item| item.status.is_in_flight())
            .map(|item| (item.key.clone(), item.column()))
            .collect()
    }
}

/// What would become of the items with these keys now.
pub fn scope_change(
    store: &Store,
    board: &Board,
    sprint: &Sprint,
    keys: &[String],
) -> Result<ScopeChange, StoreError> {
    let items = load_items(store, board, keys)?;
    Ok(ScopeChange::of(&items, sprint))
}

/// What would become of the items with these keys now, going back to the
/// Product Backlog. The direction stays to the backlog, whatever happened
/// while the human was asked.
pub fn scope_change_to_backlog(
    store: &Store,
    board: &Board,
    sprint: &Sprint,
    keys: &[String],
) -> Result<ScopeChange, StoreError> {
    let items = load_items(store, board, keys)?;
    Ok(ScopeChange::returning(&items, sprint))
}

fn load_items(store: &Store, board: &Board, keys: &[String]) -> Result<Vec<Item>, StoreError> {
    let items = keys.iter().map(|key| {
        store
            .get_item(board.id, key)?
            .ok_or_else(|| StoreError::ItemNotFound(key.clone()))
    });
    items.collect()
}

/// Carry it out for all of its items, or for none of them if one is refused.
pub fn apply_scope_change(
    store: &mut Store,
    board: &Board,
    sprint: &Sprint,
    change: &ScopeChange,
) -> anyhow::Result<()> {
    let keys: Vec<String> = change.items.iter().map(|item| item.key.clone()).collect();
    let target = change.to_sprint.then_some(sprint.id);
    store
        .set_items_sprint(board.id, &keys, target)
        .context("no item was moved")
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::{ItemKind, NewItem};

    fn new_item(title: &str) -> NewItem {
        NewItem {
            kind: ItemKind::Task,
            title: title.to_string(),
            description: None,
            acceptance: None,
            priority: 3,
            points: Some(3),
            difficulty: None,
            labels: Vec::new(),
            external_ref: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            goal_item: false,
            machine: None,
        }
    }

    /// S-1 and S-2 are in the Sprint and S-3 and S-4 are not. S-2 and S-4 are Done.
    fn setup() -> (Store, Board, Sprint) {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let sprint = store.start_sprint(board.id, "s1", 7, None).unwrap();
        for sprint_id in [Some(sprint.id), Some(sprint.id), None, None] {
            let new = new_item("work");
            store.create_item(board.id, &new, sprint_id).unwrap();
        }
        for key in ["S-2", "S-4"] {
            for status in [
                Status::Ready,
                Status::InProgress,
                Status::Review,
                Status::Done,
            ] {
                store.move_item(board.id, key, status).unwrap();
            }
        }
        (store, board, sprint)
    }

    fn keys(keys: &[&str]) -> Vec<String> {
        keys.iter().map(|key| key.to_string()).collect()
    }

    fn sprint_of(store: &Store, board: &Board, key: &str) -> Option<i64> {
        store.get_item(board.id, key).unwrap().unwrap().sprint_id
    }

    #[test]
    fn items_join_the_sprint_and_only_return_when_all_are_in_it() {
        use ScopeSkip::{AlreadyInSprint, Archived, Finished};
        let (mut store, board, sprint) = setup();
        store
            .create_item(board.id, &new_item("old"), Some(sprint.id))
            .unwrap();
        store.archive_item(board.id, "S-5").unwrap();
        let done = Finished(Status::Done);
        for (marked, to_sprint, moved, skipped) in [
            (vec!["S-3"], true, vec!["S-3"], vec![]),
            (vec!["S-1"], false, vec!["S-1"], vec![]),
            (
                vec!["S-1", "S-2", "S-3", "S-5"],
                true,
                vec!["S-3"],
                vec![("S-2", done), ("S-5", Archived), ("S-1", AlreadyInSprint)],
            ),
            // What cannot be moved has no say in the direction.
            (vec!["S-1", "S-4"], false, vec!["S-1"], vec![("S-4", done)]),
        ] {
            let change = scope_change(&store, &board, &sprint, &keys(&marked)).unwrap();
            let items: Vec<&str> = change.items.iter().map(|item| item.key.as_str()).collect();
            let left: Vec<(&str, ScopeSkip)> = change
                .skipped
                .iter()
                .map(|(key, why)| (key.as_str(), *why))
                .collect();
            assert_eq!((items, left), (moved, skipped), "{marked:?}");
            assert_eq!(change.to_sprint, to_sprint, "{marked:?}");
        }

        let nothing = scope_change(&store, &board, &sprint, &keys(&["S-2", "S-5"])).unwrap();
        assert!(nothing.items.is_empty());
        let unknown = scope_change(&store, &board, &sprint, &keys(&["S-9"]));
        assert!(matches!(unknown, Err(StoreError::ItemNotFound(_))));
    }

    #[test]
    fn only_items_in_the_flow_that_leave_the_sprint_are_asked_about() {
        let (mut store, board, sprint) = setup();
        let asked = |store: &Store, marked: &[&str]| {
            let change = scope_change(store, &board, &sprint, &keys(marked)).unwrap();
            change.in_flight_leaving()
        };
        assert_eq!(asked(&store, &["S-1"]), []);
        for key in ["S-1", "S-3"] {
            store.move_item(board.id, key, Status::Ready).unwrap();
        }
        let ready = ("S-1".to_string(), Status::Ready);
        assert_eq!(asked(&store, &["S-1"]), [ready]);
        assert_eq!(asked(&store, &["S-1", "S-3"]), []);
    }

    #[test]
    fn returning_skips_finished_archived_and_absent_items_and_keeps_the_direction() {
        use ScopeSkip::{Archived, Finished, NotInSprint};
        let (mut store, board, sprint) = setup();
        let marked = keys(&["S-1", "S-2", "S-3", "S-4"]);
        let change = scope_change_to_backlog(&store, &board, &sprint, &marked).unwrap();
        assert!(!change.to_sprint);
        let items: Vec<&str> = change.items.iter().map(|item| item.key.as_str()).collect();
        assert_eq!(items, ["S-1"]);
        let done = Finished(Status::Done);
        let skipped: Vec<(&str, ScopeSkip)> = change
            .skipped
            .iter()
            .map(|(key, why)| (key.as_str(), *why))
            .collect();
        assert_eq!(
            skipped,
            [("S-2", done), ("S-3", NotInSprint), ("S-4", done),]
        );

        store.archive_item(board.id, "S-1").unwrap();
        let change = scope_change_to_backlog(&store, &board, &sprint, &marked).unwrap();
        assert!(!change.to_sprint);
        assert!(change.items.is_empty());
        assert_eq!(change.skipped[0], ("S-1".to_string(), Archived));
    }

    #[test]
    fn a_change_is_carried_out_for_all_items_or_for_none() {
        let (mut store, board, sprint) = setup();
        let marked = keys(&["S-1", "S-3"]);
        let change = scope_change(&store, &board, &sprint, &marked).unwrap();
        apply_scope_change(&mut store, &board, &sprint, &change).unwrap();
        for key in &marked {
            assert_eq!(sprint_of(&store, &board, key), Some(sprint.id));
        }

        // S-3 is cancelled while the human is being asked.
        let change = scope_change(&store, &board, &sprint, &marked).unwrap();
        assert!(!change.to_sprint);
        store.move_item(board.id, "S-3", Status::Cancelled).unwrap();
        let refused = apply_scope_change(&mut store, &board, &sprint, &change);
        let refused = format!("{:#}", refused.unwrap_err());
        assert!(refused.starts_with("no item was moved: "), "{refused}");
        assert_eq!(sprint_of(&store, &board, "S-1"), Some(sprint.id));

        let change = scope_change(&store, &board, &sprint, &marked).unwrap();
        apply_scope_change(&mut store, &board, &sprint, &change).unwrap();
        assert_eq!(sprint_of(&store, &board, "S-1"), None);
    }
}
