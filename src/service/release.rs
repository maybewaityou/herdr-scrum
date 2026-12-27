//! Letting go of where an item was worked on, once nobody works on it any more.
//!
//! Every Herdr session numbers its tabs and panes from 1. What an item has in
//! another session therefore stays open: over here, its ids are those of somebody
//! else's tab. The human is told which session it is in.

use crate::config::{WorkspaceMode, session_name};
use crate::domain::{Item, Message};
use crate::herdr::Herdr;
use crate::store::{Store, StoreError};

use super::badges::{clear_item_badges, item_workspace_mode};
use super::board_pane::close_tab;

/// The items whose tabs stay open because they are in another Herdr session.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LeftOpen {
    /// The name of each session with the keys of its items.
    sessions: Vec<(String, Vec<String>)>,
}

impl LeftOpen {
    /// What `item` has open, if that is in another Herdr session.
    pub(super) fn of(store: &Store, item: &Item) -> Result<Self, StoreError> {
        let mut left_open = Self::default();
        if let Some(session) = store.other_session_of_item(item.id)? {
            left_open.add(item, &session);
        }
        Ok(left_open)
    }

    /// `socket` is that of the other session.
    pub(super) fn add(&mut self, item: &Item, socket: &str) {
        if item.workspace_id.is_none() && item.tab_id.is_none() && item.pane_id.is_none() {
            return;
        }
        self.append(Self {
            sessions: vec![(session_name(socket), vec![item.key.clone()])],
        });
    }

    pub fn append(&mut self, other: Self) {
        for (session, keys) in other.sessions {
            match self.sessions.iter_mut().find(|(name, _)| *name == session) {
                Some((_, known)) => known.extend(keys),
                None => self.sessions.push((session, keys)),
            }
        }
    }

    /// One message for each session.
    pub fn messages(&self) -> Vec<Message> {
        self.sessions
            .iter()
            .map(|(session, keys)| {
                let template = match keys.len() {
                    1 => "the tab of {} stays open in the Herdr session {}",
                    _ => "the tabs of {} stay open in the Herdr session {}",
                };
                Message::new(template, [keys.join(", "), session.clone()])
            })
            .collect()
    }
}

/// Remove the badges of `items` that are no longer worked on, and close the tabs
/// that they have in the board's shared workspace.
///
/// Best effort: what caused it must succeed even when Herdr is down.
pub fn release_items(
    herdr: &Herdr,
    store: &Store,
    items: &[Item],
    configured: WorkspaceMode,
) -> LeftOpen {
    let mut left_open = LeftOpen::default();
    for item in items {
        clear_item_badges(herdr, store, item, configured);
        release_managed_tab(herdr, store, item, configured, &mut left_open);
    }
    left_open
}

/// Close the tab scrum created for an item when the shared workspace owns it.
/// Dedicated modes (per-item and worktree) never close on unlink: the
/// workspace or checkout may still hold work the user wants to keep.
pub(super) fn release_managed_tab(
    herdr: &Herdr,
    store: &Store,
    item: &Item,
    configured: WorkspaceMode,
    left_open: &mut LeftOpen,
) {
    match store.other_session_of_item(item.id) {
        Ok(None) => {}
        Ok(Some(session)) => {
            left_open.add(item, &session);
            return;
        }
        // It may be somebody else's.
        Err(_) => return,
    }
    if item_workspace_mode(store, item, configured) != WorkspaceMode::Shared {
        return;
    }
    if let Some(tab_id) = item.tab_id.as_deref() {
        let _ = close_tab(herdr, tab_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::moves::tests::new_item;

    #[test]
    fn the_items_of_one_session_share_a_message() {
        let mut store = Store::open_in_memory().expect("store");
        let board = store.get_or_create_board("demo", "Demo", None).unwrap();
        let mut item = |tab: Option<&str>| {
            let new = crate::domain::NewItem {
                tab_id: tab.map(str::to_string),
                ..new_item("work")
            };
            store.create_item(board.id, &new, None).expect("item")
        };
        let mut left_open = LeftOpen::default();
        left_open.add(
            &item(Some("w7:t3")),
            "/home/me/herdr/sessions/work/herdr.sock",
        );
        left_open.add(&item(None), "/home/me/herdr/sessions/work/herdr.sock");
        left_open.add(&item(Some("w7:t3")), "/home/me/herdr/herdr.sock");
        left_open.add(
            &item(Some("w7:t4")),
            "/home/me/herdr/sessions/work/herdr.sock",
        );
        let texts: Vec<String> = left_open
            .messages()
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(
            texts,
            [
                "the tabs of S-1, S-4 stay open in the Herdr session work",
                "the tab of S-3 stays open in the Herdr session default",
            ]
        );
    }
}
