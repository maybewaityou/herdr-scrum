//! What another Machine says about the agent of an item that was dispatched to it. The item
//! follows as if the agent were here, see `Handling::agent_is`.

use jiff::Timestamp;

use crate::domain::agent_message::{AGENT, BLOCKED, ToldStatus, UNBLOCKED};
use crate::domain::{Incoming, Outcome};
use crate::store::{Handling, StoreError};

pub(super) fn is_known(kind: &str) -> bool {
    matches!(kind, AGENT | BLOCKED | UNBLOCKED)
}

pub(super) fn handle(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    let Some(dispatch) = handling.current_dispatch(message)? else {
        // Only the Machine that the agent is on says how it is.
        let why = "this computer is not the main machine of the board";
        return Ok(Outcome::Ignored(why.to_string()));
    };
    let payload = &message.payload;
    let time = |text: &str| text.parse::<Timestamp>().ok();
    if message.kind == AGENT {
        let status = payload["status"].as_str().and_then(ToldStatus::parse);
        let at = payload["at"].as_str().and_then(time);
        return match status.zip(at) {
            Some((status, at)) => handling.agent_is(&dispatch, status, at),
            None => Ok(Outcome::NotUnderstood),
        };
    }
    let Some(at) = time(&message.sent_at) else {
        return Ok(Outcome::NotUnderstood);
    };
    let reason = payload["reason"].as_str();
    let reason = reason.filter(|reason| !reason.trim().is_empty());
    if message.kind == BLOCKED {
        handling.agent_is_impeded(&dispatch, reason, at)
    } else {
        handling.agent_goes_on(&dispatch, reason, at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::{Value, json};

    use crate::domain::{Board, Status};
    use crate::service::messages::{Handler, Handlers};
    use crate::store::{Store, dispatched_to_mini, received_from_mac};
    use crate::test_dispatch::TestDispatch;

    fn new_board() -> (Store, Board) {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None);
        let board = board.expect("board");
        (store, board)
    }

    /// A message of this kind about the item, as the protocol has it.
    fn message(kind: &str, dispatch: &TestDispatch, about: Value) -> Incoming {
        let mut payload = dispatch.payload();
        let fields = payload.as_object_mut().expect("an object");
        fields.extend(about.as_object().expect("an object").clone());
        Incoming {
            id: "6f1f7c1e-0000-4000-8000-000000000001".to_string(),
            board: dispatch.board.clone(),
            from: "m_mini".to_string(),
            kind: kind.to_string(),
            sent_at: "2026-12-28T23:12:00Z".to_string(),
            payload,
            ..Incoming::default()
        }
    }

    fn agent(dispatch: &TestDispatch, status: &str) -> Incoming {
        let about = json!({ "status": status, "at": "2026-12-28T23:12:00Z" });
        message(AGENT, dispatch, about)
    }

    fn handle(store: &mut Store, message: &Incoming) -> Outcome {
        assert!(Handlers.knows(&message.kind, 1));
        let outcome = store.in_one_transaction(|handling| Handlers.handle(message, handling));
        outcome.expect("handle")
    }

    fn status(store: &Store, board: &Board, dispatch: &TestDispatch) -> Status {
        let item = store.get_item(board.id, &dispatch.key).expect("look up");
        item.expect("the item").status
    }

    #[test]
    fn the_examples_of_the_protocol_are_understood() {
        let (mut store, board) = new_board();
        let dispatch = dispatched_to_mini(&mut store, &board);
        let reason = |reason: Value| json!({ "reason": reason });
        for (message, expected) in [
            (agent(&dispatch, "blocked"), Status::Blocked),
            (agent(&dispatch, "working"), Status::InProgress),
            (
                message(BLOCKED, &dispatch, reason(json!("缺少测试账号"))),
                Status::Blocked,
            ),
            (
                message(UNBLOCKED, &dispatch, reason(Value::Null)),
                Status::InProgress,
            ),
            (agent(&dispatch, "gone"), Status::Review),
        ] {
            assert_eq!(handle(&mut store, &message), Outcome::Done, "{message:?}");
            assert_eq!(status(&store, &board, &dispatch), expected);
        }
        let item = store.get_item(board.id, &dispatch.key).expect("look up");
        let events = store.events_for_item(item.expect("the item").id);
        let notes = events.expect("events").into_iter().filter_map(|it| it.note);
        assert!(notes.into_iter().any(|note| note == "缺少测试账号"));
    }

    #[test]
    fn a_status_that_the_protocol_does_not_have_is_not_understood() {
        let (mut store, board) = new_board();
        let dispatch = dispatched_to_mini(&mut store, &board);
        for about in [
            json!({}),
            json!({ "status": "gone" }),
            json!({ "status": "gone", "at": "just now" }),
            json!({ "status": "asleep", "at": "2026-12-28T23:12:00Z" }),
        ] {
            let outcome = handle(&mut store, &message(AGENT, &dispatch, about));
            assert_eq!(outcome, Outcome::NotUnderstood);
        }
        assert_eq!(status(&store, &board, &dispatch), Status::InProgress);
    }

    #[test]
    fn only_the_machine_that_has_the_item_says_how_its_agent_is() {
        let (mut store, board) = new_board();
        let dispatch = dispatched_to_mini(&mut store, &board);
        let earlier = TestDispatch {
            id: "0b0e5c1a-0000-4000-8000-000000000099".to_string(),
            ..dispatch.clone()
        };
        let mut of_another = agent(&dispatch, "gone");
        of_another.from = "m_air".to_string();
        for message in [agent(&earlier, "gone"), of_another] {
            let outcome = handle(&mut store, &message);
            assert!(matches!(outcome, Outcome::Ignored(_)), "{outcome:?}");
        }
        assert_eq!(status(&store, &board, &dispatch), Status::InProgress);

        // It is not up to the Main Machine to say that.
        let (mut store, board) = new_board();
        let dispatch = received_from_mac(&mut store, &board);
        let mut from_mac = agent(&dispatch, "gone");
        from_mac.from = "m_mac".to_string();
        let outcome = handle(&mut store, &from_mac);
        assert!(matches!(outcome, Outcome::Ignored(_)), "{outcome:?}");
        assert_eq!(status(&store, &board, &dispatch), Status::InProgress);
    }
}
