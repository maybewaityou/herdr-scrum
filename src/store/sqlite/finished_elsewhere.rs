//! Items that are Done or cancelled at the Main Machine, on the Machine that has worked on them.
//! What was made for them here is removed first, which other processes see to. Then they are
//! Done or cancelled here as well.

use super::Store;
use super::agents::clear_link;
use super::dispatches::map_received;
use super::error::StoreError;
use super::items::{ITEM_COLUMNS_QUALIFIED, map_item};
use super::take_back::UNSETTLED;
use super::transitions::apply_transition;
use crate::domain::dispatch::{ReceivedDispatch, ReceivedStep, StopReason};
use crate::domain::{EventKind, Item, Message, Status};

/// The status that the end of a Dispatch gives its item, unless that was taken back.
fn final_status(received: &ReceivedDispatch) -> Option<Status> {
    match received.step {
        ReceivedStep::Ended(StopReason::Done) => Some(Status::Done),
        ReceivedStep::Ended(StopReason::Cancelled) => Some(Status::Cancelled),
        _ => None,
    }
}

impl Store {
    /// Those for which something is still to be done here, in the order in which they came, each
    /// with its last Dispatch.
    pub fn finished_elsewhere(&self) -> Result<Vec<(Item, ReceivedDispatch)>, StoreError> {
        let mut dispatches = self.conn.prepare_cached(&format!(
            "SELECT r.* FROM received_dispatch r JOIN item ON item.id = r.item_id
             WHERE r.stop_reason <> 'taken_back' AND {UNSETTLED} ORDER BY r.seq"
        ))?;
        let mut item = self.conn.prepare_cached(&format!(
            "SELECT {ITEM_COLUMNS_QUALIFIED} FROM item WHERE item.id = ?1"
        ))?;
        let mut finished = Vec::new();
        let mut rows = dispatches.query([])?;
        while let Some(row) = rows.next()? {
            let received = map_received(row)?;
            finished.push((item.query_row([received.item_id], map_item)?, received));
        }
        Ok(finished)
    }

    /// Record that nothing is left to do here for the item of `received`, which is as finished
    /// as at its Main Machine from now on. It does nothing if another process has done so, or if
    /// the item was dispatched again.
    pub fn is_finished_here(
        &mut self,
        received: &ReceivedDispatch,
        note: &Message,
    ) -> Result<(), StoreError> {
        let Some(to) = final_status(received) else {
            return Ok(());
        };
        let tx = self.write_tx()?;
        let item = tx
            .prepare_cached(&format!(
                "SELECT {ITEM_COLUMNS_QUALIFIED}
                 FROM received_dispatch r JOIN item ON item.id = r.item_id
                 WHERE r.id = ?1 AND {UNSETTLED}"
            ))?
            .query_map([&received.id], map_item)?
            .next()
            .transpose()?;
        if let Some(item) = item {
            if item.status != to {
                let note = note.to_string();
                apply_transition(&tx, &item, to, None, EventKind::Moved, Some(&note))?;
            }
            clear_link(&tx, item.id)?;
            tx.commit()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domain::Board;
    use crate::domain::event_note;
    use crate::store::sqlite::test_support::*;

    fn end(store: &mut Store, id: &str, reason: StopReason) {
        store
            .in_one_transaction(|handling| {
                handling.set_received_step(id, ReceivedStep::Ended(reason))
            })
            .expect("end");
    }

    fn item(store: &Store, board: &Board, key: &str) -> Item {
        let item = store.get_item(board.id, key).expect("look up");
        item.expect("the item")
    }

    #[test]
    fn an_item_is_finished_here_once_nothing_of_it_is_left() {
        for (reason, status) in [
            (StopReason::Done, Status::Done),
            (StopReason::Cancelled, Status::Cancelled),
        ] {
            let mut store = store();
            let board = board(&mut store);
            let dispatch = received_from_mac(&mut store, &board);
            assert!(store.finished_elsewhere().expect("list").is_empty());

            end(&mut store, &dispatch.id, reason);
            let mut finished = store.finished_elsewhere().expect("list");
            let (found, received) = finished.remove(0);
            assert_eq!((found.key.as_str(), finished.len()), ("S-1", 0));
            assert_eq!(found.status, Status::InProgress, "its agent may be at work");
            assert!(store.items_to_let_go().expect("list").is_empty());

            let note = Message::new(event_note::ENDED_BY, [] as [String; 0]);
            for _ in 0..2 {
                store.is_finished_here(&received, &note).expect("finish");
                let found = item(&store, &board, "S-1");
                assert_eq!((found.status, found.linked_to()), (status, None));
                assert!(store.finished_elsewhere().expect("list").is_empty());
            }
            let events = store.events_for_item(found.id).expect("events");
            let moved = events.iter().filter(|event| event.is(EventKind::Moved));
            let notes: Vec<_> = moved.filter_map(|event| event.note.as_deref()).collect();
            assert_eq!(notes, [event_note::ENDED_BY]);
        }
    }

    #[test]
    fn an_item_that_was_taken_back_or_is_still_here_is_not_finished() {
        let mut store = store();
        let board = board(&mut store);
        let dispatch = received_from_mac(&mut store, &board);
        end(&mut store, &dispatch.id, StopReason::TakenBack);
        assert!(store.finished_elsewhere().expect("list").is_empty());
        assert_eq!(store.items_to_let_go().expect("list").len(), 1);
    }
}
