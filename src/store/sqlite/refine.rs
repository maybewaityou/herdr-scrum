//! Writing a refined item and the children that it is split into: all of it, or nothing.

use rusqlite::params;

use super::error::StoreError;
use super::items::{ItemEdit, guard_seen, query_item, update_in_tx};
use super::machines::guard_new_items;
use super::relations::set_parent_in_tx;
use super::sprint_plan::insert_plan_items;
use super::{Store, now_rfc3339};
use crate::domain::{EventKind, Item, NewItem};

impl Store {
    /// Write a proposal about an item that was as in `seen`, and return the item and its new
    /// children. It is refused if it sets a field that has got another value since.
    ///
    /// Its description is only for an item that has none by now. The children get the priority
    /// and the labels that the item has by now. `caller_pane` is as for [`Store::update_item`].
    pub fn refine_item(
        &mut self,
        seen: &Item,
        edit: &ItemEdit,
        children: &[NewItem],
        notes: Option<&str>,
        caller_pane: Option<&str>,
    ) -> Result<(Item, Vec<Item>), StoreError> {
        let (board_id, key) = (seen.board_id, seen.key.as_str());
        let not_found = || StoreError::ItemNotFound(key.to_string());
        let tx = self.write_tx()?;
        let item = query_item(&tx, board_id, key)?.ok_or_else(not_found)?;
        let is_described = |text: &String| !text.trim().is_empty();
        let mut edit = edit.clone();
        if item.description.as_ref().is_some_and(is_described) {
            edit.description = None;
        }
        guard_seen(&item, seen, &edit)?;

        let now = now_rfc3339();
        update_in_tx(&tx, &item, &edit, caller_pane, &now)?;
        tx.execute(
            "INSERT INTO item_event (item_id, at, kind, note) VALUES (?1, ?2, ?3, ?4)",
            params![item.id, now, EventKind::Refined.as_str(), notes],
        )?;

        let children: Vec<NewItem> = children
            .iter()
            .map(|child| NewItem {
                priority: item.priority,
                labels: item.labels.clone(),
                ..child.clone()
            })
            .collect();
        for child in &children {
            child.validate()?;
        }
        guard_new_items(&tx, children.iter().map(|child| child.machine.as_deref()))?;
        let keys = insert_plan_items(&tx, board_id, None, &children, &now)?;
        for child in &keys {
            set_parent_in_tx(&tx, board_id, child, Some(key))?;
        }
        tx.commit()?;

        let item = self.get_item(board_id, key)?.ok_or_else(not_found)?;
        Ok((item, self.items_by_keys(board_id, &keys)?))
    }
}
