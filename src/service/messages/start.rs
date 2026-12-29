//! The Main Machine of a joined board has an item for this computer. All that happens here is
//! that this gets on record: [`received`](crate::service::received) starts the agent.

use crate::domain::dispatch::StartPayload;
use crate::domain::{Incoming, NewItem, Outcome};
use crate::store::{Handling, StoreError};

pub(super) fn handle(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    let start = serde_json::from_value::<StartPayload>(message.payload.clone());
    if !start.is_ok_and(|start| is_possible(&start)) {
        return Ok(Outcome::NotUnderstood);
    }
    let Some(joined) = handling.joined_board(&message.board)? else {
        // The Hub still counts on this computer, and the Main Machine waits for an answer.
        handling.refuse_start(message, "the board is not joined there any more")?;
        return Ok(Outcome::Done);
    };
    if joined.main_machine_id != message.from {
        let why = "only the main machine of a board has items for others";
        return Ok(Outcome::Ignored(why.to_string()));
    }
    if handling.has_received(&message.id)? {
        return Ok(Outcome::Ignored("it has come before".to_string()));
    }
    let Some(dispatch) = handling.receive_start(message)? else {
        return Ok(Outcome::NotUnderstood);
    };
    handling.have_started(joined.board_id, &dispatch)?;
    Ok(Outcome::Done)
}

/// Whether there can be such an item. Its key becomes part of a command, and its branch is
/// moved to where the work begins: neither may be anything else.
fn is_possible(start: &StartPayload) -> bool {
    let number = start.key.strip_prefix("S-").unwrap_or_default();
    let is_key = !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit());
    let is_branch = start.branch.starts_with("scrum/");
    let item = &start.item;
    let new = NewItem {
        kind: item.kind,
        title: item.title.clone(),
        priority: item.priority,
        points: item.points,
        difficulty: None,
        description: None,
        acceptance: None,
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
    is_key && is_branch && new.validate().is_ok()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::json;

    use super::*;
    use crate::domain::dispatch::START;
    use crate::service::messages::{Handler, handlers::Handlers};
    use crate::store::{NewJoin, Store, connect_to_sample_hub};
    use crate::test_dispatch::TestDispatch;

    fn mini() -> (Store, i64) {
        let mut store = Store::open_in_memory().expect("store");
        connect_to_sample_hub(&mut store);
        let joins = NewJoin {
            hub_id: "b_1",
            slug: "shop",
            name: "Shop",
            main_machine_id: "m_mac",
            main_machine: "mac",
        };
        let joined = store.join_board(None, Path::new("/code/shop"), joins);
        let board = joined.expect("join").board_id;
        (store, board)
    }

    fn message() -> Incoming {
        let dispatch = TestDispatch::default();
        Incoming {
            payload: dispatch.start(),
            id: dispatch.id,
            board: dispatch.board,
            from: dispatch.main_machine,
            kind: START.to_string(),
            sent_at: "2026-12-28T09:00:00Z".to_string(),
            ..Incoming::default()
        }
    }

    fn handle(store: &mut Store, message: &Incoming) -> Outcome {
        let outcome = store.in_one_transaction(|handling| Handlers.handle(message, handling));
        outcome.expect("handle")
    }

    #[test]
    fn only_the_main_machine_of_a_joined_board_gives_this_computer_work_and_only_once() {
        let (mut store, board) = mini();
        let from_another = Incoming {
            from: "m_air".to_string(),
            ..message()
        };
        let outcome = handle(&mut store, &from_another);
        assert!(matches!(outcome, Outcome::Ignored(_)), "{outcome:?}");
        assert!(!store.has_items(board).expect("look up"));

        assert_eq!(handle(&mut store, &message()), Outcome::Done);
        let queue = store.start_queue(board).expect("the queue");
        assert_eq!(queue.len(), 1);
        let again = handle(&mut store, &message());
        assert!(matches!(again, Outcome::Ignored(_)), "{again:?}");
        assert_eq!(store.start_queue(board).expect("the queue"), queue);
        assert_eq!(store.outgoing_messages().expect("list").len(), 0);
    }

    #[test]
    fn the_main_machine_hears_that_its_board_is_not_joined_any_more() {
        let (mut store, board) = mini();
        store.leave_board(board).expect("leave");
        assert_eq!(handle(&mut store, &message()), Outcome::Done);
        let [answer] = &store.outgoing_messages().expect("list")[..] else {
            panic!("one answer");
        };
        assert_eq!(
            (&*answer.kind, &*answer.board, &*answer.to),
            ("not_started", "b_1", "m_mac")
        );
        let answer: serde_json::Value = serde_json::from_str(&answer.payload).expect("json");
        assert_eq!(answer["dispatch"], message().id);
        assert_eq!(answer["key"], "S-1");
        assert_eq!(answer["reason"], "the board is not joined there any more");
    }

    #[test]
    fn what_cannot_be_an_item_is_not_understood() {
        let (mut store, board) = mini();
        for (path, wrong) in [
            ("/key", json!("S-1; rm")),
            ("/key", json!("S-")),
            ("/key", json!("T-1")),
            ("/branch", json!("main")),
            ("/item/title", json!(" ")),
            ("/item/priority", json!(9)),
            ("/item/kind", json!("epoch")),
            ("/base/commit", json!(null)),
        ] {
            let mut message = message();
            *message.payload.pointer_mut(path).expect("a value") = wrong.clone();
            let outcome = handle(&mut store, &message);
            assert_eq!(outcome, Outcome::NotUnderstood, "{path}: {wrong}");
        }
        assert!(!store.has_items(board).expect("look up"));
    }
}
