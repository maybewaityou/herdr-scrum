//! What the human decides about a Follow-up. Nothing else may call this: which work
//! enters the Product Backlog is not up to the program (ADR 0001).

use crate::domain::{Board, FollowUp, Item, ItemKind, NewItem, Wording};
use crate::store::{Store, StoreError};

/// Label of the items that were made of a Follow-up.
const LABEL: &str = "follow-up";

/// Put a Follow-up into the Product Backlog as an item of its own.
pub fn file_follow_up(store: &mut Store, board: &Board, id: i64) -> Result<Item, StoreError> {
    let follow_up = store.follow_up(board.id, id)?;
    let new = NewItem {
        kind: ItemKind::Task,
        title: NewItem::title_of(&follow_up.text),
        description: Some(description(&follow_up)),
        acceptance: None,
        priority: 3,
        points: None,
        difficulty: None,
        labels: vec![LABEL.to_string()],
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
    };
    store.file_follow_up(board.id, id, &new)
}

/// The agent that will work on the item reads only this, so it says where the text is
/// from.
fn description(follow_up: &FollowUp) -> String {
    format!(
        "Follow-up of {} ({}), from its {}:\n\n{}",
        follow_up.item,
        follow_up.item_title,
        follow_up.author(Wording::ENGLISH),
        follow_up.text
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::Status;
    use crate::store::NewReport;

    #[test]
    fn the_item_says_where_it_is_from() {
        let mut store = Store::open_in_memory().unwrap();
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let new = |title: &str| NewItem {
            kind: ItemKind::Story,
            title: title.to_string(),
            description: None,
            acceptance: None,
            priority: 1,
            points: None,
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
        };
        let sprint = store.start_sprint(board.id, "s1", 7, None).unwrap();
        let item = store.create_item(board.id, &new("upload"), Some(sprint.id));
        let key = item.unwrap().key;
        for status in [Status::Ready, Status::InProgress] {
            store.move_item(board.id, &key, status).unwrap();
        }
        let long = "很".repeat(101);
        let text = "The retries have no limit.\nSee `retry.rs`.".to_string();
        let report = NewReport {
            summary: "done",
            follow_ups: &[text, long.clone()],
        };
        store
            .report_completion(board.id, &key, report, None)
            .unwrap();
        let ids: Vec<i64> = store
            .follow_ups(board.id)
            .unwrap()
            .iter()
            .map(|it| it.id)
            .collect();

        let item = file_follow_up(&mut store, &board, ids[0]).unwrap();
        assert_eq!(item.title, "The retries have no limit.");
        assert_eq!(
            item.description.as_deref(),
            Some(
                "Follow-up of S-1 (upload), from its Completion Report:\n\n\
                 The retries have no limit.\nSee `retry.rs`."
            )
        );
        assert_eq!((item.status, item.sprint_id), (Status::Backlog, None));
        assert_eq!((item.priority, item.labels), (3, vec![LABEL.to_string()]));

        let item = file_follow_up(&mut store, &board, ids[1]).unwrap();
        assert_eq!(item.title, format!("{}...", "很".repeat(97)));
        assert!(item.description.unwrap().ends_with(&long));
    }
}
