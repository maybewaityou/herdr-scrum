//! The message `rework`: the Main Machine returns an item to this computer, which has worked on
//! it before.
//!
//! One that `repeats` another is the same Rework, with commits that were lacking. The first one
//! may have begun in the meantime, because they have come some other way. Then the second has no
//! effect at all, and nobody gets its file. That cannot be told from what is in the two: the same
//! item can be returned twice for the same reason, at the same commit.

use serde_json::json;

use super::handlers::earlier_dispatch;
use crate::domain::dispatch::{NOT_STARTED, ReworkPayload};
use crate::domain::{Incoming, MESSAGE_FORMAT, NewMessage, Outcome};
use crate::store::{Handling, LastRework, Store, StoreError};

/// It is only recorded here. [`crate::service::received_rework`] tells the agent.
pub(super) fn rework(message: &Incoming, handling: &Handling<'_>) -> Result<Outcome, StoreError> {
    let Ok(rework) = serde_json::from_value::<ReworkPayload>(message.payload.clone()) else {
        return Ok(Outcome::NotUnderstood);
    };
    let Some(received) = handling.current_received(message)? else {
        return Ok(earlier_dispatch());
    };
    if handling.last_rework(&received, repeats(message))? == LastRework::IsRepeated {
        return Ok(is_repeated());
    }
    if !handling.receive_rework(&received, &message.id, &rework, message.file.as_deref())? {
        return Ok(later());
    }
    Ok(Outcome::Done)
}

fn repeats(message: &Incoming) -> Option<&str> {
    message.payload["repeats"].as_str()
}

fn is_repeated() -> Outcome {
    Outcome::Ignored("it repeats a Rework that is not waited for any more".to_string())
}

fn later() -> Outcome {
    Outcome::Later("the last Rework of the item is still being begun".to_string())
}

/// Whether the message has no effect because the Rework that it repeats does not wait any more.
pub(super) fn has_no_effect(store: &Store, message: &Incoming) -> Result<bool, StoreError> {
    let (Some(dispatch), Some(repeats)) = (message.dispatch(), repeats(message)) else {
        return Ok(false);
    };
    Ok(store.last_rework(dispatch, Some(repeats))? == LastRework::IsRepeated)
}

/// The Bundle of the message will never come, `why` says which. Neither this Rework begins nor an
/// earlier one that waits for commits, and the Main Machine hears of it once.
pub(super) fn has_lost_its_file(
    message: &Incoming,
    why: &str,
    handling: &Handling<'_>,
) -> Result<Outcome, StoreError> {
    if let Some(received) = handling.current_received(message)? {
        match handling.last_rework(&received, repeats(message))? {
            LastRework::IsRepeated => return Ok(is_repeated()),
            // An agent may just be getting it.
            LastRework::IsBeingBegun => return Ok(later()),
            LastRework::Waits => {
                handling.rework_is_not_begun(&received, why)?;
                return Ok(Outcome::Done);
            }
            LastRework::IsOver => {}
        }
    }
    not_started(message, why, handling)?;
    Ok(Outcome::Done)
}

/// Say that no agent begins with what `message` brings.
pub(super) fn not_started(
    message: &Incoming,
    why: &str,
    handling: &Handling<'_>,
) -> Result<(), StoreError> {
    handling.send(&NewMessage {
        board: &message.board,
        to: &message.from,
        kind: NOT_STARTED,
        payload: json!({
            "format": MESSAGE_FORMAT,
            "key": message.key(),
            "dispatch": message.dispatch(),
            "reason": why,
        }),
        file: None,
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::Item;
    use crate::domain::dispatch::ReceivedDispatch;
    use crate::service::messages::{Handler, Handlers};
    use crate::store::received_from_mac;
    use crate::test_dispatch::TestDispatch;

    const WHY: &str = "the hub has lost the file with the commits";

    /// This computer is `mini`, where an agent has worked on an item from `mac`.
    struct Mini {
        store: Store,
        dispatch: TestDispatch,
        item: Item,
    }

    impl Mini {
        fn new() -> Self {
            let mut store = Store::open_in_memory().expect("store");
            let board = store.get_or_create_board("demo", "Demo", None);
            let board = board.expect("board");
            let dispatch = received_from_mac(&mut store, &board);
            let item = store.get_item(board.id, &dispatch.key).expect("look up");
            Self {
                store,
                dispatch,
                item: item.expect("the item"),
            }
        }

        /// The example of the protocol after a failed merge, with a Bundle.
        fn message(&self, id: &str, repeats: Option<&str>) -> Incoming {
            let mut payload = self.dispatch.payload();
            payload["by"] = json!("merge");
            payload["reason"] = json!("合并到 main 时有冲突：src/login.ts");
            payload["head"] = json!("9b2d7f3e5a1c4d6e8f0a2b4c6d8e0f1a3b5c7d9e");
            payload["base"] =
                json!({ "branch": "main", "commit": "4c1e9a7b2d5f8036e1a4c7b0d3f6928e5b1a4c7d" });
            if let Some(repeats) = repeats {
                payload["repeats"] = json!(repeats);
            }
            Incoming {
                id: id.to_string(),
                board: self.dispatch.board.clone(),
                from: self.dispatch.main_machine.clone(),
                kind: crate::domain::dispatch::REWORK.to_string(),
                sent_at: "2026-12-31T08:00:00Z".to_string(),
                file: Some("the bundle".to_string()),
                payload,
                ..Incoming::default()
            }
        }

        fn received(&self) -> ReceivedDispatch {
            let received = self.store.received_dispatch(self.item.id);
            received.expect("look up").expect("a dispatch")
        }

        fn arrives(&mut self, message: &Incoming) -> Outcome {
            let handle = |handling: &Handling<'_>| Handlers.handle(message, handling);
            self.store.in_one_transaction(handle).expect("handle")
        }

        fn has_lost_the_file_of(&mut self, message: &Incoming) -> Outcome {
            let lose = |handling: &Handling<'_>| Handlers.has_lost_its_file(message, WHY, handling);
            self.store.in_one_transaction(lose).expect("handle")
        }

        fn sets_out_to_begin(&mut self) {
            let received = self.received();
            assert!(self.store.claim_rework(&received).expect("claim"));
        }

        fn lacks_a_commit(&mut self) {
            self.sets_out_to_begin();
            let received = self.received();
            let has = crate::service::messages::commits::has(
                (&received.board, &received.main_machine),
                &[],
                Some(&received.id),
                None,
            );
            let lacks = ["4c1e9a7b2d5f8036e1a4c7b0d3f6928e5b1a4c7d".to_string()];
            let wait = |handling: &Handling<'_>| handling.rework_waits(&received, &lacks, &has);
            self.store.in_one_transaction(wait).expect("wait");
        }

        fn agent_begins(&mut self) {
            self.sets_out_to_begin();
            let received = self.received();
            let begin = |handling: &Handling<'_>| handling.rework_is_begun(&received, None);
            self.store.in_one_transaction(begin).expect("begin");
        }

        fn is_to_begin(&self) -> bool {
            !self.store.reworks_to_begin().expect("list").is_empty()
        }

        /// The kinds of what the Main Machine was told.
        fn told(&self) -> Vec<String> {
            let messages = self.store.outgoing_messages().expect("list").into_iter();
            messages.map(|message| message.kind).collect()
        }
    }

    #[test]
    fn what_repeats_a_rework_takes_its_place_only_while_that_waits() {
        let mut mini = Mini::new();
        let first = mini.message("r-1", None);
        assert_eq!(mini.arrives(&first), Outcome::Done);
        mini.sets_out_to_begin();
        let second = mini.message("r-2", Some("r-1"));
        assert!(matches!(mini.arrives(&second), Outcome::Later(_)));

        let mut mini = Mini::new();
        mini.arrives(&first);
        mini.lacks_a_commit();
        assert!(!Handlers.has_no_effect(&mini.store, &second).expect("ask"));
        assert_eq!(mini.arrives(&second), Outcome::Done);
        assert_eq!(mini.told(), ["has"]);
        mini.agent_begins();

        let mut mini = Mini::new();
        mini.arrives(&first);
        mini.agent_begins();
        let told = mini.told();
        // So nobody gets its file either.
        assert!(Handlers.has_no_effect(&mini.store, &second).expect("ask"));
        assert!(matches!(mini.arrives(&second), Outcome::Ignored(_)));
        assert!(!mini.is_to_begin());
        assert_eq!(mini.told(), told);
        // Here, nobody knows the one that this repeats, as after an update.
        let other = mini.message("r-3", Some("r-0"));
        assert!(!Handlers.has_no_effect(&mini.store, &other).expect("ask"));
        assert_eq!(mini.arrives(&other), Outcome::Done);
        assert!(mini.is_to_begin());
    }

    #[test]
    fn a_rework_whose_file_is_lost_is_answered_once() {
        let mut mini = Mini::new();
        let first = mini.message("r-1", None);
        assert_eq!(mini.has_lost_the_file_of(&first), Outcome::Done);
        assert_eq!(mini.told(), ["not_started"]);

        // The first one does not wait any longer than the second.
        let mut mini = Mini::new();
        mini.arrives(&first);
        let second = mini.message("r-2", Some("r-1"));
        mini.sets_out_to_begin();
        let begins = mini.has_lost_the_file_of(&second);
        assert!(matches!(begins, Outcome::Later(_)), "{begins:?}");
        assert_eq!(mini.told(), [""; 0]);

        let mut mini = Mini::new();
        mini.arrives(&first);
        mini.lacks_a_commit();
        assert_eq!(mini.has_lost_the_file_of(&second), Outcome::Done);
        assert!(!mini.is_to_begin());
        assert_eq!(mini.told(), ["has", "not_started"]);

        // An agent has it already.
        let mut mini = Mini::new();
        mini.arrives(&first);
        mini.agent_begins();
        let told = mini.told();
        let ignored = mini.has_lost_the_file_of(&second);
        assert!(matches!(ignored, Outcome::Ignored(_)), "{ignored:?}");
        assert_eq!(mini.told(), told);
    }
}
