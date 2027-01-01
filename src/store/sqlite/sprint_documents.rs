//! Writing the documents of the Sprint Review and Retrospective: the items that feedback and
//! action items put into the Product Backlog, and how both go back if the document cannot be
//! written.

use rusqlite::{OptionalExtension, params};

use super::error::StoreError;
use super::machines::guard_new_items;
use super::sprint_plan::insert_plan_items;
use super::{Store, now_rfc3339};
use crate::domain::{Item, NewItem, ScrumEvent};

impl Store {
    /// Put `items` into the Product Backlog in one transaction. Returns the created items.
    pub fn create_backlog_items(
        &mut self,
        board_id: i64,
        items: &[NewItem],
    ) -> Result<Vec<Item>, StoreError> {
        for item in items {
            item.validate()?;
        }
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let now = now_rfc3339();
        let tx = self.write_tx()?;
        guard_new_items(&tx, items.iter().map(|item| item.machine.as_deref()))?;
        let keys = insert_plan_items(&tx, board_id, None, items, &now)?;
        tx.commit()?;
        self.items_by_keys(board_id, &keys)
    }

    /// Put `items` into the Product Backlog and record that `event` was held for the sprint,
    /// all in one transaction. Returns the created items.
    pub fn create_items_and_record_event_held(
        &mut self,
        board_id: i64,
        items: &[NewItem],
        sprint_id: i64,
        event: ScrumEvent,
    ) -> Result<Vec<Item>, StoreError> {
        for item in items {
            item.validate()?;
        }
        let now = now_rfc3339();
        let tx = self.write_tx()?;
        guard_new_items(&tx, items.iter().map(|item| item.machine.as_deref()))?;
        let keys = insert_plan_items(&tx, board_id, None, items, &now)?;
        set_held_in_tx(&tx, sprint_id, event, Some(&now))?;
        tx.commit()?;
        self.items_by_keys(board_id, &keys)
    }

    /// Undo [`Self::create_items_and_record_event_held`]: remove the items `keys` again and put
    /// the sprint's held time back to `held_at`, all in one transaction.
    pub fn remove_items_and_restore_event_held(
        &mut self,
        board_id: i64,
        keys: &[String],
        sprint_id: i64,
        event: ScrumEvent,
        held_at: Option<&str>,
    ) -> Result<(), StoreError> {
        let tx = self.write_tx()?;
        for key in keys {
            let id: Option<i64> = tx
                .query_row(
                    "SELECT id FROM item WHERE board_id = ?1 AND key = ?2",
                    params![board_id, key],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(id) = id else {
                continue;
            };
            tx.execute("DELETE FROM item_event WHERE item_id = ?1", [id])?;
            tx.execute("DELETE FROM item WHERE id = ?1", [id])?;
        }
        set_held_in_tx(&tx, sprint_id, event, held_at)?;
        tx.commit()?;
        Ok(())
    }
}

fn set_held_in_tx(
    tx: &rusqlite::Transaction<'_>,
    sprint_id: i64,
    event: ScrumEvent,
    at: Option<&str>,
) -> Result<(), StoreError> {
    let column = match event {
        ScrumEvent::SprintReview => "review_held_at",
        ScrumEvent::Retrospective => "retro_held_at",
    };
    tx.execute(
        &format!("UPDATE sprint SET {column} = ?1 WHERE id = ?2"),
        params![at, sprint_id],
    )?;
    Ok(())
}
